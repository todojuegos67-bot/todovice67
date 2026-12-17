//! TodoVice 67: medida de parpadeos (`TV_PARPADEO:`, info, cada 10 s).
//! Solo mide: nada de lo que hace cambia lo que se graba, se envía o se
//! dibuja. En los caminos calientes, atómicos sin cerrojo (una carga en el
//! caso común); los textos se hacen solo en sucesos raros o en la línea.
//!
//! 1. Esperas de un valor de memoria no cumplidas en un present
//!    (`crate::queue` `drain_held`): cola, dirección, valor esperado y
//!    leído, ms desde que se grabó la espera, el pase que la consume (la
//!    primera lista detrás) y el productor probable (lo pendiente y lo
//!    último enviado en las otras colas).
//! 2. Draws/dispatches saltados por motivo y los 3 shaders que más.
//! 3. Pases de sombras (solo profundidad, sin render targets) por
//!    fotograma, y fotogramas con un cambio de más del 20 % respecto al
//!    anterior.
//! 4. Fotogramas en que un render target/profundidad que casi siempre se
//!    escribe primero se leyó antes de escribirlo (contenido viejo).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize};

const EVERY_MS: u64 = 10_000;

// ---------------------------------------------------------------- nombres

struct Names {
    ids: HashMap<Box<str>, u32>,
    names: Vec<Box<str>>,
}

static NAMES: Mutex<Option<Names>> = Mutex::new(None);

/// Nombre sin grupo (`grupo:`) ni sufijo de hash (`_445ed429`).
fn bare(name: &str) -> &str {
    let name = name.rsplit(':').next().unwrap_or(name);
    match name.rsplit_once('_') {
        Some((head, tail)) if tail.len() == 8 && tail.bytes().all(|b| b.is_ascii_hexdigit()) => head,
        _ => name,
    }
}

/// Número del nombre de programa (0: ninguno). Se llama al crear un
/// pipeline, nunca al dibujar.
pub(crate) fn intern(name: Option<&str>) -> u32 {
    let Some(name) = name else { return 0 };
    let name = bare(name);
    let mut guard = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    let n = guard.get_or_insert_with(|| Names { ids: HashMap::new(), names: Vec::new() });
    if let Some(&id) = n.ids.get(name) {
        return id;
    }
    n.names.push(name.into());
    let id = n.names.len() as u32;
    n.ids.insert(name.into(), id);
    crate::tv_nan::named(id, name);
    crate::tv_uicapa::named(id, name);
    id
}

pub(crate) fn name(id: u32) -> String {
    if id == 0 {
        return "?".to_owned();
    }
    let guard = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .as_ref()
        .and_then(|n| n.names.get(id as usize - 1))
        .map_or_else(|| "?".to_owned(), |s| s.to_string())
}

// ------------------------------------------------- pases por lista y cola

/// Un draw o dispatch que se grabó en `list` con el programa `id`.
#[inline]
pub(crate) fn recorded(list: &crate::host::HostList, id: u32) {
    if id == 0 {
        return;
    }
    if list.tv_first.load(Relaxed) == 0 {
        list.tv_first.store(id, Relaxed);
    }
    if list.tv_last.load(Relaxed) != id {
        list.tv_last.store(id, Relaxed);
    }
}

const QUEUES: usize = 16;
static SENT_Q: [AtomicUsize; QUEUES] = [const { AtomicUsize::new(0) }; QUEUES];
static SENT_NAME: [AtomicU32; QUEUES] = [const { AtomicU32::new(0) }; QUEUES];

/// La cola `q` envía un trozo cuyo último pase es `id` (una vez por envío).
pub(crate) fn submitted(q: usize, id: u32) {
    if id == 0 {
        return;
    }
    for i in 0..QUEUES {
        let at = SENT_Q[i].load(Relaxed);
        let mine = at == q
            || (at == 0 && SENT_Q[i].compare_exchange(0, q, Relaxed, Relaxed).map_or_else(|cur| cur == q, |_| true));
        if mine {
            SENT_NAME[i].store(id, Relaxed);
            return;
        }
    }
}

/// Lo último enviado por las colas que no son `q`.
pub(crate) fn sent_by_others(q: usize) -> String {
    let mut out = String::new();
    for i in 0..QUEUES {
        let at = SENT_Q[i].load(Relaxed);
        if at == 0 || at == q {
            continue;
        }
        let _ = write!(out, "{}{at:#x}:{}", if out.is_empty() { "" } else { "," }, name(SENT_NAME[i].load(Relaxed)));
    }
    if out.is_empty() { "-".to_owned() } else { out }
}

/// Primer y último pase de una lista (para los textos de las esperas).
pub(crate) fn list_names(list: &crate::host::HostList) -> String {
    format!("{}..{}", name(list.tv_first.load(Relaxed)), name(list.tv_last.load(Relaxed)))
}

// ------------------------------------------------------ 1. esperas al present

static UNMET: AtomicU64 = AtomicU64::new(0);
static UNMET_TOTAL: AtomicU64 = AtomicU64::new(0);
static UNMET_TEXT: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Una espera de un valor de memoria pasada sin cumplir en un present
/// (raro); `detail` se hace solo si cabe en la línea.
pub(crate) fn unmet(detail: impl FnOnce() -> String) {
    UNMET_TOTAL.fetch_add(1, Relaxed);
    if UNMET.fetch_add(1, Relaxed) < 4 {
        let text = detail();
        UNMET_TEXT.lock().unwrap_or_else(|e| e.into_inner()).push(text);
    }
}

// ---------------------------------------------------------- 2. saltados

/// Motivos de un draw/dispatch no ejecutado.
#[derive(Clone, Copy)]
#[repr(u8)]
pub(crate) enum Skip {
    /// Sin pipeline del host (no traduce, se está haciendo o falta).
    NoPipeline = 0,
    /// Shader en la lista de saltados (`LARP_SKIP_*`).
    Listed = 1,
    /// Constructor de estructuras RT de la consola (nunca corre).
    Builder = 2,
    /// Fallo al enlazar: recurso, vista o raíz que falta.
    Bind = 3,
    /// Falta buffer de vértices/índices o la expansión de rectángulos.
    Geometry = 4,
    /// Tipo no soportado (rectángulos indexados, gráfico en dispatch...).
    Unsupported = 5,
    /// Recortado por la capa (máscara de muestras del quad).
    Masked = 6,
    /// Ejecución indirecta rechazada.
    Indirect = 7,
}
const SKIP_NAMES: [&str; 8] =
    ["sin_pipeline", "saltado_lista", "constructor_rt", "enlace(recurso/vista)", "geometria", "no_soportado", "recortado_capa", "indirecto"];

static SKIPS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
static SKIP_FRAME: AtomicU64 = AtomicU64::new(0);
static SKIP_FRAME_MAX: AtomicU64 = AtomicU64::new(0);

const TOP: usize = 128;
static TOP_ID: [AtomicU32; TOP] = [const { AtomicU32::new(0) }; TOP];
static TOP_N: [AtomicU64; TOP] = [const { AtomicU64::new(0) }; TOP];

/// Un draw o dispatch no ejecutado por `why`, del programa `id`.
#[inline]
pub(crate) fn skipped(why: Skip, id: u32) {
    SKIPS[why as usize].fetch_add(1, Relaxed);
    SKIP_FRAME.fetch_add(1, Relaxed);
    if id == 0 {
        return;
    }
    let start = (id as usize).wrapping_mul(0x9E37_79B9) % TOP;
    for k in 0..8 {
        let i = (start + k) % TOP;
        let at = TOP_ID[i].load(Relaxed);
        let mine = at == id
            || (at == 0 && TOP_ID[i].compare_exchange(0, id, Relaxed, Relaxed).map_or_else(|cur| cur == id, |_| true));
        if mine {
            TOP_N[i].fetch_add(1, Relaxed);
            return;
        }
    }
}

// ---------------------------------------------------------- 3. sombras

static SHADOW_FRAME: AtomicU64 = AtomicU64::new(0);
static SHADOW_PREV: AtomicU64 = AtomicU64::new(0);
static SHADOW_SUM: AtomicU64 = AtomicU64::new(0);
static SHADOW_MIN: AtomicU64 = AtomicU64::new(u64::MAX);
static SHADOW_MAX: AtomicU64 = AtomicU64::new(0);
static SHADOW_JUMPS: AtomicU64 = AtomicU64::new(0);

/// Un pase nuevo de solo profundidad (sin render targets).
#[inline]
pub(crate) fn shadow_pass() {
    SHADOW_FRAME.fetch_add(1, Relaxed);
}

// ------------------------------------------------- 4. leído antes de escrito

static STALE_FRAME: AtomicU64 = AtomicU64::new(0);
static STALE_FRAMES: AtomicU64 = AtomicU64::new(0);
static STALE_READS: AtomicU64 = AtomicU64::new(0);
static STALE_TEXT: Mutex<Vec<String>> = Mutex::new(Vec::new());
static STALE_NOTED: AtomicU64 = AtomicU64::new(0);
/// De las texturas leídas primero anotadas, cuántas están en el alias pool.
static STALE_POOLED: AtomicU64 = AtomicU64::new(0);

/// Formatos DXGI de las texturas que el título lee antes de escribir
/// (log de 130eabc): con `LARP_TV_ALIAS=1` van con memoria propia
/// (`crate::poolheap` `AliasPolicy`). 53 R16_TYPELESS (cascadas de sombra),
/// 24 R10G10B10A2_TYPELESS, 28 R8G8B8A8_UNORM, 54 R16_FLOAT, 41 R32_FLOAT.
pub(crate) const KEEP_FORMATS: [i32; 5] = [53, 24, 28, 54, 41];

/// `LARP_TV_ALIAS=1`.
pub(crate) fn tv_alias() -> bool {
    std::env::var("LARP_TV_ALIAS").as_deref() == Ok("1")
}

/// Texturas del host colocadas en el alias pool (puntero COM).
static POOLED: Mutex<Vec<usize>> = Mutex::new(Vec::new());

pub(crate) fn pooled(t: &windows::Win32::Graphics::Direct3D12::ID3D12Resource) {
    use windows::core::Interface;
    POOLED.lock().unwrap_or_else(|e| e.into_inner()).push(t.as_raw() as usize);
}

fn is_pooled(t: &windows::Win32::Graphics::Direct3D12::ID3D12Resource) -> bool {
    use windows::core::Interface;
    POOLED.lock().unwrap_or_else(|e| e.into_inner()).contains(&(t.as_raw() as usize))
}

/// Uso de una textura del título por una lista (`HostList::uses`, antes
/// de lo demás). `wanted`: estado legado pedido.
#[inline]
pub(crate) fn texture_use(copy: &crate::resource::HostTexture, wanted: u32) {
    const TARGET: u32 = 0x4 | 0x10; // RENDER_TARGET, DEPTH_WRITE
    const READ: u32 = 0x40 | 0x80 | 0x800; // lecturas de shader, origen de copia
    let frame = crate::frame::current();
    if copy.tv_pf_frame.load(Relaxed) == frame || copy.tv_pf_frame.swap(frame, Relaxed) == frame {
        return;
    }
    // Primer uso de esta textura en este fotograma (un solo hilo llega).
    if wanted & TARGET != 0 {
        copy.tv_pf_write.fetch_add(1, Relaxed);
        return;
    }
    if wanted & READ == 0 {
        return;
    }
    let writes = copy.tv_pf_write.load(Relaxed);
    let reads = u64::from(copy.tv_pf_read.fetch_add(1, Relaxed)) + 1;
    // "Casi siempre se escribe primero": 30+ fotogramas así y 4 veces más
    // que los leídos primero.
    if writes >= 30 && u64::from(writes) > 4 * reads {
        STALE_FRAME.fetch_add(1, Relaxed);
        STALE_READS.fetch_add(1, Relaxed);
        stale_causes(copy, frame);
        if STALE_NOTED.fetch_add(1, Relaxed) < 3 {
            // SAFETY: una textura viva del host.
            let d = unsafe { copy.texture.GetDesc() };
            let pool = if is_pooled(&copy.texture) { " pool" } else { "" };
            let text = format!("{}x{} f{}{pool} (escrita primero {writes} fot, leida primero {reads})", d.Width, d.Height, d.Format.0);
            if !pool.is_empty() {
                STALE_POOLED.fetch_add(1, Relaxed);
            }
            STALE_TEXT.lock().unwrap_or_else(|e| e.into_inner()).push(text);
        }
    }
}

// ------------------------------- 5. qué hizo la capa antes de esas lecturas

/// Cosas de la capa que pueden dejar viejo o vacío el contenido de una
/// textura (se apunta el fotograma en que pasaron; sin cerrojo).
#[derive(Clone, Copy)]
#[repr(u8)]
pub(crate) enum Ev {
    /// Copias de ventanas/buffers soltadas (frías u ociosas, `crate::shadow`).
    LetGo = 0,
    /// Textura dada a la cola de residencia (`crate::residency::enqueue`).
    Residency = 1,
    /// Cambio de niveles de mip en streaming (`crate::mips::set_levels`).
    Mips = 2,
}

/// Fotogramas hacia atrás en que se busca una causa.
const BACK: u64 = 8;
static EV_FRAME: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// `ev` pasó en este fotograma (una carga y, si cambia, un store).
#[inline]
pub(crate) fn layer_event(ev: Ev) {
    let f = crate::frame::current().wrapping_add(1);
    let at = &EV_FRAME[ev as usize];
    if at.load(Relaxed) != f {
        at.store(f, Relaxed);
    }
}

const MADE_SLOTS: usize = 256;
static MADE_KEY: [AtomicU64; MADE_SLOTS] = [const { AtomicU64::new(0) }; MADE_SLOTS];
static MADE_FRAME: [AtomicU64; MADE_SLOTS] = [const { AtomicU64::new(0) }; MADE_SLOTS];

fn made_key(width: u64, height: u32, format: i32) -> u64 {
    (width & 0xFF_FFFF) << 40 | u64::from(height & 0xF_FFFF) << 20 | u64::from(format as u32 & 0xF_FFFF) | 1 << 63
}

/// Se hizo una copia del host de `width`x`height` formato `format` (al crear
/// o re-crear una textura; las de mismo tamaño y formato comparten hueco).
pub(crate) fn texture_made(width: u64, height: u32, format: i32) {
    let key = made_key(width, height, format);
    let i = (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as usize % MADE_SLOTS;
    MADE_KEY[i].store(key, Relaxed);
    MADE_FRAME[i].store(crate::frame::current().wrapping_add(1), Relaxed);
}

fn made_lately(key: u64, frame: u64) -> bool {
    let i = (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as usize % MADE_SLOTS;
    MADE_KEY[i].load(Relaxed) == key && recent(MADE_FRAME[i].load(Relaxed), frame)
}

fn recent(at: u64, frame: u64) -> bool {
    at != 0 && frame.wrapping_add(1).saturating_sub(at) <= BACK
}

const CAUSES: usize = 6;
const CAUSE_NAMES: [&str; CAUSES] = ["alias_pool", "recreada", "copias_soltadas", "residencia", "mips_streaming", "ninguna"];
/// Todas las lecturas antes de escribir / solo el atlas de sombras.
static CAUSE: [AtomicU64; CAUSES] = [const { AtomicU64::new(0) }; CAUSES];
static ATLAS_CAUSE: [AtomicU64; CAUSES] = [const { AtomicU64::new(0) }; CAUSES];
static ATLAS_READS: AtomicU64 = AtomicU64::new(0);
/// Fotogramas con lectura antes de escribir y pases de sombra un 20 % por
/// debajo del fotograma anterior.
static STALE_SHADOW_DROP: AtomicU64 = AtomicU64::new(0);

/// Una lectura antes de escribir de `copy` en `frame`: qué hizo la capa.
fn stale_causes(copy: &crate::resource::HostTexture, frame: u64) {
    // SAFETY: una textura viva del host.
    let d = unsafe { copy.texture.GetDesc() };
    let atlas = d.Width == 2048 && d.Height == 8192 && d.Format.0 == 53;
    if atlas {
        ATLAS_READS.fetch_add(1, Relaxed);
    }
    let found = [
        is_pooled(&copy.texture),
        made_lately(made_key(d.Width, d.Height, d.Format.0), frame),
        recent(EV_FRAME[Ev::LetGo as usize].load(Relaxed), frame),
        recent(EV_FRAME[Ev::Residency as usize].load(Relaxed), frame),
        recent(EV_FRAME[Ev::Mips as usize].load(Relaxed), frame),
    ];
    let mut any = false;
    for (i, &hit) in found.iter().enumerate() {
        if hit {
            any = true;
            CAUSE[i].fetch_add(1, Relaxed);
            if atlas {
                ATLAS_CAUSE[i].fetch_add(1, Relaxed);
            }
        }
    }
    if !any {
        CAUSE[CAUSES - 1].fetch_add(1, Relaxed);
        if atlas {
            ATLAS_CAUSE[CAUSES - 1].fetch_add(1, Relaxed);
        }
    }
}

fn causes_text(c: &[AtomicU64; CAUSES]) -> String {
    let mut out = String::new();
    for (i, n) in c.iter().enumerate() {
        let _ = write!(out, "{}{}={}", if i == 0 { "" } else { " " }, CAUSE_NAMES[i], n.swap(0, Relaxed));
    }
    out
}

// ---------------------------------------------------------- fotograma y línea

static FRAMES: AtomicU64 = AtomicU64::new(0);

/// Tras cada present (`crate::queue` `present`).
pub(crate) fn frame_end() {
    FRAMES.fetch_add(1, Relaxed);
    let skips = SKIP_FRAME.swap(0, Relaxed);
    SKIP_FRAME_MAX.fetch_max(skips, Relaxed);
    let stale = STALE_FRAME.swap(0, Relaxed) != 0;
    if stale {
        STALE_FRAMES.fetch_add(1, Relaxed);
    }
    let shadow = SHADOW_FRAME.swap(0, Relaxed);
    let prev = SHADOW_PREV.swap(shadow, Relaxed);
    if stale && prev > 0 && shadow * 5 < prev * 4 {
        STALE_SHADOW_DROP.fetch_add(1, Relaxed);
    }
    SHADOW_SUM.fetch_add(shadow, Relaxed);
    SHADOW_MIN.fetch_min(shadow, Relaxed);
    SHADOW_MAX.fetch_max(shadow, Relaxed);
    if prev > 0 && shadow.abs_diff(prev) * 5 > prev {
        SHADOW_JUMPS.fetch_add(1, Relaxed);
    }
}

static LAST: AtomicU64 = AtomicU64::new(0);

/// Una vez por segundo (la línea de fotogramas); escribe cada [`EVERY_MS`].
pub(crate) fn second() {
    let now = crate::host::now_ms();
    let last = LAST.load(Relaxed);
    if last == 0 {
        LAST.store(now, Relaxed);
        return;
    }
    if now.saturating_sub(last) < EVERY_MS || LAST.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let frames = FRAMES.swap(0, Relaxed).max(1);
    // 1
    let unmet = UNMET.swap(0, Relaxed);
    let unmet_text = std::mem::take(&mut *UNMET_TEXT.lock().unwrap_or_else(|e| e.into_inner()));
    // 2
    let skips: [u64; 8] = std::array::from_fn(|i| SKIPS[i].swap(0, Relaxed));
    let skip_total: u64 = skips.iter().sum();
    let skip_max = SKIP_FRAME_MAX.swap(0, Relaxed);
    let mut top: Vec<(u64, u32)> = (0..TOP)
        .filter_map(|i| {
            let n = TOP_N[i].swap(0, Relaxed);
            (n > 0).then(|| (n, TOP_ID[i].load(Relaxed)))
        })
        .collect();
    top.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    let mut reasons = String::new();
    for (i, &n) in skips.iter().enumerate() {
        if n > 0 {
            let _ = write!(reasons, " {}={n}", SKIP_NAMES[i]);
        }
    }
    let top: Vec<String> = top.iter().take(3).map(|&(n, id)| format!("{}x{n}", name(id))).collect();
    // 3
    let sum = SHADOW_SUM.swap(0, Relaxed);
    let min = SHADOW_MIN.swap(u64::MAX, Relaxed);
    let max = SHADOW_MAX.swap(0, Relaxed);
    let jumps = SHADOW_JUMPS.swap(0, Relaxed);
    // 4
    let stale_frames = STALE_FRAMES.swap(0, Relaxed);
    let stale_reads = STALE_READS.swap(0, Relaxed);
    STALE_NOTED.store(0, Relaxed);
    let stale_pooled = STALE_POOLED.swap(0, Relaxed);
    let stale_text = std::mem::take(&mut *STALE_TEXT.lock().unwrap_or_else(|e| e.into_inner()));
    // 5
    let causes = causes_text(&CAUSE);
    let atlas_reads = ATLAS_READS.swap(0, Relaxed);
    let atlas_causes = causes_text(&ATLAS_CAUSE);
    let shadow_drop = STALE_SHADOW_DROP.swap(0, Relaxed);
    tracing::info!(
        "TV_PARPADEO: {frames} fot | 1 esperas_no_cumplidas={unmet} (total {}) {:?} | 2 saltados={skip_total} ({:.2}/fot, max/fot {skip_max}){reasons} top={top:?} | \
         3 sombras/fot media={:.1} min={} max={max} cambios>20%={jumps} | 4 leido_antes_de_escrito: fot={stale_frames} lecturas={stale_reads} {:?} en_alias_pool={stale_pooled} (TV_ALIAS={}, formatos aparte {:?}) | \
         5 causa_en_{BACK}_fot_previos: {causes} | atlas_sombras_2048x8192_f53 lecturas={atlas_reads}: {atlas_causes} | fot_con_lectura_y_pases_sombra_-20%={shadow_drop}",
        UNMET_TOTAL.load(Relaxed),
        unmet_text,
        skip_total as f64 / frames as f64,
        sum as f64 / frames as f64,
        if min == u64::MAX { 0 } else { min },
        stale_text,
        u8::from(tv_alias()),
        if tv_alias() { &KEEP_FORMATS[..] } else { &[][..] },
    );
}
