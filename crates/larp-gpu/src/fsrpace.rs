//! TodoVice 67: when FSR frame generation shows its pictures (pure
//! arithmetic on microseconds, tested with the title's real timing).
//!
//! Before: the first generated picture went out the moment the title's
//! frame arrived and the title's own half an interval later, and a gate
//! (`Cadence::permit`) refused the generated pictures of any frame whose
//! step was off the average by more than a quarter, while a frame that came
//! before the last one's pictures were all out dropped them. At ~40 fps with
//! uneven steps about half of the generated pictures were never presented.
//!
//! Now the title's own picture of each frame is shown a fixed lead after the
//! frame was ready, and its `each` generated pictures before it share evenly
//! the time since the last frame's own: every step of the title's, short or
//! long, becomes `each + 1` even slots. Nothing is ever dropped: the
//! pictures of two frames may wait at once (two sets of textures).

/// The title's frame time: a moving average of its steps, 1/8 each.
const SHIFT: u32 = 3;
/// Steps taken only between these (µs); a longer one is a discontinuity.
const SHORTEST_US: u64 = 4_000;
const LONGEST_US: u64 = 100_000;
/// Recording a generation, at most (µs).
const READY_US: u64 = 2_000;

#[derive(Clone, Debug, Default)]
pub(crate) struct Pace {
    /// The title's frame time (µs).
    interval_us: Option<u64>,
    /// When the last picture planned is (or was) shown.
    last_us: Option<u64>,
}

impl Pace {
    /// The title's frame time now (µs), if known.
    #[cfg(test)]
    pub(crate) fn interval_us(&self) -> Option<u64> {
        self.interval_us
    }

    /// A step of the title's frames (arrival to arrival).
    pub(crate) fn step(&mut self, step_us: u64) {
        let step = step_us.clamp(SHORTEST_US, LONGEST_US);
        self.interval_us = Some(match self.interval_us {
            Some(i) => i - (i >> SHIFT) + (step >> SHIFT),
            None => step,
        });
    }

    /// Something was shown at `at_us` outside the plan (a title's frame as it is).
    pub(crate) fn shown(&mut self, at_us: u64) {
        self.last_us = Some(self.last_us.map_or(at_us, |l| l.max(at_us)));
    }

    /// Forget the frame time and the last picture (a cut).
    pub(crate) fn reset(&mut self) {
        *self = Pace::default();
    }

    /// When the `each` generated pictures (then the title's own, last) of a
    /// frame that arrived at `arrived_us` and whose pictures are ready at
    /// `ready_us` are shown; `None` until the frame time is known.
    pub(crate) fn plan(&mut self, arrived_us: u64, ready_us: u64, each: u32) -> Option<Vec<u64>> {
        let interval = self.interval_us?;
        let n = u64::from(each.max(1));
        // The title's own picture is shown a fixed lead after its frame is
        // ready, and the pictures of a frame share evenly the time from the
        // last frame's own to this one's: a step of the title's 30% long
        // spreads as slots 30% long, never as one gap. The lead is the part
        // of a 1.45-interval step (1.3 and the average 10% off) before the first generated picture, plus
        // the 2 ms a frame can take to be ready, so that picture is never
        // due before it exists. Counted from the arrival, which the time
        // taken to record the generation does not move.
        let lead = interval * n * 29 / (20 * (n + 1)) + READY_US;
        let end = arrived_us.max(ready_us.saturating_sub(READY_US)) + lead;
        let first = match self.last_us {
            Some(last) if last < end => ready_us.max(last + (end - last) / (n + 1)),
            // Only after a cut or a stall.
            _ => ready_us,
        };
        let spacing = end.saturating_sub(first) / n;
        let times: Vec<u64> = (0..=n).map(|k| first + k * spacing).collect();
        self.last_us = times.last().copied();
        Some(times)
    }
}

#[cfg(test)]
mod tests {
    use super::Pace;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        /// Uniform in [lo, hi] (µs).
        fn range(&mut self, lo: u64, hi: u64) -> u64 {
            lo + self.next() % (hi - lo + 1)
        }
    }

    #[derive(Debug)]
    struct Outcome {
        generated: u64,
        presented: u64,
        gaps_over: u64,
        worst_gap_slots: f64,
        title_waits: u64,
        disorder: u64,
    }

    /// The pacing the user's log showed (build dad5eae): the first generated
    /// picture at once, the rest over the averaged interval, the gate
    /// refusing a frame off the average by a quarter, an early frame
    /// dropping what waits. The broken variant the test must catch.
    fn old(frames: usize, each: u32, seed: u64) -> Outcome {
        let mut rng = Rng(seed);
        let n = u64::from(each);
        let mean = 25_000u64;
        let true_slot = mean / (n + 1);
        let (mut now, mut interval, mut kept, mut paired) = (0u64, None::<u64>, None::<u64>, false);
        let mut queue: Vec<u64> = Vec::new();
        let mut shown: Vec<u64> = Vec::new();
        let mut o = Outcome { generated: 0, presented: 0, gaps_over: 0, worst_gap_slots: 0.0, title_waits: 0, disorder: 0 };
        for _ in 0..frames {
            let step = rng.range(mean * 7 / 10, mean * 13 / 10);
            now += step;
            // What waits of the last frame: generated before `now` shown, the rest dropped, the title's at once.
            let mut caught = false;
            if !queue.is_empty() {
                let k = queue.pop().unwrap();
                for &g in &queue {
                    if g < now { shown.push(g); o.presented += 1; }
                }
                if k < now { shown.push(k); kept = Some(k); } else { caught = true; shown.push(now); kept = Some(now); }
                queue.clear();
            }
            interval = Some(interval.map_or(step, |i| (i + step.max(4_000)) / 2));
            let i = interval.unwrap();
            o.generated += n;
            let tol = i / (2 * (n + 1));
            let permit = !caught && kept.is_none_or(|k| {
                let e = now.saturating_sub(k);
                e >= tol && (!paired || e <= i - tol)
            });
            if !permit {
                let at = kept.map_or(now, |k| now.max(k + tol));
                shown.push(at);
                kept = Some(at);
                paired = false;
                continue;
            }
            shown.push(now);
            o.presented += 1;
            for k in 1..=n {
                queue.push(now + i * k / (n + 1));
            }
            paired = true;
        }
        for w in shown.windows(2) {
            let gap = w[1].saturating_sub(w[0]);
            o.worst_gap_slots = o.worst_gap_slots.max(gap as f64 / true_slot as f64);
            if gap * 2 > true_slot * 3 { o.gaps_over += 1; }
        }
        o
    }

    /// The new pacing against the user's timing: ~40 fps, each step ±30%,
    /// 0.5 to 2 ms to record the generation, the pacer showing up to 0.3 ms
    /// late (it spins the last stretch), two sets of pictures (the title waits for the older to be out).
    /// `lead_cut` breaks the plan (no lead) for the variant the test must catch.
    fn new(frames: usize, each: u32, seed: u64, lead_cut: bool) -> Outcome {
        let mut rng = Rng(seed);
        let n = each as usize;
        let mean = 25_000u64;
        let true_slot = mean / (n as u64 + 1);
        let mut pace = Pace::default();
        let mut arrival = 0u64;
        // Per frame: when each picture is due, kind (true: the title's).
        let mut planned: std::collections::VecDeque<(usize, u64, bool)> = Default::default();
        let mut shown: Vec<(u64, bool)> = Vec::new();
        let mut last_shown = 0u64;
        let mut o = Outcome { generated: 0, presented: 0, gaps_over: 0, worst_gap_slots: 0.0, title_waits: 0, disorder: 0 };
        let pacer = |planned: &mut std::collections::VecDeque<(usize, u64, bool)>, until: Option<u64>, rng: &mut Rng, shown: &mut Vec<(u64, bool)>, last_shown: &mut u64, o: &mut Outcome| {
            // The pacer shows every picture whose time came before `until`
            // (or, with a frame index, all of that frame's).
            while let Some(&(_, at, kept)) = planned.front() {
                if until.is_some_and(|u| at > u) { break; }
                let when = at.max(*last_shown) + rng.range(0, 300);
                planned.pop_front();
                if when < *last_shown { o.disorder += 1; }
                *last_shown = when;
                shown.push((when, kept));
                if !kept { o.presented += 1; }
            }
        };
        for frame in 0..frames {
            let step = rng.range(mean * 7 / 10, mean * 13 / 10);
            arrival += step;
            pacer(&mut planned, Some(arrival), &mut rng, &mut shown, &mut last_shown, &mut o);
            if frame > 0 { pace.step(step); }
            // Two sets: frame - 2's pictures must be out before this one's are written.
            let mut ready = arrival + rng.range(500, 2_000);
            if planned.front().is_some_and(|&(f, _, _)| f + 2 <= frame) {
                o.title_waits += 1;
                while planned.front().is_some_and(|&(f, _, _)| f + 2 <= frame) {
                    let (_, at, kept) = planned.pop_front().unwrap();
                    let when = at.max(last_shown).max(ready) + rng.range(0, 300);
                    last_shown = when;
                    shown.push((when, kept));
                    if !kept { o.presented += 1; }
                }
                ready = ready.max(last_shown);
            }
            let Some(times) = pace.plan(arrival, ready, each) else {
                shown.push((ready.max(last_shown), true));
                last_shown = ready.max(last_shown);
                pace.shown(last_shown);
                continue;
            };
            let times = if lead_cut {
                let i = pace.interval_us().unwrap();
                (0..=n as u64).map(|k| ready + i * k / (n as u64 + 1)).collect()
            } else { times };
            assert_eq!(times.len(), n + 1);
            o.generated += each as u64;
            for (k, &at) in times.iter().enumerate() {
                planned.push_back((frame, at, k == n));
            }
        }
        pacer(&mut planned, None, &mut rng, &mut shown, &mut last_shown, &mut o);
        // Skip the warm-up (first frames before the frame time is known).
        let start = n + 4;
        for w in shown[start..].windows(2) {
            let gap = w[1].0.saturating_sub(w[0].0);
            if w[1].0 < w[0].0 { o.disorder += 1; }
            o.worst_gap_slots = o.worst_gap_slots.max(gap as f64 / true_slot as f64);
            if gap * 2 > true_slot * 3 { o.gaps_over += 1; }
        }
        // Each frame: `each` generated then the title's.
        let kinds: Vec<bool> = shown.iter().map(|s| s.1).collect();
        let mut run = 0;
        for &kept in &kinds[1..] {
            if kept { if run != 0 && run != n { o.disorder += 1; } run = 0; } else { run += 1; }
        }
        o
    }

    #[test]
    fn every_generated_picture_presented_evenly_at_the_users_timing() {
        for each in 1..=3u32 {
            let o = new(100_000, each, 0x9e37_79b9_7f4a_7c15 ^ u64::from(each), false);
            println!("new {}x: {o:?}", each + 1);
            assert_eq!(o.disorder, 0, "{}x", each + 1);
            assert!(o.presented * 100 >= o.generated * 99, "{}x: {o:?}", each + 1);
            assert_eq!(o.gaps_over, 0, "{}x: {o:?}", each + 1);
            assert!(o.title_waits * 100 <= 100_000, "{}x: the title waited too often: {o:?}", each + 1);
        }
    }

    #[test]
    fn the_broken_variants_are_caught() {
        for each in 1..=3u32 {
            let o = old(100_000, each, 0x2545_f491_4f6c_dd1d ^ u64::from(each));
            println!("old {}x: {o:?}", each + 1);
            assert!(o.presented * 100 < o.generated * 99 || o.gaps_over > 0, "{}x old not caught", each + 1);
            let b = new(100_000, each, 0x2545_f491_4f6c_dd1d ^ u64::from(each), true);
            println!("no lead {}x: {b:?}", each + 1);
            assert!(b.gaps_over > 0, "{}x no-lead not caught: {b:?}", each + 1);
        }
    }

    #[test]
    fn plan_spaces_n_then_the_title_s_last() {
        let mut p = Pace::default();
        assert!(p.plan(0, 0, 1).is_none());
        p.step(25_000);
        for each in 1..=3u32 {
            let t = p.plan(1_000_000, 1_001_000, each).unwrap();
            assert_eq!(t.len(), each as usize + 1);
            assert!(t.windows(2).all(|w| w[1] > w[0]));
        }
    }
}
