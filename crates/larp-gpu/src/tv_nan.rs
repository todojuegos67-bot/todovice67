//! TodoVice 67: detector de NaN/Inf/negativos en render targets de coma
//! flotante (`TV_NAN:`, info, cada 10 s, también en release), para las
//! manchas negras del cielo. Solo mide: no escribe nada que se vea.
//!
//! Cada 2 s se arma un fotograma: los draws de ese fotograma apuntan su
//! primer render target (si es de coma flotante, 2D, sin MSAA), primero
//! los de programas cuyo nombre lleva Sky/Cloud/Atmos/Volumetric/Fog/
//! Composite, hasta [`SLOTS`]. En el present de ese fotograma, en la lista
//! propia de la capa (después de todo el trabajo del título), un compute
//! lee 1 de cada 64 píxeles (paso 8x8) de cada uno y cuenta NaN, Inf y
//! negativos en un buffer de contadores; la copia a memoria legible se lee
//! 2 s después. Limitación: lo que se lee es el contenido del target al
//! final del fotograma (si el título lo reutiliza después en el mismo
//! fotograma, se mide lo último).

use std::collections::HashMap;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const SOURCE: &str = r#"
Texture2D<float4> src : register(t0);
RWByteAddressBuffer counts : register(u0);
cbuffer Params : register(b0) {
    uint slot;
    uint stride;
    uint width;
    uint height;
};
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint2 p = id.xy * stride;
    if (p.x >= width || p.y >= height) {
        return;
    }
    uint4 u = asuint(src.Load(int3(p, 0)));
    // Por bits (sin isnan/isinf, que el compilador puede quitar).
    bool nan = false;
    bool inf = false;
    bool neg = false;
    [unroll] for (int c = 0; c < 4; ++c) {
        uint e = u[c] & 0x7f800000u;
        uint m = u[c] & 0x007fffffu;
        bool n = e == 0x7f800000u && m != 0u;
        nan = nan || n;
        inf = inf || (e == 0x7f800000u && m == 0u);
        neg = neg || (!n && (u[c] & 0x80000000u) != 0u && (u[c] & 0x7fffffffu) != 0u);
    }
    uint base = slot * 16u;
    counts.InterlockedAdd(base, 1u);
    if (nan) { counts.InterlockedAdd(base + 4u, 1u); }
    if (inf) { counts.InterlockedAdd(base + 8u, 1u); }
    if (neg) { counts.InterlockedAdd(base + 12u, 1u); }
}
"#;

/// Targets medidos por fotograma armado.
const SLOTS: usize = 8;
const STATS_BYTES: u64 = (SLOTS * 16) as u64;
const STRIDE: u32 = 8;
const ARM_MS: u64 = 2_000;
const EVERY_MS: u64 = 10_000;

// ------------------------------------------------- nombres de programa

/// Programas cuyo nombre lleva Sky/Cloud/... (bit por número de nombre).
static SKY: [AtomicU64; 1024] = [const { AtomicU64::new(0) }; 1024];

/// Un nombre nuevo de programa (`crate::tv_parpadeo::intern`).
pub(crate) fn named(id: u32, name: &str) {
    let lower = name.to_ascii_lowercase();
    let sky = ["sky", "cloud", "atmos", "volumetric", "fog", "composite"].iter().any(|k| lower.contains(k));
    if sky && (id as usize) < SKY.len() * 64 {
        SKY[id as usize / 64].fetch_or(1 << (id % 64), Relaxed);
    }
}

fn is_sky(id: u32) -> bool {
    (id as usize) < SKY.len() * 64 && SKY[id as usize / 64].load(Relaxed) & (1 << (id % 64)) != 0
}

// ------------------------------------------------- candidatos del fotograma

static ARMED: AtomicBool = AtomicBool::new(false);

struct Cand {
    target: usize,
    id: u32,
    sky: bool,
    copy: Arc<crate::resource::HostTexture>,
    view: DXGI_FORMAT,
    size: [u32; 2],
    format: i32,
}

// SAFETY: D3D12 objects are free-threaded; the host copy is shared by lists.
unsafe impl Send for Cand {}

/// Las copias medidas, guardadas por la lista hasta que corra.
struct Keep(#[allow(dead_code)] Vec<Arc<crate::resource::HostTexture>>);
// SAFETY: as above.
unsafe impl Send for Keep {}

struct Frame {
    cands: Vec<Cand>,
    /// Targets ya mirados este fotograma (aceptados o no).
    seen: Vec<usize>,
}

static FRAME: Mutex<Frame> = Mutex::new(Frame { cands: Vec::new(), seen: Vec::new() });

/// Si este fotograma está armado (una carga por draw).
#[inline]
pub(crate) fn armed() -> bool {
    on() && ARMED.load(Relaxed)
}

/// Formato de vista de coma flotante para el formato del host (None: no
/// es de coma flotante o no se mide).
fn float_view(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    Some(match format {
        DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R16G16B16A16_TYPELESS => DXGI_FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R32G32B32A32_FLOAT | DXGI_FORMAT_R32G32B32A32_TYPELESS => DXGI_FORMAT_R32G32B32A32_FLOAT,
        DXGI_FORMAT_R32G32B32_FLOAT | DXGI_FORMAT_R32G32B32_TYPELESS => DXGI_FORMAT_R32G32B32_FLOAT,
        DXGI_FORMAT_R32G32_FLOAT | DXGI_FORMAT_R32G32_TYPELESS => DXGI_FORMAT_R32G32_FLOAT,
        DXGI_FORMAT_R16G16_FLOAT | DXGI_FORMAT_R16G16_TYPELESS => DXGI_FORMAT_R16G16_FLOAT,
        DXGI_FORMAT_R11G11B10_FLOAT => DXGI_FORMAT_R11G11B10_FLOAT,
        DXGI_FORMAT_R32_FLOAT | DXGI_FORMAT_R32_TYPELESS => DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_R16_FLOAT | DXGI_FORMAT_R16_TYPELESS => DXGI_FORMAT_R16_FLOAT,
        _ => return None,
    })
}

/// Un draw del fotograma armado con primer render target `target` (título)
/// y programa `id`.
pub(crate) fn candidate(target: usize, id: u32) {
    if target == 0 {
        return;
    }
    let sky = is_sky(id);
    let mut f = FRAME.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = f.cands.iter_mut().find(|c| c.target == target) {
        // El último programa del cielo que lo escribió da el nombre.
        if sky && !c.sky {
            c.sky = true;
            c.id = id;
        }
        return;
    }
    if f.seen.contains(&target) || f.seen.len() >= 256 {
        return;
    }
    let full = f.cands.len() >= SLOTS;
    if full && (!sky || f.cands.iter().all(|c| c.sky)) {
        return;
    }
    f.seen.push(target);
    let Some(copy) = crate::resource::host_copy_made(target as crate::object::This) else { return };
    // SAFETY: una textura viva del host.
    let d = unsafe { copy.texture.GetDesc() };
    if d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || d.DepthOrArraySize != 1
        || d.SampleDesc.Count != 1
        || d.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0 != 0
        || d.Flags.0 & D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE.0 != 0
    {
        return;
    }
    let Some(view) = float_view(d.Format) else { return };
    let cand = Cand { target, id, sky, copy, view, size: [d.Width as u32, d.Height], format: d.Format.0 };
    if full {
        if let Some(i) = f.cands.iter().position(|c| !c.sky) {
            f.cands[i] = cand;
        }
    } else {
        f.cands.push(cand);
    }
}

// ------------------------------------------------- el pase

struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
    stats: ID3D12Resource,
    back: ID3D12Resource,
    back_at: usize,
    zeros: ID3D12Resource,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| match Pass::new(device) {
        Ok(p) => Some(p),
        Err(e) => {
            tracing::warn!(error = %e, "TV_NAN: sin pase (no se mide)");
            None
        }
    })
    .as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        use windows::core::s;
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let range = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 1,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: D3D12_DESCRIPTOR_RANGE_OFFSET_APPEND,
        };
        let params = [
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: 4 },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: 0, RegisterSpace: 0 },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
        ];
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 0,
            pStaticSamplers: std::ptr::null(),
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        let cs = crate::host::compile(SOURCE, s!("main"), s!("cs_5_1"))?;
        // SAFETY: descriptions point at live data; blob bytes used before
        // it is dropped; plain object creation.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let pipeline: ID3D12PipelineState = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: cs.as_ptr().cast(), BytecodeLength: cs.len() },
                ..Default::default()
            })?;
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: SLOTS as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            let buffer = |heap: D3D12_HEAP_TYPE, flags: D3D12_RESOURCE_FLAGS, state: D3D12_RESOURCE_STATES| {
                let props = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: STATS_BYTES,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    Flags: flags,
                    ..Default::default()
                };
                let mut made: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)?;
                made.ok_or_else(windows::core::Error::empty)
            };
            let stats = buffer(
                D3D12_HEAP_TYPE_DEFAULT,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            )?;
            let back = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST)?;
            let zeros = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ)?;
            let mut at = std::ptr::null_mut();
            zeros.Map(0, None, Some(&mut at))?;
            std::ptr::write_bytes(at.cast::<u8>(), 0, STATS_BYTES as usize);
            zeros.Unmap(0, None);
            let mut back_at = std::ptr::null_mut();
            back.Map(0, None, Some(&mut back_at))?;
            std::ptr::write_bytes(back_at.cast::<u8>(), 0, STATS_BYTES as usize);
            Ok(Pass {
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                root,
                pipeline,
                stats,
                back,
                back_at: back_at as usize,
                zeros,
            })
        }
    }
}

// ------------------------------------------------- resultados

/// Lo medido en el último fotograma armado, por hueco: (programa, texto
/// del target); se lee del buffer legible en el siguiente armado.
static PENDING: Mutex<Vec<(u32, String)>> = Mutex::new(Vec::new());
/// (programa, target) -> [muestras, nan, inf, neg, veces medido].
static TOTALS: Mutex<Option<HashMap<(u32, String), [u64; 5]>>> = Mutex::new(None);
static LAST_ARM: AtomicU64 = AtomicU64::new(0);
static LAST_LINE: AtomicU64 = AtomicU64::new(0);

/// Lee los contadores copiados en el fotograma armado anterior (≥2 s antes).
fn harvest(p: &Pass) {
    let pending = std::mem::take(&mut *PENDING.lock().unwrap_or_else(|e| e.into_inner()));
    if pending.is_empty() {
        return;
    }
    let mut v = [0u32; SLOTS * 4];
    // SAFETY: el buffer legible mapeado, STATS_BYTES; la copia corrió hace ~2 s.
    unsafe { std::ptr::copy_nonoverlapping(p.back_at as *const u32, v.as_mut_ptr(), SLOTS * 4) };
    let mut totals = TOTALS.lock().unwrap_or_else(|e| e.into_inner());
    let totals = totals.get_or_insert_with(HashMap::new);
    for (slot, (id, target)) in pending.into_iter().enumerate() {
        let t = totals.entry((id, target)).or_insert([0; 5]);
        for k in 0..4 {
            t[k] += u64::from(v[slot * 4 + k]);
        }
        t[4] += 1;
    }
}

fn line() {
    let mut totals = TOTALS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(map) = totals.take() else {
        tracing::info!("TV_NAN: 10 s | sin datos (ningun target de coma flotante medido)");
        return;
    };
    drop(totals);
    let mut all: Vec<_> = map.into_iter().collect();
    all.sort_unstable_by(|a, b| (b.1[1] + b.1[2], b.1[3]).cmp(&(a.1[1] + a.1[2], a.1[3])));
    let bad: u64 = all.iter().map(|e| e.1[1] + e.1[2]).sum();
    let mut text = String::new();
    for ((id, target), t) in all.iter().take(6) {
        text.push_str(&format!(
            " || {}{} {target} nan={} inf={} neg={} de {} muestras ({} fot)",
            crate::tv_parpadeo::name(*id),
            if is_sky(*id) { "[cielo]" } else { "" },
            t[1],
            t[2],
            t[3],
            t[0],
            t[4],
        ));
    }
    tracing::info!("TV_NAN: 10 s | targets medidos={} con_nan_o_inf_total={bad}{text}", all.len());
}

/// En el present, en la lista propia de la capa (`list`, de gráficos,
/// después del trabajo del título): mide los candidatos del fotograma
/// armado y arma el siguiente cada [`ARM_MS`]. Devuelve lo que la lista
/// debe guardar hasta que corra.
/// 17/12: apagado por defecto (sus barreras sobre los targets del juego pueden dar glitches); LARP_TV_NAN=1 lo enciende.
fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_TV_NAN").is_ok_and(|v| v.trim() == "1"))
}

pub(crate) fn record(device: &ID3D12Device, list: &ID3D12GraphicsCommandList) -> Option<Box<dyn std::any::Any + Send>> {
    if !on() { return None }
    let now = crate::host::now_ms();
    let mut held = None;
    if ARMED.swap(false, Relaxed) {
        let cands = {
            let mut f = FRAME.lock().unwrap_or_else(|e| e.into_inner());
            f.seen.clear();
            std::mem::take(&mut f.cands)
        };
        if !cands.is_empty()
            && let Some(p) = pass(device)
        {
            held = Some(dispatch(p, device, list, cands));
        }
    }
    let last = LAST_ARM.load(Relaxed);
    if now.saturating_sub(last) >= ARM_MS && LAST_ARM.compare_exchange(last, now, Relaxed, Relaxed).is_ok() {
        if let Some(p) = pass(device) {
            harvest(p);
        }
        let last_line = LAST_LINE.load(Relaxed);
        if last_line == 0 {
            LAST_LINE.store(now, Relaxed);
        } else if now.saturating_sub(last_line) >= EVERY_MS
            && LAST_LINE.compare_exchange(last_line, now, Relaxed, Relaxed).is_ok()
        {
            line();
        }
        ARMED.store(true, Relaxed);
    }
    held
}

fn dispatch(p: &Pass, device: &ID3D12Device, list: &ID3D12GraphicsCommandList, cands: Vec<Cand>) -> Box<dyn std::any::Any + Send> {
    let mut pending = Vec::with_capacity(cands.len());
    let mut keep = Vec::with_capacity(cands.len());
    // SAFETY: lista abierta de la capa; huecos de nuestro montón; recursos vivos
    // (los `Arc` van a la lista hasta que corra).
    unsafe {
        list.SetDescriptorHeaps(&[Some(p.views.clone())]);
        list.SetComputeRootSignature(&p.root);
        list.SetPipelineState(&p.pipeline);
        list.SetComputeRootUnorderedAccessView(2, p.stats.GetGPUVirtualAddress());
        for (slot, c) in cands.into_iter().take(SLOTS).enumerate() {
            let cpu = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: p.cpu + slot * p.step as usize };
            let gpu = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: p.gpu + (slot as u64) * u64::from(p.step) };
            let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: c.view,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
                },
            };
            device.CreateShaderResourceView(&c.copy.texture, Some(&view), cpu);
            let (there, from) = crate::barriers::bracket(&c.copy, crate::barriers::ACCESS_SHADER_RESOURCE);
            crate::barriers::record_textures(list, &there);
            list.SetComputeRootDescriptorTable(0, gpu);
            let constants = [slot as u32, STRIDE, c.size[0], c.size[1]];
            list.SetComputeRoot32BitConstants(1, 4, constants.as_ptr().cast(), 0);
            let groups = |n: u32| n.div_ceil(STRIDE).div_ceil(8).max(1);
            list.Dispatch(groups(c.size[0]), groups(c.size[1]), 1);
            crate::barriers::record_textures(list, &from);
            pending.push((c.id, format!("{}x{} f{}", c.size[0], c.size[1], c.format)));
            keep.push(c.copy);
        }
        let barrier = |from, to| D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    pResource: std::mem::transmute_copy(&p.stats),
                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    StateBefore: from,
                    StateAfter: to,
                }),
            },
        };
        list.ResourceBarrier(&[barrier(D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        list.CopyBufferRegion(&p.back, 0, &p.stats, 0, STATS_BYTES);
        list.ResourceBarrier(&[barrier(D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST)]);
        list.CopyBufferRegion(&p.stats, 0, &p.zeros, 0, STATS_BYTES);
        list.ResourceBarrier(&[barrier(D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
    }
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = pending;
    Box::new(Keep(keep))
}
