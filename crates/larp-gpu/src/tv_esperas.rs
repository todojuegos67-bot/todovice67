//! TodoVice 67: medida de esperas (`TV_ESPERAS:`, info, cada 10 s, también
//! en release). Solo mide: no cambia cuándo ni cuánto se espera.
//!
//! 1. Esperas del hilo que envía por los vuelos en el aire (`relay_wait`),
//!    por motivo (los `WHY_` de `crate::host`): ms totales y número.
//! 2. Esperas para mirar lo que guardan las colas (`queue::release_waited`):
//!    llamadas de cola del título, presents, señales de fence, hilo de
//!    aterrizaje, vigilante de valores de memoria.
//! 3. `settle_for_fence` (el título bloquea en un fence con evento nulo):
//!    se espera a que aterrice TODO lo que vuela; aquí además se apunta
//!    cuándo el fence llegó al valor que el título pedía. Lo que pasa entre
//!    ese momento y el final de la espera es lo que una espera dirigida
//!    (solo hasta el vuelo necesario) habría ahorrado.

use std::cell::Cell;
use std::sync::atomic::Ordering::{Acquire, Relaxed};
use std::sync::atomic::AtomicU64;

const EVERY_MS: u64 = 10_000;
const WHYS: usize = 11;
const WHY_NAMES: [&str; WHYS] =
    ["?0", "?1", "sincrona(submit/present)", "?3", "valor_memoria", "memoria_cambiada", "lectura_memoria", "paso_nuestro", "listas_en_el_aire", "?9", "fence_bloqueante"];

static RELAY_US: [AtomicU64; WHYS] = [const { AtomicU64::new(0) }; WHYS];
static RELAY_N: [AtomicU64; WHYS] = [const { AtomicU64::new(0) }; WHYS];
static QUEUE_US: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

static FENCE_N: AtomicU64 = AtomicU64::new(0);
static FENCE_US: AtomicU64 = AtomicU64::new(0);
/// Microsegundos desde que el fence llegó al valor pedido hasta el final.
static FENCE_SPARE_US: AtomicU64 = AtomicU64::new(0);
/// Esperas en que el valor ya estaba cumplido al empezar.
static FENCE_ALREADY: AtomicU64 = AtomicU64::new(0);
/// Esperas en que el valor solo se cumplió al aterrizar todo.
static FENCE_AT_END: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);
static LAST: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// (dirección del `AtomicU64` del fence, valor pedido) durante un
    /// `settle_for_fence` de este hilo.
    static TARGET: Cell<(usize, u64)> = const { Cell::new((0, 0)) };
}

/// `settle` con el fence `value_of` / valor `wanted` apuntados para la
/// medida de [`relay_wait_fence`].
pub(crate) fn with_fence_target(value_of: &AtomicU64, wanted: u64, settle: impl FnOnce()) {
    TARGET.with(|t| t.set((std::ptr::from_ref(value_of) as usize, wanted)));
    settle();
    TARGET.with(|t| t.set((0, 0)));
}

/// Si hay un fence apuntado en este hilo, si ya llegó al valor pedido.
#[inline]
pub(crate) fn fence_reached() -> Option<bool> {
    let (at, wanted) = TARGET.with(Cell::get);
    if at == 0 {
        return None;
    }
    // SAFETY: el fence vive durante `with_fence_target` (su llamador lo tiene).
    Some(unsafe { &*(at as *const AtomicU64) }.load(Acquire) >= wanted)
}

/// Una espera por los vuelos (`crate::host` `relay_wait`) de `us` por `why`.
#[inline]
pub(crate) fn relay(why: usize, us: u64) {
    let i = why.min(WHYS - 1);
    RELAY_US[i].fetch_add(us, Relaxed);
    RELAY_N[i].fetch_add(1, Relaxed);
}

/// Una espera de `settle_for_fence`: `total_us`; `met_after_us`: cuándo
/// llegó el fence al valor pedido (None: no se vio antes del final).
pub(crate) fn fence_settle(total_us: u64, met_after_us: Option<u64>) {
    FENCE_N.fetch_add(1, Relaxed);
    FENCE_US.fetch_add(total_us, Relaxed);
    match met_after_us {
        Some(0) => {
            FENCE_ALREADY.fetch_add(1, Relaxed);
            FENCE_SPARE_US.fetch_add(total_us, Relaxed);
        }
        Some(at) => {
            FENCE_SPARE_US.fetch_add(total_us.saturating_sub(at), Relaxed);
        }
        None => {
            FENCE_AT_END.fetch_add(1, Relaxed);
        }
    }
}

/// Lo que `queue::release_waited` devolvió (µs, ya puesto a cero allí).
pub(crate) fn queue_waits(us: &[u64; 5]) {
    for (i, &u) in us.iter().enumerate() {
        QUEUE_US[i].fetch_add(u, Relaxed);
    }
}

/// Una vez por segundo (la línea de fotogramas), con los fotogramas de ese
/// segundo; escribe cada [`EVERY_MS`].
pub(crate) fn second(frames: f64) {
    FRAMES.fetch_add(frames.max(0.0) as u64, Relaxed);
    let now = crate::host::now_ms();
    let last = LAST.load(Relaxed);
    if last == 0 {
        LAST.store(now, Relaxed);
        return;
    }
    if now.saturating_sub(last) < EVERY_MS || LAST.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let f = FRAMES.swap(0, Relaxed).max(1) as f64;
    let per = |us: u64| us as f64 / 1000.0 / f;
    let mut relay = String::new();
    let mut relay_total = 0u64;
    for i in 0..WHYS {
        let us = RELAY_US[i].swap(0, Relaxed);
        let n = RELAY_N[i].swap(0, Relaxed);
        relay_total += us;
        if n > 0 {
            relay.push_str(&format!(" {}={:.2}ms/fot(n={n})", WHY_NAMES[i], per(us)));
        }
    }
    let q: [u64; 5] = std::array::from_fn(|i| QUEUE_US[i].swap(0, Relaxed));
    let fence_n = FENCE_N.swap(0, Relaxed);
    let fence_us = FENCE_US.swap(0, Relaxed);
    let spare = FENCE_SPARE_US.swap(0, Relaxed);
    let already = FENCE_ALREADY.swap(0, Relaxed);
    let at_end = FENCE_AT_END.swap(0, Relaxed);
    tracing::info!(
        "TV_ESPERAS: {f:.0} fot | vuelos(relay_wait) total={:.2}ms/fot:{relay} | colas: llamadas_titulo={:.2} presents={:.2} \
         senales_fence={:.2} aterrizaje={:.2} vigilante_valores={:.2} ms/fot | settle_for_fence n={fence_n} espera={:.2}ms/fot \
         sobrante(tras cumplirse el valor pedido)={:.2}ms/fot => ahorro_dirigida_est={:.2}ms/fot (ya_cumplido_al_empezar={already} \
         cumplido_solo_al_final={at_end})",
        per(relay_total),
        per(q[0]),
        per(q[1]),
        per(q[2]),
        per(q[3]),
        per(q[4]),
        per(fence_us),
        per(spare),
        per(spare),
    );
}
