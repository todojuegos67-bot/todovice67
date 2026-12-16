//! TodoVice 67: the HUD as a layer of its own for AMD's frame generation
//! swap chain (as the Demon's Souls port's `RecordHudLayer`, Vulkan).
//!
//! With only the HUD-less colour given, FSR keeps the HUD out of a
//! generated frame only where the picture and the HUD-less copy differ by
//! more than its own ratio test (`CalculateStaticContentFactor`): thin,
//! antialiased or translucent text over a scene of a like colour fails it
//! and is moved with the scene (doubled letters, trails). Here the layer is
//! the presented picture `F` wherever it differs from the HUD-less copy `H`
//! (within two pixels, by more than about 2.5/255), transparent elsewhere;
//! the back buffer gets `H` (nothing of the HUD to interpolate) and AMD's
//! swap chain composites the layer, premultiplied, over every picture it
//! shows, real and generated (`ffxConfigureDescFrameGenerationSwapChain
//! RegisterUiResourceDX12`, internal double buffering). `H + layer = F` on
//! the real frames. `LARP_TV_FSR_HUDLAYER=0`: the HUD-less colour only.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const SOURCE: &str = r#"
Texture2D<float4> shown : register(t0);
Texture2D<float4> hudless : register(t1);
RWByteAddressBuffer stats : register(u0);
cbuffer Params : register(b0) {
    float threshold;
    int radius;
};
float4 corner(uint i : SV_VertexID) : SV_Position {
    float2 uv = float2(float(i & 1), float(i >> 1)) * 2.0;
    return float4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
}
float4 layer(float4 at : SV_Position) : SV_Target {
    int2 p = int2(at.xy);
    uint w, h;
    shown.GetDimensions(w, h);
    int2 last = int2(w, h) - 1;
    bool hud = false;
    [loop] for (int y = -radius; y <= radius && !hud; ++y) {
        [loop] for (int x = -radius; x <= radius; ++x) {
            int3 q = int3(clamp(p + int2(x, y), int2(0, 0), last), 0);
            float3 d = abs(shown.Load(q).rgb - hudless.Load(q).rgb);
            if (max(d.r, max(d.g, d.b)) > threshold) { hud = true; break; }
        }
    }
    float3 f = shown.Load(int3(p, 0)).rgb;
    // TV_HUD: one pixel in 256 counted (all, in the layer, colour
    // difference to the HUD-less copy outside it, 1/16 of a step of 8 bits).
    if ((p.x & 15) == 8 && (p.y & 15) == 8) {
        stats.InterlockedAdd(0, 1);
        if (hud) {
            stats.InterlockedAdd(4, 1);
        } else {
            float3 c = abs(f - hudless.Load(int3(p, 0)).rgb);
            stats.InterlockedAdd(8, uint(max(c.r, max(c.g, c.b)) * 255.0 * 16.0 + 0.5));
        }
    }
    return hud ? float4(f, 1.0) : float4(0.0, 0.0, 0.0, 0.0);
}
"#;

/// Views in a ring (two a draw); a draw's last until its list has run.
const VIEWS: u32 = 64;

struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    made: Mutex<Vec<(i32, Option<ID3D12PipelineState>)>>,
    /// TV_HUD: the shader's counters (UAV), their read-back copy (mapped)
    /// and zeros to clear them with.
    stats: ID3D12Resource,
    back: ID3D12Resource,
    back_at: usize,
    zeros: ID3D12Resource,
    /// A copy of the counters asked for the next draw / one made.
    want_copy: AtomicBool,
    copied: AtomicBool,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

/// Whether the layer is wanted (`LARP_TV_FSR_HUDLAYER=0` off).
pub(crate) fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("LARP_TV_FSR_HUDLAYER").is_ok_and(|v| v.trim() == "0");
        tracing::info!(
            "FSR FG (AMD swap chain): HUD mode = {} (said once)",
            if on {
                "HUD layer (picture minus HUD-less copy, composited by AMD's swap chain over every shown frame; LARP_TV_FSR_HUDLAYER=0: HUD-less colour only)"
            } else {
                "HUD-less colour only (LARP_TV_FSR_HUDLAYER=0)"
            }
        );
        on
    })
}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| match Pass::new(device) {
        Ok(pass) => Some(pass),
        Err(e) => {
            tracing::warn!(error = %e, "FSR FG: HUD layer: no pass; the HUD-less colour only");
            None
        }
    })
    .as_ref()
    .inspect(|p| {
        let _ = PASS_READY.set(Some(*p));
    })
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let range = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 2,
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
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: 2 },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: 0, RegisterSpace: 0 },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
        ];
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 0,
            pStaticSamplers: std::ptr::null(),
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        // SAFETY: the description points at live data; the blob's bytes are
        // used before it is dropped; plain object creation.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: VIEWS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            let buffer = |kind: D3D12_HEAP_TYPE, flags: D3D12_RESOURCE_FLAGS, state: D3D12_RESOURCE_STATES| {
                let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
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
                device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)?;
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
            // A read-back buffer may stay mapped.
            back.Map(0, None, Some(&mut back_at))?;
            std::ptr::write_bytes(back_at.cast::<u8>(), 0, STATS_BYTES as usize);
            // The counters start at zero (a committed resource is made zeroed).
            Ok(Pass {
                stats,
                back,
                back_at: back_at as usize,
                zeros,
                want_copy: AtomicBool::new(false),
                copied: AtomicBool::new(false),
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                next: AtomicU32::new(0),
                root,
                made: Mutex::default(),
            })
        }
    }

    fn pipeline(&self, device: &ID3D12Device, format: DXGI_FORMAT) -> Option<ID3D12PipelineState> {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, pipeline)) = made.iter().find(|m| m.0 == format.0) {
            return pipeline.clone();
        }
        let pipeline = match self.make(device, format) {
            Ok(pipeline) => Some(pipeline),
            Err(e) => {
                tracing::warn!(error = %e, format = format.0, "FSR FG: HUD layer: no pipeline; the HUD-less colour only");
                None
            }
        };
        made.push((format.0, pipeline.clone()));
        pipeline
    }

    fn make(&self, device: &ID3D12Device, format: DXGI_FORMAT) -> windows::core::Result<ID3D12PipelineState> {
        use windows::core::s;
        let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
        let ps = crate::host::compile(SOURCE, s!("layer"), s!("ps_5_1"))?;
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() };
        let mut blending = D3D12_BLEND_DESC::default();
        blending.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
        let mut targets = [DXGI_FORMAT_UNKNOWN; 8];
        targets[0] = format;
        // SAFETY: the description points at live data through the call.
        unsafe {
            let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                VS: code(&vs[..]),
                PS: code(&ps[..]),
                BlendState: blending,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: targets,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            device.CreateGraphicsPipelineState(&desc)
        }
    }
}

/// Records on `list` the layer into `ui` (a render target of `size` and
/// `format`, in the render target state) from `shown` and `hudless` (both
/// of that size and format, readable by pixel shaders). Sets the list's
/// heap, root signature, pipeline, target, viewport, scissor and topology
/// and puts none back. False: nothing drawn.
pub(crate) fn record(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    ui: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    shown: &ID3D12Resource,
    hudless: &ID3D12Resource,
) -> bool {
    let Some(pass) = pass(&host.device) else { return false };
    let Some(pipeline) = pass.pipeline(&host.device, format) else { return false };
    // Two consecutive slots; VIEWS is even, so a pair never wraps.
    let slot = (pass.next.fetch_add(2, Ordering::Relaxed) % VIEWS) & !1;
    let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
        },
    };
    let cpu = |i: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + ((slot + i) * pass.step) as usize };
    let gpu = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(slot * pass.step) };
    let target = host.rtv(0, Some(ui), None);
    // About 2.5 steps of 8 bits: the title's and our 10-to-8-bit
    // conversions of the same value differ by one step at most.
    let constants = [(2.5f32 / 255.0).to_bits(), 2u32];
    // SAFETY: an open list; slots of our heap; live resources.
    unsafe {
        host.device.CreateShaderResourceView(shown, Some(&view), cpu(0));
        crate::shows::wrote(cpu(0), Some(shown), "as the HUD layer's view of the picture");
        host.device.CreateShaderResourceView(hudless, Some(&view), cpu(1));
        crate::shows::wrote(cpu(1), Some(hudless), "as the HUD layer's view of the HUD-less copy");
        list.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        list.SetGraphicsRootSignature(&pass.root);
        list.SetPipelineState(&pipeline);
        list.SetGraphicsRootDescriptorTable(0, gpu);
        list.SetGraphicsRoot32BitConstants(1, constants.len() as u32, constants.as_ptr().cast(), 0);
        list.OMSetRenderTargets(1, Some(&target), false, None);
        list.RSSetViewports(&[D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: size[0] as f32,
            Height: size[1] as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        }]);
        list.RSSetScissorRects(&[RECT { left: 0, top: 0, right: size[0] as i32, bottom: size[1] as i32 }]);
        list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(4));
        list.SetGraphicsRootUnorderedAccessView(2, pass.stats.GetGPUVirtualAddress());
        list.DrawInstanced(3, 1, 0, 0);
        if pass.want_copy.swap(false, Ordering::Relaxed) {
            // TV_HUD: the counters to the read-back buffer (read at the next
            // report, 10 s later) and cleared.
            let barrier = |from, to| D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::transmute_copy(&pass.stats),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: from,
                        StateAfter: to,
                    }),
                },
            };
            list.ResourceBarrier(&[barrier(D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            list.CopyBufferRegion(&pass.back, 0, &pass.stats, 0, STATS_BYTES);
            list.ResourceBarrier(&[barrier(D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST)]);
            list.CopyBufferRegion(&pass.stats, 0, &pass.zeros, 0, STATS_BYTES);
            list.ResourceBarrier(&[barrier(D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
            pass.copied.store(true, Ordering::Relaxed);
        }
    }
    true
}

/// TV_HUD: the shader's counters' size (all, in the layer, colour sum, spare).
const STATS_BYTES: u64 = 16;

/// TV_HUD: what became of the frames given to AMD's swap chain with the
/// layer wanted.
pub(crate) enum Frame {
    /// Layer drawn and registered; the back buffer HUD-less.
    Layer,
    /// No HUD-less copy this frame: presented as it is, nothing generated.
    NoHudless,
    /// A copy but no layer (pass, convert or registration failed): presented
    /// as it is, nothing generated.
    NoLayer,
}

static LAYER_FRAMES: AtomicU64 = AtomicU64::new(0);
static NO_HUDLESS_FRAMES: AtomicU64 = AtomicU64::new(0);
static NO_LAYER_FRAMES: AtomicU64 = AtomicU64::new(0);

/// Counts `frame`, and every 10 s says `TV_HUD:` (release log).
pub(crate) fn note(frame: Frame) {
    match frame {
        Frame::Layer => &LAYER_FRAMES,
        Frame::NoHudless => &NO_HUDLESS_FRAMES,
        Frame::NoLayer => &NO_LAYER_FRAMES,
    }
    .fetch_add(1, Ordering::Relaxed);
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let now = std::time::Instant::now();
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        match *last {
            None => {
                *last = Some(now);
                if let Some(pass) = PASS_READY.get().copied().flatten() {
                    pass.want_copy.store(true, Ordering::Relaxed);
                }
                return;
            }
            Some(t) if now.duration_since(t).as_secs() < 10 => return,
            _ => *last = Some(now),
        }
    }
    let with = LAYER_FRAMES.swap(0, Ordering::Relaxed);
    let no_copy = NO_HUDLESS_FRAMES.swap(0, Ordering::Relaxed);
    let no_layer = NO_LAYER_FRAMES.swap(0, Ordering::Relaxed);
    // The counters copied at the last report's next draw: the 10 s before.
    let mut coverage = String::from("sin datos");
    if let Some(pass) = PASS_READY.get().copied().flatten() {
        if pass.copied.swap(false, Ordering::Relaxed) {
            let mut v = [0u32; 4];
            // SAFETY: the mapped read-back buffer, STATS_BYTES long; the copy
            // ran at least a frame (in practice 10 s) ago.
            unsafe { std::ptr::copy_nonoverlapping(pass.back_at as *const u32, v.as_mut_ptr(), 4) };
            let (all, hud, diff) = (v[0], v[1], v[2]);
            let outside = all.saturating_sub(hud);
            coverage = if all == 0 {
                "0 muestras".to_owned()
            } else {
                format!(
                    "capa {:.1}% de pixeles | dif_color_fuera {:.2}/255 ({all} muestras)",
                    100.0 * f64::from(hud) / f64::from(all),
                    if outside == 0 { 0.0 } else { f64::from(diff) / 16.0 / f64::from(outside) },
                )
            };
        }
        pass.want_copy.store(true, Ordering::Relaxed);
    }
    tracing::info!(
        "TV_HUD: 10 s | con_capa={with} sin_copia_sin_HUD={no_copy} sin_capa={no_layer} gen_saltada={} | {} | {coverage} \
         (capa ~100%: no coincide el color, tapa todo; ~0%: capa vacia)",
        no_copy + no_layer,
        crate::dlssfg::hud_points_text()
    );
}

/// The pass, once made (for the report).
static PASS_READY: OnceLock<Option<&'static Pass>> = OnceLock::new();
