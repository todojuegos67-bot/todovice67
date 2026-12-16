//! TodoVice measurement of the card's memory (`TV_VRAM_MEDIDA:`, info, every
//! 30 s). Measures only: nothing it does changes what is made, kept, let go
//! or drawn. The hot paths store atomics (a load, and a store only where the
//! value changes); everything else is walked at the 30 s line.
//!
//! - Copies (`crate::shadow`): per copy, the kinds of bind that asked for it
//!   since the last line ([`kind`], at `Shadow::refresh`, `used_by`,
//!   `refresh_exact`), its bytes on the card / in the PC, the span asked
//!   inside each window, and how long since its last use.
//! - Title textures' host copies: last use by a list and, for render
//!   targets and depth, whether some frame read them before writing them
//!   ([`texture_use`], at `HostList::uses`).

use crate::askwhy::Who;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicU32, AtomicU64};

const EVERY_MS: u64 = 30_000;

/// Notes in `kinds` that `who` asked for the copy.
#[inline]
pub(crate) fn kind(kinds: &AtomicU32, who: Who) {
    let bit = 1u32 << (who as u32);
    if kinds.load(Relaxed) & bit == 0 {
        kinds.fetch_or(bit, Relaxed);
    }
}

/// A list's use of a title texture's host copy (`HostList::uses`);
/// `write`: the use writes it.
#[inline]
pub(crate) fn texture_use(copy: &crate::resource::HostTexture, write: bool) {
    crate::host::note_used(&copy.tv_used);
    let frame = crate::frame::current();
    if copy.tv_frame.load(Relaxed) != frame {
        copy.tv_frame.store(frame, Relaxed);
        if !write && !copy.tv_read_first.load(Relaxed) {
            copy.tv_read_first.store(true, Relaxed);
        }
    }
}

const fn bits(whos: &[Who]) -> u32 {
    let mut m = 0;
    let mut i = 0;
    while i < whos.len() {
        m |= 1 << (whos[i] as u32);
        i += 1;
    }
    m
}

const VB_IB: u32 = bits(&[Who::Vertex, Who::Index]);
const CBV: u32 = bits(&[Who::RootCbv, Who::TableCbv]);
const SRV: u32 = bits(&[Who::RootSrvSized, Who::RootSrv, Who::TableSrv, Who::HeapViews]);

static LAST: AtomicU64 = AtomicU64::new(0);

/// Once a second (the frame line's); writes the line every [`EVERY_MS`].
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
    line();
    let (on, title_n, title_bytes, members, own, held, placed, fallbacks) = crate::poolheap::tv_alias_figures();
    tracing::info!(
        "TV_ALIAS: on={} (LARP_TV_ALIAS) pool del titulo: {} objetos, {}MB de direcciones | layout: miembros {} | propia {}MB -> heap {}MB, ahorro {}MB | copias colocadas {} | \
         fallbacks (memoria propia) {}",
        u8::from(on),
        title_n,
        title_bytes >> 20,
        members,
        own >> 20,
        held >> 20,
        own.saturating_sub(held) >> 20,
        placed,
        fallbacks,
    );
}

fn line() {
    let mb = |b: u64| b >> 20;
    // Copies: [vb/ib, cbv, srv, uav/other, unbound] card bytes; vb/ib only.
    let mut by = [0u64; 5];
    let mut vb_only = 0u64;
    let mut card = 0u64;
    let mut pc = 0u64;
    let mut cold = [0u64; 2];
    let mut cold_pc = [0u64; 2];
    let mut windows = [0u64; 4]; // count, card+pc bytes, bytes of the span asked, of them card
    let mut copies = 0u64;
    crate::shadow::tv_medida_each(|s| {
        let kinds = s.tv_kinds.swap(0, Relaxed);
        let (c, p, window, low, high, len, used) = s.tv_medida();
        copies += 1;
        card += c;
        pc += p;
        let i = if kinds & VB_IB != 0 {
            0
        } else if kinds & CBV != 0 {
            1
        } else if kinds & SRV != 0 {
            2
        } else if kinds != 0 {
            3
        } else {
            4
        };
        by[i] += c;
        if kinds != 0 && kinds & !VB_IB == 0 {
            vb_only += c;
        }
        for (k, ms) in [5_000u64, 30_000].into_iter().enumerate() {
            if crate::host::long_ago(used, ms, 0) {
                cold[k] += c;
                cold_pc[k] += p;
            }
        }
        if window {
            windows[0] += 1;
            windows[1] += len;
            windows[2] += if high > low { (high - low).min(len) } else { 0 };
            windows[3] += c;
        }
    });
    // Title textures' host copies.
    let mut tex = [0u64; 3]; // bytes, cold 5 s, cold 30 s
    let mut targets = [0u64; 3]; // rt/ds bytes, used in the period, of them never read first in a frame
    crate::resource::tv_medida_textures(|t| {
        let (bytes, flags) = t.tv_shape();
        let used = t.tv_used.load(Relaxed);
        let read_first = t.tv_read_first.swap(false, Relaxed);
        tex[0] += bytes;
        if crate::host::long_ago(used, 5_000, 0) {
            tex[1] += bytes;
        }
        let cold30 = crate::host::long_ago(used, 30_000, 0);
        if cold30 {
            tex[2] += bytes;
        }
        if flags & 0x3 != 0 {
            targets[0] += bytes;
            if !cold30 {
                targets[1] += bytes;
                if !read_first {
                    targets[2] += bytes;
                }
            }
        }
    });
    let a = crate::hostmem::now();
    let pool = |p: crate::hostmem::Pool| mb(a.pools[p as usize][crate::hostmem::Place::Card as usize]);
    use crate::hostmem::Pool as P;
    tracing::info!(
        "TV_VRAM_MEDIDA: copias {copies} card={}MB pc={}MB (pool Copies card={}MB) | por uso 30s card: vb/ib={}MB (solo vb/ib {}MB) cbv={}MB srv={}MB uav/otro={}MB sin_bind={}MB | frias card >5s={}MB >30s={}MB (pc >5s={}MB >30s={}MB) | ventanas {} = {}MB, rango pedido {}MB, en card {}MB | texturas host {}MB frias >5s={}MB >30s={}MB | rt/ds {}MB, usados 30s {}MB, sin leer antes de escribir en ningun frame {}MB | pools card MB: Textures={} Copies={} Streamed={} Geometry={} RayTracing={} FedHeap={} Bind={} AliasPool={} FrameGen={} | streamed kept={}MB",
        mb(card), mb(pc), pool(P::Copies),
        mb(by[0]), mb(vb_only), mb(by[1]), mb(by[2]), mb(by[3]), mb(by[4]),
        mb(cold[0]), mb(cold[1]), mb(cold_pc[0]), mb(cold_pc[1]),
        windows[0], mb(windows[1]), mb(windows[2]), mb(windows[3]),
        mb(tex[0]), mb(tex[1]), mb(tex[2]),
        mb(targets[0]), mb(targets[1]), mb(targets[2]),
        pool(P::Textures), pool(P::Copies), pool(P::Streamed), pool(P::Geometry), pool(P::RayTracing),
        pool(P::FedHeap), pool(P::Bind), pool(P::AliasPool), pool(P::FrameGen),
        mb(crate::mips::kept_bytes()),
    );
}
