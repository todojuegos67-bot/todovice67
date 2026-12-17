//! Samplers as the host describes them, from the console's sampler
//! description (`CreateSamplerX`), which names the hardware's sampler
//! fields. (Immediate samplers in shader code come decoded with the
//! translation.)

use windows::Win32::Graphics::Direct3D12::*;

/// The fields both forms share.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fields {
    /// Point 0, bilinear 1, anisotropic point 2, anisotropic bilinear 3.
    mag: u32,
    min: u32,
    /// None 0, point 1, linear 2.
    mip: u32,
    /// Plain 0, minimum 1, maximum 2.
    mode: u32,
    /// Host address modes.
    address: [u32; 3],
    anisotropy: u32,
    /// Host comparison function.
    compare: u32,
    min_lod: f32,
    max_lod: f32,
    bias: f32,
    border: [f32; 4],
}

/// `LARP_ANISO` (2..=16): anisotropic filtering forced on; 0 off (read once).
fn forced_anisotropy() -> u32 {
    static LEVEL: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *LEVEL.get_or_init(|| {
        std::env::var("LARP_ANISO").ok().and_then(|v| v.trim().parse::<u32>().ok()).filter(|&n| n >= 2).map_or(0, |n| n.min(16))
    })
}

impl Fields {
    fn host(&self) -> (D3D12_SAMPLER_DESC, bool) {
        let linear = |f: u32| u32::from(f == 1 || f == 3);
        let aniso = self.mag >= 2 || self.min >= 2;
        // The console compares when the instruction says so, with the
        // sampler's function; the host needs a comparison sampler for that.
        // A sampler given a real test (less ... greater-or-equal) is one;
        // never, always and none are plain samplers.
        const LESS: u32 = 2;
        const GREATER_EQUAL: u32 = 7;
        let compares = (LESS..=GREATER_EQUAL).contains(&self.compare);
        let reduction = match self.mode {
            1 => 2,
            2 => 3,
            _ => u32::from(compares),
        };
        // TodoVice 67 (LARP_ANISO, the launcher's "Filtrado anisotrópico"): the
        // title's plain trilinear samplers become anisotropic, and its own
        // anisotropic ones reach at least that level. Comparison, min/max and
        // samplers with no linear mip filter are left as they are.
        let forced = forced_anisotropy();
        let upgrade = forced > 1
            && !aniso
            && !compares
            && self.mode == 0
            && self.mip == 2
            && linear(self.min) == 1
            && linear(self.mag) == 1;
        let aniso_level = if aniso { self.anisotropy.clamp(1, 16).max(if compares { 1 } else { forced }) } else { forced };
        let touched = forced > 1 && (upgrade || (aniso && self.anisotropy < forced && !compares));
        let aniso = aniso || upgrade;
        // TodoVice 67: in the log, what the forced filtering does (said every 4096 samplers made).
        if forced > 1 {
            use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
            static MADE: AtomicU64 = AtomicU64::new(0);
            static UPGRADED: AtomicU64 = AtomicU64::new(0);
            static RAISED: AtomicU64 = AtomicU64::new(0);
            if upgrade {
                UPGRADED.fetch_add(1, Relaxed);
            } else if aniso && self.anisotropy < forced && !compares {
                RAISED.fetch_add(1, Relaxed);
            }
            let n = MADE.fetch_add(1, Relaxed) + 1;
            if n == 64 || n % 4096 == 0 {
                tracing::info!(
                    level = forced,
                    made = n,
                    upgraded = UPGRADED.load(Relaxed),
                    raised = RAISED.load(Relaxed),
                    "anisotropic filtering (LARP_ANISO): samplers made, trilinear ones turned anisotropic, anisotropic ones raised to the level"
                );
            }
        }
        let filter = if aniso {
            0x55
        } else {
            linear(self.min) << 4 | linear(self.mag) << 2 | u32::from(self.mip == 2)
        };
        (D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER((reduction << 7 | filter) as i32),
            AddressU: D3D12_TEXTURE_ADDRESS_MODE(self.address[0] as i32),
            AddressV: D3D12_TEXTURE_ADDRESS_MODE(self.address[1] as i32),
            AddressW: D3D12_TEXTURE_ADDRESS_MODE(self.address[2] as i32),
            // Tequila 94e3ef8: leave LARP_MIP_BIAS to the shared host policy.
            MipLODBias: self.bias,
            MaxAnisotropy: if aniso { aniso_level.clamp(1, 16) } else { 1 },
            ComparisonFunc: D3D12_COMPARISON_FUNC(self.compare.max(1) as i32),
            BorderColor: self.border,
            MinLOD: self.min_lod,
            // Without a mip filter the console samples mip 0 only.
            MaxLOD: if self.mip == 0 {
                self.min_lod
            } else {
                self.max_lod
            },
        }, touched)
    }
}

/// `LARP_SECONDARY_MIP_BIAS`: include the console's secondary sampler LOD bias
/// (word 12) when building host samplers. Defaults on; `0` / `off` disables it
/// for matched visual comparisons.
fn secondary_bias_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_SECONDARY_MIP_BIAS", "secondary sampler mip bias")
}

/// Secondary bias is signed 1.4. Combine the title fields before the
/// shared host policy runs, preserving a lone primary (including -0).
fn level_bias(primary: f32, secondary: f32, use_secondary: bool) -> f32 {
    let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
    let primary = finite(primary);
    let secondary = if use_secondary {
        finite(secondary).clamp(-2.0, 31.0 / 16.0)
    } else {
        0.0
    };
    let sum = if secondary == 0.0 { primary } else { primary + secondary };
    sum.clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX)
}

/// The console's sampler description (27 words): flags, magnification,
/// minification, mip and depth filters, filter mode, three address modes,
/// minimum and maximum LOD, LOD bias, secondary bias, anisotropy, its bias
/// and threshold, comparison, border color, then tuning words.
pub(crate) fn console(words: &[u32; 27]) -> D3D12_SAMPLER_DESC {
    console_noted(words).0
}

/// [`console`], and whether `LARP_ANISO` changed it.
pub(crate) fn console_noted(words: &[u32; 27]) -> (D3D12_SAMPLER_DESC, bool) {
    let f = |i: usize| f32::from_bits(words[i]);
    Fields {
        mag: words[1],
        min: words[2],
        mip: words[3],
        mode: words[5],
        address: [words[6], words[7], words[8]],
        min_lod: f(9),
        max_lod: f(10),
        bias: level_bias(f(11), f(12), secondary_bias_enabled()),
        anisotropy: words[13],
        compare: words[16],
        border: [f(17), f(18), f(19), f(20)],
    }
    .host()
}

/// TV_SAMPLERS: `LARP_ANISO` on a sampler already in the host's form (the
/// title's `CreateSampler` descriptors and root signatures' static samplers),
/// with the exclusions of [`Fields::host`]: plain trilinear (min, mag and mip
/// linear, no comparison, no min/max) becomes anisotropic at the level;
/// anisotropic non-comparison ones are raised to it; the rest as they are.
/// Whether it changed.
pub(crate) fn upgrade_host(mut d: D3D12_SAMPLER_DESC) -> (D3D12_SAMPLER_DESC, bool) {
    let forced = forced_anisotropy();
    if forced < 2 {
        return (d, false);
    }
    let f = d.Filter.0 as u32;
    let reduction = (f >> 7) & 3;
    let compares = reduction == 1;
    if f & 0x40 != 0 {
        if !compares && d.MaxAnisotropy < forced {
            d.MaxAnisotropy = forced;
            return (d, true);
        }
        return (d, false);
    }
    let trilinear = f & 3 == 1 && (f >> 2) & 3 == 1 && (f >> 4) & 3 == 1;
    if reduction == 0 && trilinear {
        d.Filter = D3D12_FILTER(0x55);
        d.MaxAnisotropy = forced;
        return (d, true);
    }
    (d, false)
}

/// TV_SAMPLERS: the ways the title's samplers reach the card.
pub(crate) const PATH_CONSOLE: usize = 0;
pub(crate) const PATH_HOST: usize = 1;
pub(crate) const PATH_STATIC: usize = 2;
const PATHS: [&str; 3] = ["heap(CreateSamplerX)", "heap(CreateSampler)", "estaticos(root signature)"];
/// Per path: written, changed by LARP_ANISO, changed by LARP_MIP_BIAS.
static COUNTS: [[std::sync::atomic::AtomicU64; 3]; 3] =
    [const { [const { std::sync::atomic::AtomicU64::new(0) }; 3] }; 3];
/// Per path: a 4096-bit set of the samplers' hashes (distinct, approximately).
static SEEN: [[std::sync::atomic::AtomicU64; 64]; 3] =
    [const { [const { std::sync::atomic::AtomicU64::new(0) }; 64] }; 3];
static NEXT_LINE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(30_000);

/// TV_SAMPLERS: one sampler of `path` written as `d`; every 30 s a line.
pub(crate) fn tv_note(path: usize, d: &D3D12_SAMPLER_DESC, aniso: bool, bias: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    let c = &COUNTS[path];
    c[0].fetch_add(1, Relaxed);
    if aniso {
        c[1].fetch_add(1, Relaxed);
    }
    if bias {
        c[2].fetch_add(1, Relaxed);
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for w in [
        d.Filter.0 as u32,
        d.AddressU.0 as u32,
        d.AddressV.0 as u32,
        d.AddressW.0 as u32,
        d.MipLODBias.to_bits(),
        d.MaxAnisotropy,
        d.ComparisonFunc.0 as u32,
        d.MinLOD.to_bits(),
        d.MaxLOD.to_bits(),
    ] {
        h = (h ^ u64::from(w)).wrapping_mul(0x0100_0000_01b3);
    }
    let bit = (h >> 20) as usize & 4095;
    SEEN[path][bit / 64].fetch_or(1 << (bit % 64), Relaxed);
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let now = START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64;
    let next = NEXT_LINE_MS.load(Relaxed);
    if now < next || NEXT_LINE_MS.compare_exchange(next, now + 30_000, Relaxed, Relaxed).is_err() {
        return;
    }
    let parts: Vec<String> = (0..3)
        .map(|p| {
            let [w, a, b] = [0, 1, 2].map(|i| COUNTS[p][i].swap(0, Relaxed));
            let distinct: u32 = SEEN[p].iter().map(|x| x.swap(0, Relaxed).count_ones()).sum();
            format!(
                "{}: escritos={w} distintos~{distinct} aniso_cambiados={a} sin_aniso={} bias_cambiados={b} sin_bias={}",
                PATHS[p],
                w.saturating_sub(a),
                w.saturating_sub(b)
            )
        })
        .collect();
    tracing::info!(
        aniso = forced_anisotropy(),
        "TV_SAMPLERS (30 s): {}",
        parts.join(" | ")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combine_bias_words_before_host_policy() {
        let mut words = [0; 27];
        for (primary, secondary, expected) in [
            (0.0f32, -1.5f32, -1.5f32),
            (-0.25, -2.0, -2.25),
            (-0.0, -0.0, -0.0),
            (1.0, 31.0 / 16.0, 2.9375),
            (1.0, 3.0, 2.9375),
            (f32::NAN, -4.0, -2.0),
            (0.5, f32::INFINITY, 0.5),
            (f32::NEG_INFINITY, f32::NAN, 0.0),
            (15.0, 1.0, D3D12_MIP_LOD_BIAS_MAX),
            (-15.0, -2.0, D3D12_MIP_LOD_BIAS_MIN),
            (f32::MAX, 0.0, D3D12_MIP_LOD_BIAS_MAX),
        ] {
            words[11] = primary.to_bits();
            words[12] = secondary.to_bits();
            assert_eq!(console(&words).MipLODBias.to_bits(), expected.to_bits());
        }
    }

    #[test]
    fn disabled_secondary_bias_ignores_word_12_and_preserves_primary() {
        assert_eq!(level_bias(0.0, -1.5, false).to_bits(), 0.0f32.to_bits());
        assert_eq!(level_bias(-0.0, -1.5, false).to_bits(), (-0.0f32).to_bits());
        assert_eq!(level_bias(-0.25, -2.0, false).to_bits(), (-0.25f32).to_bits());
        assert_eq!(level_bias(f32::NAN, -2.0, false).to_bits(), 0.0f32.to_bits());
    }

    #[test]
    fn console_passes_title_bias_to_the_shared_policy_unchanged() {
        let mut words = [0; 27];
        words[10] = 8.0f32.to_bits();
        for filters in [[1, 1, 2], [3, 3, 2], [0, 0, 1], [1, 1, 0]] {
            words[1..=3].copy_from_slice(&filters);
            for bias in [-1.5f32, -0.0, 0.5] {
                words[11] = bias.to_bits();
                assert_eq!(console(&words).MipLODBias.to_bits(), words[11]);
            }
        }
    }
}
