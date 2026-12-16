//! TodoVice 67, "FPS objetivo": the card's busy time of each of the title's
//! frames, for the governor of `larp_hle::fpsobjetivo`.
//!
//! The source is the card's clock of `host` (`CARD_CLOCK_US`, the frame-rate
//! line's "nothing of ours queued"): a fence signalled after every send, a
//! thread per queue noting when the card reached the newest one with nothing
//! newer sent. [`card_idle`] adds each stretch in which both host queues stood
//! idle as it ends; at each presented title frame ([`frame`]) the card's busy
//! time of that frame is the frame's interval less the idle time added since
//! the frame before. No timestamp queries and no work on the card: what the
//! frame-rate line already measures, taken per frame instead of per second.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// Microseconds both host queues stood idle, since the start.
static IDLE_US: AtomicU64 = AtomicU64::new(0);

/// A stretch of `us` microseconds in which both host queues stood idle
/// ended (`host`'s card clock).
pub(crate) fn card_idle(us: u64) {
    IDLE_US.fetch_add(us, Relaxed);
}

/// One title frame: when it was presented, its interval and the card's
/// busy time in it, in milliseconds.
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub at: Instant,
    pub interval_ms: f32,
    pub gpu_ms: f32,
}

struct Ring {
    idle_then: u64,
    samples: VecDeque<Sample>,
}

static RING: Mutex<Ring> = Mutex::new(Ring { idle_then: 0, samples: VecDeque::new() });
/// Frames kept: some seconds at any frame rate the governor aims at.
const KEEP: usize = 1024;

/// Whether anyone reads the samples (the governor is on): else [`frame`]
/// only keeps the idle mark.
static WANTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The governor wants the samples (or no longer does: they are dropped).
pub fn want(on: bool) {
    WANTED.store(on, Relaxed);
    if !on {
        RING.lock().unwrap_or_else(|e| e.into_inner()).samples.clear();
    }
}

/// A title frame was presented, `interval_us` after the one before (`host`).
pub(crate) fn frame(interval_us: u32) {
    let idle = IDLE_US.load(Relaxed);
    let mut ring = RING.lock().unwrap_or_else(|e| e.into_inner());
    let idle_us = idle.saturating_sub(ring.idle_then);
    ring.idle_then = idle;
    // Loading screens and hitches (over a quarter second) say nothing of the
    // settings' cost.
    if !WANTED.load(Relaxed) || interval_us == 0 || interval_us > 250_000 {
        return;
    }
    let busy_us = u64::from(interval_us).saturating_sub(idle_us);
    if ring.samples.len() >= KEEP {
        ring.samples.pop_front();
    }
    ring.samples.push_back(Sample {
        at: Instant::now(),
        interval_ms: interval_us as f32 / 1000.0,
        gpu_ms: busy_us as f32 / 1000.0,
    });
}

/// The frames presented within the last `window` (oldest first).
pub fn samples(window: std::time::Duration) -> Vec<Sample> {
    let ring = RING.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    ring.samples.iter().filter(|s| now.duration_since(s.at) <= window).copied().collect()
}

/// For the F8 panel: the governor's target (0 off) and its step.
static STATUS: AtomicU32 = AtomicU32::new(0);

/// The governor's target frame rate (0: off) and the step it stands at.
pub fn set_status(target_fps: u32, step: u32) {
    STATUS.store((target_fps.min(0xffff) << 16) | step.min(0xffff), Relaxed);
}

/// The F8 panel's row, while the governor is on.
pub(crate) fn status_row() -> Option<String> {
    let v = STATUS.load(Relaxed);
    let target = v >> 16;
    (target != 0).then(|| format!("FPS objetivo {target}: paso {}", v & 0xffff))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_is_the_interval_less_the_idle_since_the_frame_before() {
        want(true);
        frame(16_000);
        card_idle(4_000);
        frame(16_000);
        frame(300_000);
        let s = samples(std::time::Duration::from_secs(5));
        assert_eq!(s.len(), 2);
        assert!((s[1].gpu_ms - 12.0).abs() < 1e-3);
        set_status(60, 3);
        assert_eq!(status_row().as_deref(), Some("FPS objetivo 60: paso 3"));
        set_status(0, 0);
        assert_eq!(status_row(), None);
        want(false);
    }
}
