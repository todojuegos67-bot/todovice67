//! Lógica pura de TV_WEAVE (sin Windows), para poder probarla en Linux con
//! `rustc --test`.

/// Espera dirigida por un fence (`LARP_TV_WEAVE=1`): basta con que el fence
/// haya llegado al valor pedido, o con que no quede nada en el aire (lo
/// mismo que la espera completa de siempre: sale como fallback).
///
/// Es seguro porque el hilo que aterriza los vuelos (`relay_land`) devuelve
/// a la memoria del título lo de todos los vuelos de una tanda, y lee sus
/// read-backs en orden, ANTES de poner los fences de esa tanda; y la tanda
/// sale de la cola en orden. Así, si el fence ya vale `wanted`, todo lo que
/// iba delante de esa señal ya está en la memoria del título.
#[inline]
pub fn targeted_done(drained: bool, value: u64, wanted: u64) -> bool {
    drained || value >= wanted
}

#[cfg(test)]
mod tests {
    use super::targeted_done;

    /// Generador simple (xorshift) para no depender de crates.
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

    #[derive(Clone, Copy)]
    enum Item {
        /// Vuelo: cola, número (por cola, creciente), id de sus datos.
        Run(usize, u64, usize),
        /// Señal de fence f al valor v.
        Signal(usize, u64),
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Bug {
        None,
        /// El relay pone los fences antes de devolver los datos.
        SignalBeforeData,
        /// Predicado que se conforma con un valor menos del pedido.
        OffByOne,
        /// El relay aterriza fuera de orden (salta un vuelo).
        Reorder,
    }

    struct Waiter {
        fence: usize,
        wanted: u64,
        /// Datos que la señal pedida lleva delante (deben estar escritos).
        needs: Vec<usize>,
        done: bool,
    }

    /// Devuelve (violaciones de datos, violaciones de orden por cola).
    fn simulate(seed: u64, bug: Bug) -> (u64, u64) {
        const FENCES: usize = 4;
        const QUEUES: usize = 2;
        let mut r = Rng(seed | 1);
        let mut line: Vec<Item> = Vec::new();
        let mut fence = [0u64; FENCES];
        let mut next_val = [0u64; FENCES];
        let mut next_num = [0u64; QUEUES];
        let mut last_landed = [0u64; QUEUES];
        let mut written = vec![false; 0];
        let mut _pending: Vec<usize> = Vec::new();
        let mut waiters: Vec<Waiter> = Vec::new();
        let (mut bad_data, mut bad_order) = (0, 0);

        let check = |fence: &[u64; FENCES], written: &Vec<bool>, waiters: &mut Vec<Waiter>, drained: bool, bad: &mut u64| {
            for w in waiters.iter_mut().filter(|w| !w.done) {
                let v = if bug == Bug::OffByOne { fence[w.fence] + 1 } else { fence[w.fence] };
                if targeted_done(drained, v, w.wanted) {
                    w.done = true;
                    // Si salió por valor, todo lo que iba delante debe estar.
                    if !drained && w.needs.iter().any(|&d| !written[d]) {
                        *bad += 1;
                    }
                }
            }
        };

        for _ in 0..2000 {
            match r.below(10) {
                0..=3 => {
                    let q = r.below(QUEUES as u64) as usize;
                    next_num[q] += 1;
                    let id = written.len();
                    written.push(false);
                    _pending.push(id);
                    line.push(Item::Run(q, next_num[q], id));
                }
                4..=5 => {
                    let f = r.below(FENCES as u64) as usize;
                    next_val[f] += 1;
                    line.push(Item::Signal(f, next_val[f]));
                    // Un consumidor que pide este valor: necesita todo lo
                    // enviado hasta ahora (orden de la línea).
                    let needs = written.iter().enumerate().filter(|(_, w)| !**w).map(|(i, _)| i).collect();
                    if r.below(2) == 0 {
                        waiters.push(Waiter { fence: f, wanted: next_val[f], needs, done: false });
                    }
                }
                _ => {
                    if line.is_empty() {
                        continue;
                    }
                    // Tanda: un prefijo de la línea (lo que la tarjeta ya hizo).
                    let n = 1 + r.below(line.len() as u64) as usize;
                    let mut batch: Vec<Item> = line.drain(..n).collect();
                    if bug == Bug::Reorder && batch.len() > 1 {
                        batch.swap(0, 1);
                    }
                    // Fase 1: datos (hand-back) de todos los vuelos.
                    // Fase 2: en orden, señales.
                    let runs = batch.iter().copied().filter(|i| matches!(i, Item::Run(..)));
                    let sigs = batch.iter().copied().filter(|i| matches!(i, Item::Signal(..)));
                    let phases: Vec<Item> = if bug == Bug::SignalBeforeData {
                        sigs.chain(runs).collect()
                    } else {
                        runs.chain(sigs).collect()
                    };
                    for it in phases {
                        {
                            match it {
                                Item::Run(q, num, id) => {
                                    if num <= last_landed[q] {
                                        bad_order += 1;
                                    }
                                    last_landed[q] = last_landed[q].max(num);
                                    written[id] = true;
                                    _pending.retain(|&p| p != id);
                                }
                                Item::Signal(f, v) => fence[f] = fence[f].max(v),
                            }
                            // Mirar a cada paso: más estricto que el real
                            // (que solo mira al final de la tanda).
                            check(&fence, &written, &mut waiters, false, &mut bad_data);
                        }
                    }
                    let drained = line.is_empty();
                    check(&fence, &written, &mut waiters, drained, &mut bad_data);
                }
            }
        }
        (bad_data, bad_order)
    }

    #[test]
    fn sin_fallos_en_miles_de_secuencias() {
        for seed in 1..=3000u64 {
            let (d, o) = simulate(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15), Bug::None);
            assert_eq!((d, o), (0, 0), "seed {seed}");
        }
    }

    #[test]
    fn la_prueba_caza_los_fallos_metidos() {
        for bug in [Bug::SignalBeforeData, Bug::OffByOne, Bug::Reorder] {
            let total: u64 = (1..=300u64)
                .map(|s| {
                    let (d, o) = simulate(s.wrapping_mul(0x9E37_79B9_7F4A_7C15), bug);
                    d + o
                })
                .sum();
            assert!(total > 0, "no se cazó el fallo metido");
        }
    }

    #[test]
    fn apagado_vacio_igual_que_antes() {
        // Con todo aterrizado siempre termina (la espera de siempre).
        assert!(targeted_done(true, 0, 5));
        assert!(!targeted_done(false, 4, 5));
        assert!(targeted_done(false, 5, 5));
    }
}
