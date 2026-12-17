//! TodoVice 67 — TV_UICAPA: el HUD en una capa propia con frame generation.
//!
//! Como en los ports de Bloodborne/Demon's Souls: en vez de copiar la imagen
//! a mitad de pase (eso daba glitches) o de restar imágenes, los dibujos de
//! la interfaz se DESVÍAN a una capa suya. En el log del jugador, por
//! fotograma, en el destino del tamaño de la imagen:
//! `PS_Composite > PS_CopyDithering > FTexTGCxformEAlpha > FSolid > ... > default_ps_tex`:
//! la interfaz es Scaleform (programas `F*`) más `default_ps_tex`, dibujada
//! tras `PS_CopyDithering` en el destino final.
//!
//! Con generación activa (FSR por nuestro ritmo o DLSS-G), cada dibujo de
//! interfaz tras `PS_CopyDithering` en ese destino se dibuja en la capa
//! (RGBA16F del mismo tamaño, borrada a (0,0,0,0) en el primero de cada
//! fotograma), con el mismo pipeline salvo la mezcla de alfa
//! ([`mezcla::variante`]) y con la misma profundidad/estarcido, vista y
//! recorte. El destino del juego queda SIN HUD: la generación no ve
//! interfaz. En el `Present` la capa entra como un plano más
//! (`crate::planes`, "over" premultiplicado) sobre CADA imagen mostrada,
//! real o generada (`dlssfg` `show` copia los planos), y sobre el búfer que
//! DLSS-G recibe (su etiqueta sin HUD es la imagen del juego): el HUD se ve
//! una vez, nunca interpolado. El panel F8 va encima de todo, como antes.
//!
//! `LARP_TV_UICAPA=0` lo apaga (vuelve la copia sin HUD de siempre).

pub(crate) mod mezcla;

use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::object::This;
use mezcla::{FALLOS, Fallo, Mezcla};

/// Formato de la capa: coma flotante (alfa de cobertura con precisión, sin
/// pasar por los 2 bits de alfa de un destino 10:10:10:2).
pub(crate) const FORMATO: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
const RENDER_TARGET: u32 = 0x4;

/// `LARP_TV_UICAPA=1`: encendido. Apagado por defecto desde el 17/12: FSR FG
/// va por el camino de VODKA 0.7.7 con su manejo del HUD.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_TV_UICAPA").is_ok_and(|v| v.trim() == "1");
        tracing::info!(
            on,
            "TV_UICAPA: HUD en capa propia con frame generation (LARP_TV_UICAPA=1: encendido; apagado por defecto)"
        );
        on
    })
}

// ------------------------------------------------------------ nombres

const NADA: u8 = 0;
const UI: u8 = 1;
const DITHER: u8 = 2;
const IDS: usize = 16384;
static KIND: [AtomicU8; IDS] = [const { AtomicU8::new(NADA) }; IDS];

/// Programas de la interfaz: Scaleform (`F*`) y `default_ps_tex`.
pub(crate) fn es_ui(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "ftex",
        "fsolid",
        "fvertex",
        "ftext",
        "fbatch",
        "fyuv",
        "fbox",
        "fcmatrix",
        "default_ps_tex",
    ]
    .iter()
    .any(|p| n.starts_with(p))
}

/// `crate::tv_parpadeo::intern` dio el id `id` al programa `name`.
pub(crate) fn named(id: u32, name: &str) {
    let kind = if name.to_ascii_lowercase().contains("copydithering") {
        DITHER
    } else if es_ui(name) {
        UI
    } else {
        NADA
    };
    if let Some(k) = KIND.get(id as usize) {
        k.store(kind, Relaxed);
    }
}

fn kind(id: u32) -> u8 {
    KIND.get(id as usize).map_or(NADA, |k| k.load(Relaxed))
}

// ------------------------------------------------------------ variante

/// Pipelines de interfaz con variante hecha (para el log).
static VARIANTES: AtomicU64 = AtomicU64::new(0);

/// La variante de un pipeline gráfico del host para la capa, si su programa
/// de píxeles es de la interfaz (`id`: `crate::tv_parpadeo::intern`).
/// `make` crea un pipeline con la descripción dada (la misma del juego
/// salvo mezcla y formato del destino).
pub(crate) fn variante(
    id: u32,
    desc: &D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    make: impl FnOnce(&D3D12_GRAPHICS_PIPELINE_STATE_DESC) -> windows::core::Result<ID3D12PipelineState>,
) -> Option<Result<ID3D12PipelineState, Fallo>> {
    if !on() || kind(id) != UI {
        return None;
    }
    if desc.NumRenderTargets != 1 {
        return Some(Err(Fallo::Varios));
    }
    if desc.SampleDesc.Count > 1 {
        return Some(Err(Fallo::Muestras));
    }
    if matches!(desc.RTVFormats[0].0, 29 | 91 | 93) {
        return Some(Err(Fallo::Srgb));
    }
    let b = &desc.BlendState.RenderTarget[0];
    let m = Mezcla {
        enable: b.BlendEnable.as_bool(),
        logic: b.LogicOpEnable.as_bool(),
        a2c: desc.BlendState.AlphaToCoverageEnable.as_bool(),
        src: b.SrcBlend.0,
        dst: b.DestBlend.0,
        op: b.BlendOp.0,
        src_a: b.SrcBlendAlpha.0,
        dst_a: b.DestBlendAlpha.0,
        op_a: b.BlendOpAlpha.0,
        mask: b.RenderTargetWriteMask,
    };
    let v = match mezcla::variante(&m) {
        Ok(v) => v,
        Err(f) => return Some(Err(f)),
    };
    // SAFETY: copia bit a bit de una descripción de datos planos y punteros
    // prestados; nunca se suelta (la firma raíz es un puntero prestado).
    let mut d = std::mem::ManuallyDrop::new(unsafe { std::ptr::read(desc) });
    d.BlendState.AlphaToCoverageEnable = false.into();
    d.BlendState.IndependentBlendEnable = false.into();
    {
        let t = &mut d.BlendState.RenderTarget[0];
        t.BlendEnable = v.enable.into();
        t.LogicOpEnable = false.into();
        t.SrcBlend = D3D12_BLEND(v.src);
        t.DestBlend = D3D12_BLEND(v.dst);
        t.BlendOp = D3D12_BLEND_OP(v.op);
        t.SrcBlendAlpha = D3D12_BLEND(v.src_a);
        t.DestBlendAlpha = D3D12_BLEND(v.dst_a);
        t.BlendOpAlpha = D3D12_BLEND_OP(v.op_a);
        t.RenderTargetWriteMask = v.mask;
    }
    d.RTVFormats[0] = FORMATO;
    Some(match make(&*d) {
        Ok(pso) => {
            VARIANTES.fetch_add(1, Relaxed);
            Ok(pso)
        }
        Err(e) => {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(error = %e, "TV_UICAPA: el host no hizo la variante de un pipeline de interfaz (dicho una vez; contado)");
            }
            Err(Fallo::Creacion)
        }
    })
}

// ------------------------------------------------------------ fotograma

/// Encendido para los dibujos que se graban ahora (lo pone cada `Present`).
static ARMED: AtomicBool = AtomicBool::new(false);
/// Fotograma (sube en cada `Present`).
static EPOCH: AtomicU64 = AtomicU64::new(1);
/// Los destinos donde se vio `PS_CopyDithering` (por recurso del juego,
/// no por descriptor). Antes solo el ÚLTIMO: con la cadena rotando 2-3
/// imágenes y listas grabadas en paralelo (la interfaz grabada en otra
/// lista antes que la del `PS_CopyDithering` de su fotograma), casi toda la
/// interfaz caía en una imagen que no era "la última" y se quedaba en el
/// juego SIN contarse (17/12: 295 desviados en 10 s, fallos []).
const CONOCIDOS: usize = 8;
static DITHER_TARGETS: [AtomicUsize; CONOCIDOS] = [const { AtomicUsize::new(0) }; CONOCIDOS];
static DITHER_NEXT: AtomicUsize = AtomicUsize::new(0);

fn conocido(target: usize) -> bool {
    target != 0 && DITHER_TARGETS.iter().any(|t| t.load(Relaxed) == target)
}

fn conocer(target: usize) {
    if target == 0 || conocido(target) {
        return;
    }
    let i = DITHER_NEXT.fetch_add(1, Relaxed) % CONOCIDOS;
    DITHER_TARGETS[i].store(target, Relaxed);
}

// ------------------------------------------------------------ motivos sin fallo

/// Por qué un dibujo no fue a la capa sin ser un [`Fallo`] de mezcla.
#[derive(Clone, Copy)]
enum Motivo {
    /// Interfaz sobre un destino que nunca recibió `PS_CopyDithering`.
    OtroDestino = 0,
    /// Programa que no es de interfaz sobre el destino final.
    NoUi = 1,
    /// El pipeline del host aún no estaba hecho.
    SinPipeline = 2,
    /// El destino no tiene copia en el host.
    SinCopia = 3,
    /// Dibujo indirecto (`ExecuteIndirect`): no se desvía.
    Indirecto = 4,
}
const MOTIVOS: usize = 5;
const MOTIVO_NOMBRE: [&str; MOTIVOS] = [
    "otro_destino",
    "no_ui",
    "sin_pipeline",
    "sin_copia",
    "indirecto",
];
static SILENCIOS: [AtomicU64; MOTIVOS] = [const { AtomicU64::new(0) }; MOTIVOS];

fn silencio(m: Motivo) -> bool {
    SILENCIOS[m as usize].fetch_add(1, Relaxed);
    false
}

// ------------------------------------------------------------ muestra

/// Cada 10 s se pide una muestra; empieza en el siguiente `Present` y dura
/// un fotograma: cada dibujo de interfaz, `PS_CopyDithering` o sobre un
/// destino final, con su programa, destino, mezcla y si fue a la capa.
static MUESTRA_PEDIDA: AtomicBool = AtomicBool::new(false);
static MUESTRA_ACTIVA: AtomicBool = AtomicBool::new(false);
static MUESTRA: Mutex<Vec<String>> = Mutex::new(Vec::new());
const MUESTRA_MAX: usize = 400;

fn muestra(id: u32, target: usize, pipeline: Option<This>, que: &str) {
    if !MUESTRA_ACTIVA.load(Relaxed) {
        return;
    }
    let mut m = MUESTRA.lock().unwrap_or_else(|e| e.into_inner());
    if m.len() >= MUESTRA_MAX {
        return;
    }
    let destino = crate::resource::host_copy(target as This).map_or_else(
        || "sin copia".to_owned(),
        |t| {
            // SAFETY: una textura viva.
            let d = unsafe { t.texture.GetDesc() };
            format!("{}x{} f{}", d.Width, d.Height, d.Format.0)
        },
    );
    let mezcla = pipeline
        .and_then(|p| crate::pipeline::host_pipeline(p))
        .map_or_else(
            || "-".to_owned(),
            |hp| {
                let ui = match &hp.ui {
                    Some(Ok(_)) => "variante".to_owned(),
                    Some(Err(f)) => format!("sin variante:{}", f.nombre()),
                    None => "sin variante".to_owned(),
                };
                let st: String = hp.state.chars().take(60).collect();
                format!("{ui}; {st}")
            },
        );
    let n = m.len();
    m.push(format!(
        "#{n} {} -> {target:#x} ({destino}{}) [{mezcla}] => {que}",
        crate::tv_parpadeo::name(id),
        if conocido(target) { ", final" } else { "" },
    ));
}

/// Un dibujo indirecto en el destino `target` con el programa `id`.
pub(crate) fn indirecto(target: This, id: u32) {
    let k = kind(id);
    if k == UI || conocido(target as usize) {
        if k == UI {
            silencio(Motivo::Indirecto);
        }
        muestra(id, target as usize, None, "juego: indirecto");
    }
}

static DESVIADOS: AtomicU64 = AtomicU64::new(0);
static COMPUESTOS: AtomicU64 = AtomicU64::new(0);
static FALLADOS: [AtomicU64; FALLOS] = [const { AtomicU64::new(0) }; FALLOS];

struct Capa {
    tex: Arc<crate::resource::HostTexture>,
    size: [u32; 2],
}

struct Estado {
    capa: Option<Capa>,
    /// Capas viejas (cambio de tamaño) hasta que ninguna lista las nombre.
    viejas: Vec<(u64, Arc<crate::resource::HostTexture>)>,
    /// Hay que borrarla antes del próximo dibujo (nueva, o un
    /// `PS_CopyDithering` empezó otro fotograma: va antes de su interfaz en
    /// la misma lista, así el borrado queda en orden en la GPU aunque el
    /// juego grabe por delante de su `Present`).
    borrar: bool,
    /// Se dibujó en ella desde el último `Present`.
    dibujada: bool,
    /// Dibujos desviados en el fotograma en curso.
    en_fotograma: u64,
}

static ESTADO: Mutex<Estado> = Mutex::new(Estado {
    capa: None,
    viejas: Vec::new(),
    borrar: true,
    dibujada: false,
    en_fotograma: 0,
});

fn estado() -> std::sync::MutexGuard<'static, Estado> {
    ESTADO.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn armed() -> bool {
    ARMED.load(Relaxed)
}

fn fallo(f: Fallo) -> bool {
    FALLADOS[f as usize].fetch_add(1, Relaxed);
    false
}

fn hacer_capa(
    host: &crate::host::Host,
    size: [u32; 2],
) -> Option<Arc<crate::resource::HostTexture>> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Alignment: 0,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: FORMATO,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: Default::default(),
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let clear = D3D12_CLEAR_VALUE {
        Format: FORMATO,
        Anonymous: D3D12_CLEAR_VALUE_0 { Color: [0.0; 4] },
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: creación simple de una textura; reposa en COMMON.
    let r = unsafe {
        host.device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            D3D12_RESOURCE_STATE_COMMON,
            Some(&raw const clear),
            &mut made,
        )
    };
    if let Err(e) = r {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(error = %e, "TV_UICAPA: la capa no se pudo crear (dicho una vez)");
        }
        return None;
    }
    let made = made?;
    crate::hostmem::committed(crate::hostmem::Pool::FrameGen, &heap, &made);
    crate::host::name(&made, || format!("TV_UICAPA capa {}x{}", size[0], size[1]));
    Some(Arc::new(crate::resource::HostTexture::own(made, 0)))
}

/// Antes de un dibujo en `list` con el programa `id` del pipeline `pipeline`
/// (el del host enlazado: `bound`), con `targets` destinos de color, el
/// primero `target`, y la vista de profundidad `dsv` (`None`: no se pudo
/// rehacer; `Some(None)`: sin profundidad). Si es de la interfaz sobre el
/// destino final, deja enlazados la capa y la variante y devuelve `true`:
/// quien llama dibuja y luego vuelve a enlazar sus destinos y su pipeline.
pub(crate) fn desviar(
    list: &crate::host::HostList,
    target: This,
    id: u32,
    pipeline: This,
    bound: usize,
    targets: usize,
    dsv: impl FnOnce() -> Option<Option<D3D12_CPU_DESCRIPTOR_HANDLE>>,
) -> bool {
    let t = target as usize;
    match kind(id) {
        DITHER => {
            conocer(t);
            estado().borrar = true;
            muestra(id, t, Some(pipeline), "PS_CopyDithering (juego)");
            return false;
        }
        UI => {}
        _ => {
            if conocido(t) {
                silencio(Motivo::NoUi);
                muestra(id, t, Some(pipeline), "juego: no es interfaz");
            }
            return false;
        }
    }
    if !conocido(t) {
        muestra(id, t, Some(pipeline), "juego: otro_destino");
        return silencio(Motivo::OtroDestino);
    }
    let r = desviar_ui(list, target, pipeline, bound, targets, dsv);
    if MUESTRA_ACTIVA.load(Relaxed) {
        let que = match r {
            Ok(()) => "CAPA".to_owned(),
            Err(Ok(f)) => format!("juego: fallo {}", f.nombre()),
            Err(Err(m)) => format!("juego: {}", MOTIVO_NOMBRE[m as usize]),
        };
        muestra(id, t, Some(pipeline), &que);
    }
    match r {
        Ok(()) => true,
        Err(Ok(f)) => fallo(f),
        Err(Err(m)) => silencio(m),
    }
}

/// [`desviar`] de un dibujo de interfaz sobre un destino final.
fn desviar_ui(
    list: &crate::host::HostList,
    target: This,
    pipeline: This,
    bound: usize,
    targets: usize,
    dsv: impl FnOnce() -> Option<Option<D3D12_CPU_DESCRIPTOR_HANDLE>>,
) -> Result<(), Result<Fallo, Motivo>> {
    if targets != 1 {
        return Err(Ok(Fallo::Varios));
    }
    let Some(hp) = crate::pipeline::host_pipeline(pipeline) else {
        return Err(Err(Motivo::SinPipeline));
    };
    if hp.pso.as_raw() as usize != bound {
        return Err(Ok(Fallo::Variante));
    }
    let pso = match hp.ui.as_ref() {
        Some(Ok(pso)) => pso,
        Some(Err(f)) => return Err(Ok(*f)),
        None => return Err(Ok(Fallo::Creacion)),
    };
    let Some(dsv) = dsv() else {
        return Err(Ok(Fallo::Profundidad));
    };
    let Some(source) = crate::resource::host_copy(target) else {
        return Err(Err(Motivo::SinCopia));
    };
    // SAFETY: una textura viva.
    let d = unsafe { source.texture.GetDesc() };
    let size = [d.Width as u32, d.Height];
    let Some(host) = crate::host::host() else {
        return Err(Err(Motivo::SinCopia));
    };
    let epoch = EPOCH.load(Relaxed);
    let mut st = estado();
    if st.capa.as_ref().is_none_or(|c| c.size != size) {
        let Some(tex) = hacer_capa(host, size) else {
            return Err(Ok(Fallo::Creacion));
        };
        if let Some(old) = st.capa.replace(Capa { tex, size }) {
            st.viejas.push((epoch, old.tex));
        }
        st.borrar = true;
    }
    let Some(capa) = st.capa.as_ref().map(|c| c.tex.clone()) else {
        return Err(Ok(Fallo::Creacion));
    };
    let view = D3D12_RENDER_TARGET_VIEW_DESC {
        Format: FORMATO,
        ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_RENDER_TARGET_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_RTV {
                MipSlice: 0,
                PlaneSlice: 0,
            },
        },
    };
    list.flush_pending_barriers();
    // COMMON -> RENDER_TARGET en esta lista; vuelve a COMMON al cerrarla
    // (`HostList::own_back`), así el Present la lee sin barreras.
    list.own_state(&capa, RENDER_TARGET);
    let rtv = host.rtv(0, Some(&capa.texture), Some(&view));
    list.note_gpu_work();
    // SAFETY: una lista abierta; la capa en RENDER_TARGET (arriba); la
    // variante, de la misma firma raíz que el pipeline enlazado.
    unsafe {
        if st.borrar {
            list.list.ClearRenderTargetView(rtv, &[0.0; 4], None);
            st.borrar = false;
            st.en_fotograma = 0;
        }
        list.list
            .OMSetRenderTargets(1, Some(&rtv), false, dsv.as_ref().map(std::ptr::from_ref));
        list.list.SetPipelineState(pso);
    }
    list.hold(Box::new((pso.clone(), capa)));
    st.dibujada = true;
    st.en_fotograma += 1;
    DESVIADOS.fetch_add(1, Relaxed);
    Ok(())
}

/// En cada `Present` del juego (antes de mostrarlo): la capa, si se dibujó
/// en este fotograma, para ponerla como plano encima de todo lo mostrado.
pub(crate) fn al_presentar() -> Option<Arc<crate::resource::HostTexture>> {
    let epoch = EPOCH.fetch_add(1, Relaxed);
    if MUESTRA_ACTIVA.swap(false, Relaxed) {
        let m = std::mem::take(&mut *MUESTRA.lock().unwrap_or_else(|e| e.into_inner()));
        tracing::info!(
            "TV_UICAPA muestra: un fotograma, {} dibujos (interfaz, PS_CopyDithering o sobre un destino final):\n{}",
            m.len(),
            m.join("\n")
        );
    }
    if MUESTRA_PEDIDA.swap(false, Relaxed) && armed() {
        MUESTRA_ACTIVA.store(true, Relaxed);
    }
    let mut st = estado();
    st.viejas.retain(|(at, _)| at + 8 > epoch);
    let capa = std::mem::take(&mut st.dibujada)
        .then(|| st.capa.as_ref().map(|c| c.tex.clone()))
        .flatten();
    let por_fotograma = st.en_fotograma;
    drop(st);
    if capa.is_some() {
        let n = COMPUESTOS.fetch_add(1, Relaxed);
        if n == 0 {
            tracing::info!(
                "TV_UICAPA: HUD en capa propia ({} pipelines UI, {} dibujos/fot)",
                VARIANTES.load(Relaxed),
                por_fotograma
            );
        }
    }
    informe();
    capa
}

/// Tras crear/encontrar la cadena de intercambio: si los dibujos que vienen
/// se desvían. Con generación de fotogramas (FSR por nuestro ritmo, la
/// cadena de AMD o DLSS-G); no con XeFG ni HDR (los planos convierten la
/// interfaz SDR a PQ).
pub(crate) fn armar(amd_swap_chain: bool) {
    // TV_FG_DS: en la cadena de AMD la capa es el "lienzo de interfaz" de
    // Demon's Souls (el juego queda sin HUD = imagen sin HUD para AMD; la capa
    // se dibuja encima en el búfer). Encendida ahí aunque LARP_TV_UICAPA no
    // esté a 1; =0 la apaga también ahí. Fuera de la cadena de AMD, como antes.
    static NO_APAGADA: OnceLock<bool> = OnceLock::new();
    let no_apagada = *NO_APAGADA.get_or_init(|| std::env::var("LARP_TV_UICAPA").map_or(true, |v| v.trim() != "0"));
    let on = (on() || (amd_swap_chain && no_apagada))
        && crate::dlssfg::generated_each() > 0
        && !crate::xefg::presents()
        && !crate::hdr::hdr_active();
    ARMED.store(on, Relaxed);
}

/// Si `t` es la capa (el plano que `al_presentar` añadió).
pub(crate) fn es_capa(t: &crate::resource::HostTexture) -> bool {
    estado()
        .capa
        .as_ref()
        .is_some_and(|c| std::ptr::eq(Arc::as_ptr(&c.tex), t))
}

static AMD_DADOS: AtomicU64 = AtomicU64::new(0);
static AMD_REGISTRADA: AtomicU64 = AtomicU64::new(0);

/// Un fotograma del juego por la cadena de AMD: `dado` con generación,
/// `registrada` la capa del HUD registrada con AMD.
pub(crate) fn nota_amd(dado: bool, registrada: bool) {
    AMD_DADOS.fetch_add(u64::from(dado), Relaxed);
    AMD_REGISTRADA.fetch_add(u64::from(registrada), Relaxed);
}

fn informe() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    static T0: OnceLock<std::time::Instant> = OnceLock::new();
    let now = T0.get_or_init(std::time::Instant::now).elapsed().as_secs();
    let next = NEXT.load(Relaxed);
    if now < next
        || NEXT
            .compare_exchange(next, now + 10, Relaxed, Relaxed)
            .is_err()
    {
        return;
    }
    let desviados = DESVIADOS.swap(0, Relaxed);
    let compuestos = COMPUESTOS.load(Relaxed);
    let fallos: Vec<String> = FALLADOS
        .iter()
        .enumerate()
        .filter_map(|(i, n)| {
            let n = n.swap(0, Relaxed);
            (n != 0).then(|| format!("{}={n}", Fallo::de(i).nombre()))
        })
        .collect();
    let silencios: Vec<String> = SILENCIOS
        .iter()
        .enumerate()
        .filter_map(|(i, n)| {
            let n = n.swap(0, Relaxed);
            (n != 0).then(|| format!("{}={n}", MOTIVO_NOMBRE[i]))
        })
        .collect();
    MUESTRA_PEDIDA.store(true, Relaxed);
    let (dados, registrada) = (AMD_DADOS.swap(0, Relaxed), AMD_REGISTRADA.swap(0, Relaxed));
    if crate::fsrfg::amd_swap_chain_on() {
        tracing::info!(
            "FSR FG AMD swapchain: {dados} frames given, UI layer registered {registrada}"
        );
    }
    if desviados == 0 && fallos.is_empty() && silencios.is_empty() {
        return;
    }
    let finales = DITHER_TARGETS
        .iter()
        .filter(|t| t.load(Relaxed) != 0)
        .count();
    tracing::info!(
        "TV_UICAPA: 10 s: {desviados} dibujos de interfaz a la capa, al juego por fallo: [{}], al juego sin fallo: [{}], destinos finales {finales}, fotogramas compuestos (total) {compuestos}, armado {}",
        fallos.join(" "),
        silencios.join(" "),
        armed()
    );
}
