//! TodoVice 67, "FPS objetivo": a governor that keeps a frame rate (40, 50 or
//! 60) by lowering, one notch at a time and live, what costs the card most,
//! and only while the card is the limit. Off by default (`fps_objetivo` of
//! `settings.ini`, the launcher's option; `LARP_TV_FPS_OBJETIVO` mirrors it).
//!
//! Measure: the card's busy time of each title frame (`larp_gpu::fpsobj`,
//! from the host's card clock). Over the last second: the median and the
//! 90th percentile of it, and the median frame interval. The card limits the
//! frame rate when its median busy time is at least 85 % of the median
//! interval; below that the limit is the processor or a wait, and nothing is
//! lowered.
//!
//! Control, target `T = 1000 / fps` ms: card-bound with p90 over `0.97 T` for
//! a second: one notch down; p90 under `0.80 T` for four seconds: one notch
//! up. At least [`HOLD`] between changes; a notch up undone within ten
//! seconds doubles the hold (at most a minute).
//!
//! Notches, in order: the upscaler's render scale (5 % a notch, down to half
//! the output, only while DLSS, FSR or XeSS answers); ray tracing
//! (`bvh_quality`, `rt_directional_shadows`, `rt_local_shadows` a level
//! down each, to low; then `rt_dynamic_shadows` and `rt_lod_light_shadows`
//! off); `volumetrics_quality` a level a notch; far shadows
//! (`shadow_long_shadows` off, then `world_height_shadow_quality` a level a
//! notch). Never textures, texture streaming, texture limits, detail
//! distance (`lod_scale`, `grass_lod`) or draw distance. Only options that
//! take effect at once (`When::Now`); none of those the title applies at its
//! frame reset (`When::Reset`) but the render scale.
//!
//! The user's own values are the ceiling: every notch is worked out from
//! them, and with the governor off (or at notch 0) they are in force again.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// The target frame rate: 0 off.
static TARGET: AtomicU32 = AtomicU32::new(0);
/// The notch in force and how many the ladder has now, for [`status`].
static STEP: AtomicU32 = AtomicU32::new(0);
static STEPS: AtomicU32 = AtomicU32::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);

const HOLD: Duration = Duration::from_secs(3);
const HOLD_MAX: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_millis(250);
const WINDOW: Duration = Duration::from_secs(1);

/// The governor's target (the option's value; 0 off), from the settings.
pub fn set_target(fps: u32) {
    static FIRST: AtomicBool = AtomicBool::new(true);
    let mut fps = if matches!(fps, 40 | 50 | 60) { fps } else { 0 };
    // At the first value (the settings' load), the launcher's variable stands
    // in for a file without the option.
    if FIRST.swap(false, Relaxed) && fps == 0 {
        fps = std::env::var("LARP_TV_FPS_OBJETIVO")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|v| matches!(v, 40 | 50 | 60))
            .unwrap_or(0);
    }
    let was = TARGET.swap(fps, Relaxed);
    if was != fps {
        println!(
            "FPS objetivo: {}",
            if fps == 0 { "apagado".to_owned() } else { format!("{fps} FPS (activo)") }
        );
    }
    if fps != 0 && !STARTED.swap(true, Relaxed) {
        let _ = std::thread::Builder::new().name("todovice-fps-objetivo".into()).spawn(run);
    }
}

/// The settings menu's line about it.
pub fn status() -> String {
    match TARGET.load(Relaxed) {
        0 => String::new(),
        fps => format!(
            "FPS objetivo {fps}: paso {} de {}",
            STEP.load(Relaxed),
            STEPS.load(Relaxed)
        ),
    }
}

/// One notch: the values it puts in, each the value of its option from
/// this notch on (until a later notch changes it).
type Notch = Vec<(&'static str, f64)>;

/// The options of the ladder, in order.
const SCALE: &str = "upscaler_mode";
const RT_LEVELS: [&str; 3] = ["bvh_quality", "rt_directional_shadows", "rt_local_shadows"];
const RT_SWITCHES: [&str; 2] = ["rt_dynamic_shadows", "rt_lod_light_shadows"];
const VOLUMETRICS: &str = "volumetrics_quality";
const LONG_SHADOWS: &str = "shadow_long_shadows";
const HEIGHT_SHADOWS: &str = "world_height_shadow_quality";
const ALL: [&str; 9] = [
    SCALE,
    RT_LEVELS[0],
    RT_LEVELS[1],
    RT_LEVELS[2],
    RT_SWITCHES[0],
    RT_SWITCHES[1],
    VOLUMETRICS,
    LONG_SHADOWS,
    HEIGHT_SHADOWS,
];

/// The ladder from the user's values (`base(key)`: `None` where the option
/// is unknown, not yet read or cannot change at once; such options are left
/// out). `scale` says whether the render scale is ours to change.
fn ladder(base: &dyn Fn(&str) -> Option<f64>, scale: bool) -> Vec<Notch> {
    let mut out: Vec<Notch> = Vec::new();
    // 1) Render scale: 5 % of the output a notch, to half of it.
    if scale && let Some(b) = base(SCALE) {
        let mut v = b;
        while v - 0.05 >= 0.5 - 1e-6 {
            v -= 0.05;
            out.push(vec![(SCALE, (v * 1000.0).round() / 1000.0)]);
        }
        if v > 0.5 + 1e-6 {
            out.push(vec![(SCALE, 0.5)]);
        }
    }
    // 2) Ray tracing: each level a notch down to low (0), all three at once.
    let rt: Vec<(&str, f64)> = RT_LEVELS.iter().filter_map(|k| base(k).map(|b| (*k, b))).collect();
    let top = rt.iter().map(|(_, b)| *b).fold(0.0_f64, f64::max);
    for k in 1..=(top.max(0.0) as u32) {
        // Those still above low lose a level.
        let notch: Notch = rt
            .iter()
            .filter(|(_, b)| b.round() >= f64::from(k))
            .map(|(key, b)| (*key, b.round() - f64::from(k)))
            .collect();
        if !notch.is_empty() {
            out.push(notch);
        }
    }
    let switches: Notch = RT_SWITCHES
        .iter()
        .filter(|k| base(k).is_some_and(|b| b >= 0.5))
        .map(|k| (*k, 0.0))
        .collect();
    if !switches.is_empty() {
        out.push(switches);
    }
    // 3) Volumetrics, a level a notch.
    if let Some(b) = base(VOLUMETRICS) {
        let mut v = b.round();
        while v >= 1.0 {
            v -= 1.0;
            out.push(vec![(VOLUMETRICS, v)]);
        }
    }
    // 4) Far shadows: long shadows off, then the height-map shadows.
    if base(LONG_SHADOWS).is_some_and(|b| b >= 0.5) {
        out.push(vec![(LONG_SHADOWS, 0.0)]);
    }
    if let Some(b) = base(HEIGHT_SHADOWS) {
        let mut v = b.round();
        while v >= 1.0 {
            v -= 1.0;
            out.push(vec![(HEIGHT_SHADOWS, v)]);
        }
    }
    out
}

/// What the first `level` notches put in, option by option (`None`: the
/// user's own).
fn wanted(ladder: &[Notch], level: usize, key: &str) -> Option<f64> {
    ladder[..level.min(ladder.len())]
        .iter()
        .flatten()
        .filter(|(k, _)| *k == key)
        .map(|(_, v)| *v)
        .next_back()
}

/// The 0..=1 quantile of sorted values.
fn quantile(sorted: &[f32], q: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    let i = ((sorted.len() - 1) as f32 * q).round() as usize;
    sorted[i.min(sorted.len() - 1)]
}

/// The last second's figures: median and p90 of the card's busy time, the
/// median interval (ms), and whether the card is the limit.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Window {
    median: f32,
    p90: f32,
    interval: f32,
    gpu_bound: bool,
}

fn window(gpu: &mut [f32], intervals: &mut [f32]) -> Option<Window> {
    if gpu.len() < 10 {
        return None;
    }
    gpu.sort_by(f32::total_cmp);
    intervals.sort_by(f32::total_cmp);
    let (median, p90, interval) = (quantile(gpu, 0.5), quantile(gpu, 0.9), quantile(intervals, 0.5));
    Some(Window { median, p90, interval, gpu_bound: interval > 0.0 && median >= 0.85 * interval })
}

/// What the controller decides at a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Move {
    Stay,
    Down,
    Up,
}

/// The controller's state (no clock of its own: `now` is given).
struct Control {
    over_since: Option<Instant>,
    under_since: Option<Instant>,
    last_change: Option<Instant>,
    last_up: Option<Instant>,
    hold: Duration,
}

impl Control {
    fn new() -> Self {
        Self { over_since: None, under_since: None, last_change: None, last_up: None, hold: HOLD }
    }

    fn step(&mut self, now: Instant, w: Window, target_ms: f32, level: usize, steps: usize) -> Move {
        let over = w.gpu_bound && w.p90 > target_ms * 0.97;
        let under = w.p90 < target_ms * 0.80;
        self.over_since = if over { Some(self.over_since.unwrap_or(now)) } else { None };
        self.under_since = if under { Some(self.under_since.unwrap_or(now)) } else { None };
        let held = self.last_change.is_some_and(|t| now.duration_since(t) < self.hold);
        // Calm for two minutes: the hold is the base one again.
        if self.last_change.is_some_and(|t| now.duration_since(t) > Duration::from_secs(120)) {
            self.hold = HOLD;
        }
        if held {
            return Move::Stay;
        }
        if level < steps && self.over_since.is_some_and(|t| now.duration_since(t) >= Duration::from_secs(1)) {
            if self.last_up.is_some_and(|t| now.duration_since(t) < Duration::from_secs(10)) {
                self.hold = (self.hold * 2).min(HOLD_MAX);
            }
            self.last_up = None;
            self.changed(now);
            return Move::Down;
        }
        if level > 0 && self.under_since.is_some_and(|t| now.duration_since(t) >= Duration::from_secs(4)) {
            self.last_up = Some(now);
            self.changed(now);
            return Move::Up;
        }
        Move::Stay
    }

    fn changed(&mut self, now: Instant) {
        self.last_change = Some(now);
        self.over_since = None;
        self.under_since = None;
    }
}

fn label(key: &str) -> &'static str {
    match key {
        SCALE => "escala de render",
        "bvh_quality" => "calidad de estructura RT",
        "rt_directional_shadows" => "sombras del sol con RT",
        "rt_local_shadows" => "sombras locales con RT",
        "rt_dynamic_shadows" => "sombras en movimiento con RT",
        "rt_lod_light_shadows" => "luces lejanas con RT",
        VOLUMETRICS => "volumetricos",
        LONG_SHADOWS => "sombras largas",
        HEIGHT_SHADOWS => "sombras del terreno",
        _ => "ajuste",
    }
}

fn text(key: &str, v: f64) -> String {
    match key {
        SCALE => format!("{:.0} %", v * 100.0),
        "rt_dynamic_shadows" | "rt_lod_light_shadows" | LONG_SHADOWS => {
            if v >= 0.5 { "si" } else { "no" }.to_owned()
        }
        _ => match v.round() as i64 {
            0 => "bajo".to_owned(),
            1 => "medio".to_owned(),
            2 => "alto".to_owned(),
            3 => "ultra".to_owned(),
            n => n.to_string(),
        },
    }
}

/// The user's value of an option the governor may change now.
fn base_now(key: &str, scale: bool, live: bool) -> Option<f64> {
    if key == SCALE {
        return scale.then(|| crate::settings::governed_base(key).map(|b| b.0)).flatten();
    }
    if !live {
        return None;
    }
    crate::settings::governed_base(key).map(|b| b.0)
}

/// Puts the first `level` notches in force where they differ from what is;
/// `why` for the log.
fn apply(ladder: &[Notch], level: usize, why: &str) {
    for key in ALL {
        let Some((base, gov)) = crate::settings::governed_base(key) else { continue };
        let want = wanted(ladder, level, key).filter(|v| *v < base - 1e-6);
        let same = match (want, gov) {
            (None, None) => true,
            (Some(a), Some(b)) => (a - b).abs() < 1e-6,
            _ => false,
        };
        if same {
            continue;
        }
        if crate::settings::govern(key, want) {
            println!(
                "FPS objetivo: {} {} -> {} ({why})",
                label(key),
                text(key, gov.unwrap_or(base)),
                text(key, want.unwrap_or(base)),
            );
        }
    }
}

fn run() {
    let mut control = Control::new();
    let mut level = 0usize;
    let mut was_on = false;
    let mut summary_at = Instant::now();
    let (mut ticks, mut bound_ticks) = (0u32, 0u32);
    loop {
        std::thread::sleep(TICK);
        let target = TARGET.load(Relaxed);
        if target == 0 {
            if was_on {
                // Off: every value of the user's again.
                level = 0;
                apply(&[], 0, "apagado, valores del usuario");
                larp_gpu::fpsobj::want(false);
                larp_gpu::fpsobj::set_status(0, 0);
                STEP.store(0, Relaxed);
                control = Control::new();
                was_on = false;
            }
            continue;
        }
        if !was_on {
            larp_gpu::fpsobj::want(true);
            was_on = true;
            summary_at = Instant::now();
        }
        // La escala de render recrea los render targets (When::Reset): tirón. Solo con LARP_TV_FPS_ESCALA=1.
        let scale = std::env::var("LARP_TV_FPS_ESCALA").is_ok_and(|v| v == "1") && larp_gpu::dlss::live() && larp_gpu::dlss::answers();
        let live = crate::settings::live();
        let base = |k: &str| base_now(k, scale, live);
        let ladder = ladder(&base, scale);
        if level > ladder.len() {
            level = ladder.len();
        }
        let now = Instant::now();
        // Only frames after the last change (and its frame reset) count.
        let since = control.last_change.map(|t| t + Duration::from_millis(500));
        let samples: Vec<_> = larp_gpu::fpsobj::samples(WINDOW)
            .into_iter()
            .filter(|s| since.is_none_or(|t| s.at >= t))
            .collect();
        let mut gpu: Vec<f32> = samples.iter().map(|s| s.gpu_ms).collect();
        let mut intervals: Vec<f32> = samples.iter().map(|s| s.interval_ms).collect();
        let target_ms = 1000.0 / target as f32;
        if let Some(w) = window(&mut gpu, &mut intervals) {
            ticks += 1;
            bound_ticks += u32::from(w.gpu_bound);
            let why = format!("GPU p90 {:.1} ms, objetivo {:.1} ms", w.p90, target_ms);
            match control.step(now, w, target_ms, level, ladder.len()) {
                Move::Down => {
                    level += 1;
                    apply(&ladder, level, &why);
                }
                Move::Up => {
                    level -= 1;
                    apply(&ladder, level, &why);
                }
                Move::Stay => {
                    // The user's values may have changed under the ladder.
                    apply(&ladder, level, "nuevo valor del usuario");
                }
            }
            if now.duration_since(summary_at) >= Duration::from_secs(10) {
                println!(
                    "FPS objetivo {target}: GPU limitando {:.0} % del tiempo, paso {level} de {}, GPU mediana {:.1} ms p90 {:.1} ms, fotograma {:.1} ms",
                    100.0 * bound_ticks as f32 / ticks.max(1) as f32,
                    ladder.len(),
                    w.median,
                    w.p90,
                    w.interval,
                );
                summary_at = now;
                (ticks, bound_ticks) = (0, 0);
            }
        }
        STEP.store(level as u32, Relaxed);
        STEPS.store(ladder.len() as u32, Relaxed);
        larp_gpu::fpsobj::set_status(target, level as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bases(k: &str) -> Option<f64> {
        match k {
            SCALE => Some(0.67),
            "bvh_quality" => Some(2.0),
            "rt_directional_shadows" => Some(3.0),
            "rt_local_shadows" => Some(1.0),
            "rt_dynamic_shadows" => Some(1.0),
            "rt_lod_light_shadows" => Some(0.0),
            VOLUMETRICS => Some(2.0),
            LONG_SHADOWS => Some(1.0),
            HEIGHT_SHADOWS => Some(1.0),
            _ => None,
        }
    }

    #[test]
    fn ladder_never_goes_above_the_users_values_and_ends_at_the_floors() {
        let l = ladder(&bases, true);
        for level in 0..=l.len() {
            for key in ALL {
                if let (Some(v), Some(b)) = (wanted(&l, level, key), bases(key)) {
                    assert!(v <= b + 1e-9, "{key} {v} > {b}");
                }
            }
        }
        let end = l.len();
        assert!((wanted(&l, end, SCALE).unwrap() - 0.5).abs() < 1e-9);
        for k in RT_LEVELS {
            assert_eq!(wanted(&l, end, k).unwrap_or(bases(k).unwrap()), 0.0, "{k}");
        }
        assert_eq!(wanted(&l, end, "rt_dynamic_shadows"), Some(0.0));
        assert_eq!(wanted(&l, end, "rt_lod_light_shadows"), None);
        assert_eq!(wanted(&l, end, VOLUMETRICS), Some(0.0));
        assert_eq!(wanted(&l, end, LONG_SHADOWS), Some(0.0));
        assert_eq!(wanted(&l, end, HEIGHT_SHADOWS), Some(0.0));
        assert_eq!(wanted(&l, 0, SCALE), None);
        // Each notch changes something.
        assert!(l.iter().all(|n| !n.is_empty()));
        // Scale first: 0.62, 0.57, 0.52, 0.5.
        assert_eq!(l[0], vec![(SCALE, 0.62)]);
        assert_eq!(l[3], vec![(SCALE, 0.5)]);
        // RT: three notches (the sun from ultra), then the switches.
        assert_eq!(l[4], vec![("bvh_quality", 1.0), ("rt_directional_shadows", 2.0), ("rt_local_shadows", 0.0)]);
        assert_eq!(l[5], vec![("bvh_quality", 0.0), ("rt_directional_shadows", 1.0)]);
        assert_eq!(l[6], vec![("rt_directional_shadows", 0.0)]);
        assert_eq!(l[7], vec![("rt_dynamic_shadows", 0.0)]);
        let no_scale = ladder(&bases, false);
        assert!(no_scale.iter().flatten().all(|(k, _)| *k != SCALE));
        // Never textures, draw or detail distance.
        for (k, _) in l.iter().flatten() {
            assert!(!k.contains("tex") && !k.contains("lod_scale") && *k != "grass_lod" && *k != "draw_scale");
        }
    }

    fn w(p90: f32, bound: bool) -> Window {
        Window { median: p90, p90, interval: 16.6, gpu_bound: bound }
    }

    #[test]
    fn down_after_a_second_up_after_four_hold_and_backoff() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut c = Control::new();
        let t = 16.67;
        // CPU-bound and slow: never down.
        for i in 0..20 {
            assert_eq!(c.step(at(i * 250), w(20.0, false), t, 0, 5), Move::Stay);
        }
        let mut c = Control::new();
        assert_eq!(c.step(at(0), w(17.0, true), t, 0, 5), Move::Stay);
        assert_eq!(c.step(at(750), w(17.0, true), t, 0, 5), Move::Stay);
        assert_eq!(c.step(at(1000), w(17.0, true), t, 0, 5), Move::Down);
        // Held 3 s even when still slow.
        for ms in [1250, 2000, 3000, 3750] {
            assert_eq!(c.step(at(ms), w(17.0, true), t, 1, 5), Move::Stay);
        }
        // Fast for 4 s: up.
        let mut c = Control::new();
        for ms in (0..4000).step_by(250) {
            assert_eq!(c.step(at(ms), w(10.0, true), t, 1, 5), Move::Stay);
        }
        assert_eq!(c.step(at(4000), w(10.0, true), t, 1, 5), Move::Up);
        // Undone within 10 s: the hold doubles.
        assert_eq!(c.step(at(7000), w(17.0, true), t, 0, 5), Move::Stay);
        assert_eq!(c.step(at(8000), w(17.0, true), t, 0, 5), Move::Down);
        assert_eq!(c.hold, HOLD * 2);
        // At the bottom of the ladder nothing more goes down.
        let mut c = Control::new();
        assert_eq!(c.step(at(0), w(30.0, true), t, 5, 5), Move::Stay);
        assert_eq!(c.step(at(2000), w(30.0, true), t, 5, 5), Move::Stay);
        // Between 0.80 T and 0.97 T: stays.
        let mut c = Control::new();
        for ms in (0..20000).step_by(250) {
            assert_eq!(c.step(at(ms), w(15.0, true), t, 2, 5), Move::Stay);
        }
    }

    #[test]
    fn window_says_cpu_bound_below_85_percent() {
        let mut g = vec![10.0; 20];
        let mut i = vec![16.6; 20];
        assert!(!window(&mut g, &mut i).unwrap().gpu_bound);
        let mut g = vec![15.0; 20];
        assert!(window(&mut g, &mut i).unwrap().gpu_bound);
        let mut g = vec![15.0; 5];
        assert_eq!(window(&mut g, &mut i), None);
    }
}
