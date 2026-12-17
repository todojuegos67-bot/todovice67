//! TodoVice 67 — TV_WEAVE (`LARP_TV_WEAVE=1`, apagado por defecto).
//! Mirar por delante y no esperar a lo que no hace falta; si algo no
//! cuadra, se hace lo de siempre (se pierde la ganancia, nunca el juego).
//!
//! 1. Espera dirigida por fence: el título bloquea en un fence (evento
//!    nulo) y antes se esperaba a que aterrizara TODO lo que vuela; ahora
//!    solo hasta que el fence llega al valor pedido ([`logic::targeted_done`]).
//! 2. Envío por grupos (`LARP_SEND_AS_PREPARED`): ya va encendido por
//!    defecto; aquí no se cambia (un envío a la vez es una regla del host).
//! 3. Poll-wait del hilo principal (`apps/larp` `hooks::poll_wait`): se
//!    enciende también con este interruptor.
//! 4. Línea `TV_WEAVE:` cada 10 s.
//!
//! Apagado: [`on`] devuelve false y cada sitio llama a lo de siempre.

#[path = "tv_weave/logic.rs"]
mod logic;
pub(crate) use logic::targeted_done;

use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

const EVERY_MS: u64 = 10_000;

/// El interruptor, leído una vez.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_TV_WEAVE").is_ok_and(|s| matches!(s.trim(), "1" | "on" | "true"));
        if on {
            tracing::info!("TV_WEAVE: encendido (espera dirigida por fence + poll-wait; envío por grupos como esté)");
        }
        on
    })
}

/// Esperas dirigidas: [n, salieron por valor, fallback (todo aterrizado
/// antes del valor), µs esperados, µs ahorrados medidos, vuelos dejados en
/// el aire al salir, ahorros sin medir (ya había otro pendiente)].
static FENCE: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
/// Salida temprana pendiente de medir: (cuándo, último vuelo en el aire).
static EARLY: Mutex<Option<(Instant, u64)>> = Mutex::new(None);
/// Poll-wait (de `apps/larp`): [rápidas, fallbacks al Sleep, µs ahorrados].
static POLL: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static FRAMES: AtomicU64 = AtomicU64::new(0);
static LAST: AtomicU64 = AtomicU64::new(0);

/// Una espera dirigida acabada: `us` esperados; `early`: salió por valor
/// con `left` vuelos aún en el aire, el último con número `last`.
pub(crate) fn fence_wait(us: u64, early: bool, left: u64, last: u64) {
    FENCE[0].fetch_add(1, Relaxed);
    FENCE[3].fetch_add(us, Relaxed);
    if !early {
        FENCE[2].fetch_add(1, Relaxed);
        return;
    }
    FENCE[1].fetch_add(1, Relaxed);
    FENCE[5].fetch_add(left, Relaxed);
    if left > 0 {
        let mut e = EARLY.lock().unwrap_or_else(|e| e.into_inner());
        if e.is_none() {
            *e = Some((Instant::now(), last));
        } else {
            FENCE[6].fetch_add(1, Relaxed);
        }
    }
}

/// Desde `relay_land`: aterrizó hasta el vuelo `finished`. Lo que tardó
/// desde una salida temprana hasta aterrizar lo que la espera completa
/// habría esperado es el ahorro medido.
pub(crate) fn landed(finished: u64) {
    let mut e = EARLY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, last)) = *e
        && finished >= last
    {
        FENCE[4].fetch_add(at.elapsed().as_micros() as u64, Relaxed);
        *e = None;
    }
}

/// Desde el poll-wait de `apps/larp` (cada 10 s): llamadas rápidas,
/// fallbacks al Sleep original y µs ahorrados estimados.
pub fn poll(fast: u64, slow: u64, saved_us: u64) {
    POLL[0].fetch_add(fast, Relaxed);
    POLL[1].fetch_add(slow, Relaxed);
    POLL[2].fetch_add(saved_us, Relaxed);
}

/// Una vez por segundo con los fotogramas de ese segundo.
pub(crate) fn second(frames: f64) {
    if !on() {
        return;
    }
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
    let secs = (now - last) as f64 / 1000.0;
    let f = FRAMES.swap(0, Relaxed).max(1) as f64;
    let per = |us: u64| us as f64 / 1000.0 / f;
    let fe: [u64; 7] = std::array::from_fn(|i| FENCE[i].swap(0, Relaxed));
    let po: [u64; 3] = std::array::from_fn(|i| POLL[i].swap(0, Relaxed));
    tracing::info!(
        "TV_WEAVE: {:.1} fps | fence: ahorro={:.2} ms/fot espera={:.2} ms/fot n={} por_valor={} fallback_todo_aterrizado={} \
         vuelos_dejados_en_el_aire={:.1}/espera sin_medir={} | poll-wait: ahorro_est={:.2} ms/fot rapidas={} fallback_sleep={} | \
         envio_por_grupos: sin cambios (ver 'send as prepared') | total_ahorro={:.2} ms/fot",
        f / secs,
        per(fe[4]),
        per(fe[3]),
        fe[0],
        fe[1],
        fe[2],
        if fe[1] > 0 { fe[5] as f64 / fe[1] as f64 } else { 0.0 },
        fe[6],
        per(po[2]),
        po[0],
        po[1],
        per(fe[4] + po[2]),
    );
}
