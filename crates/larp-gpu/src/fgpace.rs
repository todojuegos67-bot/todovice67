//! TodoVice 67: when the pictures of frame generation are shown (our own
//! pacing, used for FSR frame generation; DLSS paces through Streamline).
//!
//! The title's frame time is the median of its last 16 steps (one long frame
//! does not stretch the next frame's steps, as the old two-step average did),
//! and the first generated picture of a frame follows on from the last one
//! shown, one step after it, instead of at once: frames that come in a little
//! early no longer show two pictures back to back. It is held back by half a
//! step at most, so the latency added stays under half a step.
//!
//! Pure arithmetic on microseconds, tested here with thousands of frame-time
//! traces (steady, jittery, with spikes) against the old pacing.

/// The title's steps kept for the median.
const HISTORY: usize = 16;
/// Steps taken as they are only between these (µs).
const SHORTEST_US: u64 = 4_000;
const LONGEST_US: u64 = 100_000;

#[derive(Clone, Debug)]
pub(crate) struct Pace {
    steps: [u64; HISTORY],
    count: usize,
    next: usize,
    last_title_us: Option<u64>,
    /// When the title's own picture of the last frame is (or was) due.
    last_kept_us: Option<u64>,
}

impl Default for Pace {
    fn default() -> Self {
        Pace { steps: [0; HISTORY], count: 0, next: 0, last_title_us: None, last_kept_us: None }
    }
}

/// The plan for one title frame: when its first generated picture is shown
/// and the step between that and each following picture (the other generated
/// ones, then the title's own after `each` steps).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Plan {
    pub first_us: u64,
    pub step_us: u64,
}

impl Pace {
    /// The title's frame time now (µs): the median of its recent steps.
    pub(crate) fn interval_us(&self) -> u64 {
        if self.count == 0 {
            return 33_333;
        }
        let mut s = self.steps[..self.count].to_vec();
        s.sort_unstable();
        let n = s.len();
        if n % 2 == 1 { s[n / 2] } else { (s[n / 2 - 1] + s[n / 2]) / 2 }
    }

    /// A title frame presented at `now_us` (a clock in µs), with `each`
    /// pictures generated to it (1..=3).
    pub(crate) fn title_frame(&mut self, now_us: u64, each: u32) -> Plan {
        if let Some(last) = self.last_title_us {
            let step = now_us.saturating_sub(last).clamp(SHORTEST_US, LONGEST_US);
            self.steps[self.next] = step;
            self.next = (self.next + 1) % HISTORY;
            self.count = (self.count + 1).min(HISTORY);
        }
        self.last_title_us = Some(now_us);
        let each = u64::from(each.max(1));
        let step_us = self.interval_us() / (each + 1);
        let first_us = match self.last_kept_us {
            Some(kept) => now_us.max((kept + step_us).min(now_us + step_us / 2)),
            None => now_us,
        };
        self.last_kept_us = Some(first_us + step_us * each);
        Plan { first_us, step_us }
    }

    /// Generation stopped or reset: the next frame starts a new rhythm.
    pub(crate) fn reset(&mut self) {
        self.last_kept_us = None;
    }
}


/// TodoVice 67 (`LARP_TV_RITMO`, on by default for FSR on our path): AMD's
/// presentation pacing, ported from FidelityFX-SDK
/// `framegeneration/fsr3/dx12/FrameInterpolationSwapchainDX12.cpp`
/// (`interpolationThread` and `presenterThread`, helper `SimpleMovingAverage`
/// in `FrameInterpolationSwapchainDX12_Helpers.h`): the title's frame time is
/// the plain average of its last 10 steps (none until 10: pictures at once, a
/// step over 100 ms or a reset starts over); every picture, generated or the
/// title's own, is shown `delta` after the one before it actually went out,
/// with `delta = average / (n + 1) - stddev * 0.1 - 0.1 ms` (AMD: `average *
/// 0.5 - variance * varianceFactor - safetyMargin` for one generated, defaults
/// 0.1 and 0.1 ms), here never under one refresh period.
pub(crate) const RITMO_SIZE: usize = 10;
pub(crate) const RITMO_VARIANCE_FACTOR: f64 = 0.1;
pub(crate) const RITMO_SAFETY_MARGIN_US: f64 = 100.0;
const RITMO_RESET_US: u64 = 100_000;

#[derive(Clone, Debug, Default)]
pub(crate) struct Ritmo {
    history: [f64; RITMO_SIZE],
    idx: usize,
    count: usize,
    last_us: Option<u64>,
}

pub(crate) fn ritmo_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_TV_RITMO").map_or(true, |v| v.trim() != "0"))
}

impl Ritmo {
    fn average(&self) -> f64 {
        if self.count < RITMO_SIZE {
            return 0.0;
        }
        self.history.iter().sum::<f64>() / RITMO_SIZE as f64
    }

    fn stddev(&self) -> f64 {
        if self.count < RITMO_SIZE {
            return 0.0;
        }
        let a = self.average();
        (self.history.iter().map(|h| (h - a) * (h - a)).sum::<f64>() / RITMO_SIZE as f64).sqrt()
    }

    /// A title frame at `now_us` with `each` generated pictures (1..=3):
    /// the time (µs) between one shown picture and the next. `floor_us`: one
    /// refresh period (0: none).
    pub(crate) fn title_frame(&mut self, now_us: u64, each: u32, reset: bool, floor_us: u64) -> u64 {
        let step = self.last_us.replace(now_us).map(|l| now_us.saturating_sub(l));
        match step {
            Some(s) if !reset && s <= RITMO_RESET_US => {
                self.history[self.idx] = s as f64;
                self.idx = (self.idx + 1) % RITMO_SIZE;
                self.count += 1;
            }
            _ => {
                self.idx = 0;
                self.count = 0;
            }
        }
        let n = f64::from(each.max(1) + 1);
        let conservative = self.average() / n - self.stddev() * RITMO_VARIANCE_FACTOR;
        let delta = if conservative > RITMO_SAFETY_MARGIN_US { (conservative - RITMO_SAFETY_MARGIN_US) as u64 } else { 0 };
        delta.max(floor_us)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small deterministic generator (no crates).
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> f64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 11) as f64) / ((1u64 << 53) as f64)
        }
        fn range(&mut self, a: f64, b: f64) -> f64 {
            a + (b - a) * self.next()
        }
    }

    fn trace(rng: &mut Lcg, n: usize, base_ms: f64, jitter: f64, spikes: f64) -> Vec<u64> {
        let mut t = 0.0;
        (0..n)
            .map(|_| {
                let mut f = base_ms * rng.range(1.0 - jitter, 1.0 + jitter);
                if rng.next() < spikes {
                    f *= rng.range(1.5, 3.0);
                }
                t += f;
                (t * 1000.0) as u64
            })
            .collect()
    }

    /// The shows of a run: what still waits is shown when the next title
    /// frame comes (as `Presenting::catch_up` does).
    fn shows(trace: &[u64], each: u32, new: bool) -> Vec<u64> {
        let mut pace = Pace::default();
        let (mut interval, mut last) = (33_333f64, None::<u64>);
        let mut waiting: Vec<u64> = Vec::new();
        let mut shown = Vec::new();
        for &now in trace {
            // As `catch_up`: what is due by now was shown by the pacer; of what is
            // not, the generated pictures are let go and the title's own is shown now.
            let pending = std::mem::take(&mut waiting);
            let final_one = pending.len().saturating_sub(1);
            for (i, at) in pending.into_iter().enumerate() {
                if at <= now {
                    shown.push(at);
                } else if i == final_one {
                    shown.push(now);
                }
            }
            let (first, step) = if new {
                let p = pace.title_frame(now, each);
                (p.first_us, p.step_us)
            } else {
                if let Some(l) = last {
                    let s = ((now - l) as f64).clamp(4000.0, 100_000.0);
                    interval = (interval + s) / 2.0;
                }
                last = Some(now);
                (now, (interval / f64::from(each + 1)) as u64)
            };
            shown.push(first);
            for k in 1..=u64::from(each) {
                waiting.push(first + step * k);
            }
        }
        shown.sort_unstable();
        shown
    }

    fn score(shown: &[u64]) -> (f64, f64) {
        let d: Vec<f64> = shown.windows(2).map(|w| (w[1] - w[0]) as f64).collect();
        let mut s = d.clone();
        s.sort_by(f64::total_cmp);
        let ideal = s[s.len() / 2].max(1.0);
        let mean = d.iter().sum::<f64>() / d.len() as f64;
        let sd = (d.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / d.len() as f64).sqrt();
        let bursts = d.iter().filter(|&&x| x < ideal * 0.35).count() as f64 / d.len() as f64;
        (sd / ideal, bursts)
    }

    #[test]
    fn a_steady_title_is_shown_at_even_steps() {
        for each in 1..=3 {
            let trace: Vec<u64> = (1..=300).map(|i| i * 25_000).collect();
            let shown = shows(&trace, each, true);
            let step = 25_000 / u64::from(each + 1);
            for w in shown[32..shown.len() - 8].windows(2) {
                let d = w[1] - w[0];
                assert!(d.abs_diff(step) <= 2, "{each}: {d} against {step}");
            }
        }
    }

    #[test]
    fn the_first_picture_is_never_before_its_frame_nor_more_than_half_a_step_after() {
        let mut rng = Lcg(7);
        for _ in 0..2000 {
            let (b, j, k) = (rng.range(8.0, 40.0), rng.range(0.0, 0.3), rng.range(0.0, 0.08));
            let t = trace(&mut rng, 200, b, j, k);
            for each in 1..=3 {
                let mut pace = Pace::default();
                for &now in &t {
                    let p = pace.title_frame(now, each);
                    assert!(p.first_us >= now);
                    assert!(p.first_us - now <= p.step_us / 2 + 1);
                    assert!(p.step_us >= SHORTEST_US / 4 && p.step_us <= LONGEST_US / 2);
                }
            }
        }
    }

    #[test]
    fn thousands_of_traces_pace_better_than_before() {
        let mut rng = Lcg(1);
        for each in 1..=3 {
            let (mut old, mut new) = ((0.0, 0.0), (0.0, 0.0));
            let runs = 3000;
            for _ in 0..runs {
                let base = [16.7, 20.0, 25.0, 33.3][(rng.next() * 4.0) as usize % 4];
                let jit = [0.02, 0.1, 0.25][(rng.next() * 3.0) as usize % 3];
                let spk = [0.0, 0.01, 0.05][(rng.next() * 3.0) as usize % 3];
                let t = trace(&mut rng, 300, base, jit, spk);
                let a = score(&shows(&t, each, false));
                let b = score(&shows(&t, each, true));
                old = (old.0 + a.0, old.1 + a.1);
                new = (new.0 + b.0, new.1 + b.1);
            }
            let (old, new) = ((old.0 / runs as f64, old.1 / runs as f64), (new.0 / runs as f64, new.1 / runs as f64));
            println!("{}x: jitter {:.3} -> {:.3}, back-to-back {:.4} -> {:.4}", each + 1, old.0, new.0, old.1, new.1);
            assert!(new.0 < old.0 * 0.9, "{}x jitter {old:?} {new:?}", each + 1);
            assert!(new.1 <= old.1 * 0.2, "{}x bursts {old:?} {new:?}", each + 1);
        }
    }

    #[test]
    fn a_reset_starts_a_new_rhythm_at_once() {
        let mut pace = Pace::default();
        pace.title_frame(0, 1);
        pace.title_frame(10_000, 1);
        pace.reset();
        assert_eq!(pace.title_frame(10_500, 1).first_us, 10_500);
    }

    #[test]
    fn ritmo_matches_amds_formula_and_floor() {
        let mut r = Ritmo::default();
        let mut d = 0;
        for i in 0..=10u64 {
            d = r.title_frame(i * 25_000, 1, false, 0);
            if i < 10 { assert_eq!(d, 0); }
        }
        assert_eq!(d, 12_400); // 25 ms / 2 - 0 - 0.1 ms
        assert_eq!(r.title_frame(11 * 25_000, 3, false, 0), 6_150);
        assert_eq!(r.title_frame(12 * 25_000, 3, false, 7_000), 7_000);
        // A long gap starts over: pictures at once (floor only).
        assert_eq!(r.title_frame(12 * 25_000 + 200_000, 1, false, 4_166), 4_166);
        // Ten jittery steps: below the even split by 0.1 sd.
        let mut r = Ritmo::default();
        let mut t = 0;
        let mut d = 0;
        for i in 0..11u64 {
            t += if i % 2 == 0 { 20_000 } else { 30_000 };
            d = r.title_frame(t, 1, false, 0);
        }
        assert_eq!(d, 12_500 - 500 - 100);
        // Sum of the steps of a frame stays under the frame time: nothing piles up.
        for each in 1..=3u32 {
            let mut r = Ritmo::default();
            let mut rng = Lcg(each as u64);
            let mut t = 0u64;
            for _ in 0..5000 {
                t += (25_000.0 * rng.range(0.9, 1.1)) as u64;
                let d = r.title_frame(t, each, false, 0);
                assert!(d * u64::from(each + 1) <= 27_500);
            }
        }
    }
}
