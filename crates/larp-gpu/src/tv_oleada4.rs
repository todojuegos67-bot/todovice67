//! TodoVice 67, oleada 4 (`LARP_TV_OLEADA4=1`; apagado = idéntico).
//!
//! Reciclado de los `Vec<u32>` de las constantes raíz (`draw::Root::Constants`).
//! Sin él, cada lista (`State::clear` -> `Vec::reuse`) suelta todos sus
//! vectores de constantes y el primer `set_constants` de cada slot en la
//! lista siguiente vuelve a pedir memoria; y cada vez que un slot pasa de
//! constantes a tabla/vista (otra firma raíz) y vuelve, otro free + malloc.
//! Con el interruptor, los vectores soltados van a un pequeño almacén por
//! `State` y el siguiente `set_constants` los toma vacíos (len 0): el
//! contenido que queda es exactamente el mismo que con `Vec::new()`, porque
//! `set_constants` hace `resize(end, 0)` y copia los valores igual.
//!
//! Lógica pura (sin Windows) para poder probarla con rustc en Linux.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Vectores guardados como mucho por `State` (las firmas raíz del título
/// tienen pocas ranuras de constantes).
pub(crate) const POOL_MAX: usize = 32;
/// Capacidad máxima (u32) que se guarda: más grande se suelta (no retener RAM).
pub(crate) const CAP_MAX: usize = 1024;
/// Coste estimado ahorrado por cada malloc+free evitado (ns), conservador.
const NS_PER_HIT: u64 = 60;

pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_TV_OLEADA4").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("TV_OLEADA4: on (reciclado de vectores de constantes raíz)");
        }
        on
    })
}

static HITS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);
static GIVEN: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// Contadores locales del hilo, volcados a los globales cada 256 tomas
/// (nada de atómicos compartidos por cada draw).
#[derive(Default)]
struct Local {
    hits: u64,
    misses: u64,
    given: u64,
    dropped: u64,
}

impl Local {
    fn flush_if(&mut self, force: bool) {
        if force || self.hits + self.misses >= 256 {
            HITS.fetch_add(std::mem::take(&mut self.hits), Relaxed);
            MISSES.fetch_add(std::mem::take(&mut self.misses), Relaxed);
            GIVEN.fetch_add(std::mem::take(&mut self.given), Relaxed);
            DROPPED.fetch_add(std::mem::take(&mut self.dropped), Relaxed);
        }
    }
}

#[derive(Default)]
pub(crate) struct ConstPool {
    free: Vec<Vec<u32>>,
    local: Local,
}

impl ConstPool {
    /// Un vector vacío (len 0) para un `Root::Constants` nuevo.
    #[inline]
    pub(crate) fn take(&mut self) -> Vec<u32> {
        match self.free.pop() {
            Some(mut v) => {
                v.clear();
                self.local.hits += 1;
                self.local.flush_if(false);
                v
            }
            None => {
                self.local.misses += 1;
                self.local.flush_if(false);
                Vec::new()
            }
        }
    }

    /// Guarda `v` para reutilizarlo (o lo suelta si no cabe / es grande).
    #[inline]
    pub(crate) fn give(&mut self, v: Vec<u32>) {
        if v.capacity() == 0 {
            return;
        }
        if self.free.len() < POOL_MAX && v.capacity() <= CAP_MAX {
            self.local.given += 1;
            self.free.push(v);
        } else {
            self.local.dropped += 1;
        }
    }

    /// Vuelca los contadores del hilo (al limpiar el `State`).
    pub(crate) fn flush(&mut self) {
        self.local.flush_if(true);
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.free.len()
    }
}

static LAST_MS: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// Una línea `TV_OLEADA4:` cada 10 s (desde `host` cada segundo).
pub(crate) fn second(frames: f64, now_ms: u64) {
    if !on() {
        return;
    }
    FRAMES.fetch_add(frames.max(0.0) as u64, Relaxed);
    let last = LAST_MS.load(Relaxed);
    if last == 0 {
        LAST_MS.store(now_ms, Relaxed);
        return;
    }
    if now_ms.saturating_sub(last) < 10_000 || LAST_MS.compare_exchange(last, now_ms, Relaxed, Relaxed).is_err() {
        return;
    }
    let f = FRAMES.swap(0, Relaxed).max(1) as f64;
    let hits = HITS.swap(0, Relaxed);
    let misses = MISSES.swap(0, Relaxed);
    let given = GIVEN.swap(0, Relaxed);
    let dropped = DROPPED.swap(0, Relaxed);
    let us_frame = (hits * NS_PER_HIT) as f64 / 1000.0 / f;
    tracing::info!(
        "TV_OLEADA4: {f:.0} fot | const_vec aciertos={:.0}/fot fallos={:.0}/fot devueltos={:.0}/fot soltados(invalidaciones)={:.0}/fot | ahorro estimado ~{us_frame:.1} us/fot de CPU (repartido en hilos larp-list)",
        hits as f64 / f,
        misses as f64 / f,
        given as f64 / f,
        dropped as f64 / f,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Modelo mínimo de `Root` y de `State::{set, set_constants, clear}`
    /// tal como están en `draw.rs`, con y sin almacén.
    #[derive(Clone, Debug, PartialEq)]
    enum R {
        None,
        T(u64),
        C(Vec<u32>),
    }

    fn set(roots: &mut Vec<R>, slot: usize, r: R, pool: Option<&mut ConstPool>) {
        if roots.len() <= slot {
            roots.resize(slot + 1, R::None);
        }
        let old = std::mem::replace(&mut roots[slot], r);
        if let (Some(p), R::C(v)) = (pool, old) {
            p.give(v);
        }
    }

    fn set_constants(roots: &mut Vec<R>, slot: usize, values: &[u32], offset: usize, mut pool: Option<&mut ConstPool>, stale_bug: bool) {
        if !matches!(roots.get(slot), Some(R::C(_))) {
            let v = match pool.as_deref_mut() {
                Some(p) if stale_bug => p.free.pop().unwrap_or_default(), // bug inyectado: sin clear()
                Some(p) => p.take(),
                None => Vec::new(),
            };
            set(roots, slot, R::C(v), pool);
        }
        if let R::C(c) = &mut roots[slot] {
            let end = offset + values.len();
            if c.len() < end {
                c.resize(end, 0);
            }
            c[offset..end].copy_from_slice(values);
        }
    }

    fn clear(roots: &mut Vec<R>, pool: Option<&mut ConstPool>) {
        if let Some(p) = pool {
            for r in roots.drain(..) {
                if let R::C(v) = r {
                    p.give(v);
                }
            }
        }
        roots.clear();
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    /// Devuelve el primer paso en que difieren (None: idénticos).
    fn run(seed: u64, steps: usize, stale_bug: bool) -> Option<usize> {
        let mut rng = Rng(seed | 1);
        let (mut a, mut b) = (Vec::<R>::new(), Vec::<R>::new());
        let mut pool = ConstPool::default();
        for step in 0..steps {
            let slot = rng.below(12) as usize;
            match rng.below(10) {
                0..=4 => {
                    let n = 1 + rng.below(40) as usize;
                    let off = rng.below(24) as usize;
                    let vals: Vec<u32> = (0..n).map(|_| rng.next() as u32).collect();
                    set_constants(&mut a, slot, &vals, off, None, false);
                    set_constants(&mut b, slot, &vals, off, Some(&mut pool), stale_bug);
                }
                5..=7 => {
                    let h = rng.next();
                    set(&mut a, slot, R::T(h), None);
                    set(&mut b, slot, R::T(h), Some(&mut pool));
                }
                8 => {
                    set(&mut a, slot, R::None, None);
                    set(&mut b, slot, R::None, Some(&mut pool));
                }
                _ => {
                    clear(&mut a, None);
                    clear(&mut b, Some(&mut pool));
                }
            }
            if a != b {
                return Some(step);
            }
            assert!(pool.len() <= POOL_MAX);
        }
        None
    }

    #[test]
    fn pooled_equals_unpooled_randomized() {
        for seed in 0..5_000u64 {
            assert_eq!(run(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) + 7, 400, false), None, "seed {seed}");
        }
    }

    #[test]
    fn injected_stale_bug_is_caught() {
        let caught = (0..200u64).filter(|&s| run(s * 31 + 3, 400, true).is_some()).count();
        assert!(caught > 150, "el test no caza el bug inyectado ({caught}/200)");
    }

    #[test]
    fn big_vectors_are_not_kept() {
        let mut p = ConstPool::default();
        p.give(Vec::with_capacity(CAP_MAX + 1));
        assert_eq!(p.len(), 0);
        for _ in 0..POOL_MAX + 5 {
            p.give(Vec::with_capacity(4));
        }
        assert_eq!(p.len(), POOL_MAX);
        let v = p.take();
        assert!(v.is_empty() && v.capacity() >= 4);
    }
}
