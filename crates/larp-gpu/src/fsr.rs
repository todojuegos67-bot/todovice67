//! AMD FSR in place of the title's FidelityFX upscaler: the second answer
//! of [`crate::dlss`], whose four entry points pass a context made for FSR
//! here. The title's descriptions are FidelityFX's public API, the same
//! structures AMD's PC runtime takes ([`crate::ffx`]), so FSR is the title's
//! own calls passed on with what names the console replaced by the host's:
//! the backend description, the command list and the resources.
//!
//! The runtime picks the newest upscaler the card has (FSR 4 on the AMD
//! cards that have it, else FSR 3.1); [`version`] says which.
//!
//! AMD's documents ask that every input be readable by a compute shader
//! when the dispatch is recorded, and the output writable
//! (`super-resolution-upscaler.md`, "Input resources"). A title texture's
//! host texture is driven by enhanced barriers alone (`crate::barriers`),
//! and is in the layout the title's barriers leave it in: the state the
//! title states in the description. So each resource is stated as the
//! title states it where that holds the read or unordered access the
//! runtime needs; one stated without (the title's reactive and
//! transparency masks, left as its mask pass wrote them,
//! `gctx_ffx_dispatch_pass_q`) is moved for the
//! dispatch and back by a transition of the title's kind
//! ([`crate::barriers::title_transition`]). Not known, the SDK having no
//! backend source: whether the runtime records barriers of its own on what
//! it is handed.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::core::Interface;

use crate::ffx::{self, Header};
use crate::object::This;

/// `ffxCreateContextDescUpscale`.
#[repr(C)]
#[derive(Clone, Copy)]
struct CreateUpscale {
    header: Header,
    flags: u32,
    max_render: [u32; 2],
    max_upscale: [u32; 2],
    message: Option<Message>,
}

/// `ffxCreateContextDescUpscaleVersion`: the version of the headers the
/// descriptions' layout is from.
#[repr(C)]
struct UpscaleVersion {
    header: Header,
    version: u32,
}

/// `ffxApiMessage`.
type Message = unsafe extern "C" fn(kind: u32, text: *const u16);

/// `ffxDispatchDescUpscale` (its booleans as bytes, as the title writes
/// them).
#[repr(C)]
#[derive(Clone, Copy)]
struct DispatchUpscale {
    header: Header,
    command_list: *mut c_void,
    /// Colour, depth, motion vectors, exposure, reactive, transparency and
    /// composition, output.
    resources: [ffx::Resource; 7],
    jitter: [f32; 2],
    vectors_scale: [f32; 2],
    render: [u32; 2],
    upscale: [u32; 2],
    sharpen: u8,
    sharpness: f32,
    frame_ms: f32,
    pre_exposure: f32,
    reset: u8,
    planes: [f32; 2],
    fov: f32,
    meters: f32,
    flags: u32,
}

const _: () = {
    assert!(std::mem::size_of::<ffx::Resource>() == 0x30);
    assert!(std::mem::size_of::<CreateUpscale>() == 0x30);
    assert!(std::mem::offset_of!(DispatchUpscale, jitter) == 0x168);
    assert!(std::mem::offset_of!(DispatchUpscale, sharpness) == 0x18C);
    assert!(std::mem::offset_of!(DispatchUpscale, reset) == 0x198);
    assert!(std::mem::size_of::<DispatchUpscale>() == 0x1B0);
};

const OUTPUT: usize = 6;
/// The inputs the dispatch cannot do without: colour, depth, motion
/// vectors.
const REQUIRED: [usize; 3] = [0, 1, 2];

/// `FFX_UPSCALE_ENABLE_*` create flags the frame generation is told.
const DISPLAY_RESOLUTION_MV: u32 = 1 << 1;
const MV_JITTERED: u32 = 1 << 2;
const DEPTH_INVERTED: u32 = 1 << 3;

/// The runtime's answer, at the first ask.
static PREPARED: OnceLock<Result<String, String>> = OnceLock::new();

/// Makes the runtime ready ([`crate::ffx::prepare`]) and checks that it
/// offers an upscaler on the host device. Ok: the line to print; Err: why
/// FSR is not used.
pub fn prepare() -> Result<String, String> {
    let answer = PREPARED
        .get_or_init(|| {
            let line = ffx::prepare()?;
            if ffx::versions(ffx::CREATE_UPSCALE).is_empty() {
                return Err(format!("the FidelityFX runtime offers no upscaler on this device ({line})"));
            }
            Ok(line)
        })
        .clone();
    if answer.is_ok() {
        warm_at_boot();
    }
    answer
}

/// The title's create flags (log 16/12: 0x29 = HDR | depth inverted |
/// auto exposure).
const TITLE_FLAGS: u32 = 0x29;
/// Largest output warmed at boot: the display the console reports (4K).
const BOOT_UPSCALE: [u32; 2] = [3840, 2160];

/// The boot warm-up under way (true) and its end.
static BOOT_WARM: (Mutex<bool>, std::sync::Condvar) =
    (Mutex::new(false), std::sync::Condvar::new());

/// FSR 4 at boot, whatever upscaler the player picked: a player who
/// switches to FSR mid-game made the title create its context then, and the
/// NVIDIA driver compiled the INT8 pipelines for over 21 s in play (16/12).
/// Made now on a thread of ours, as soon as the runtime answers 4.x. Each
/// build is a new exe, so the driver's cache may not carry over: always.
/// `LARP_FSR4_BOOT_WARM=0` turns it off.
fn warm_at_boot() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if std::env::var("LARP_FSR4_BOOT_WARM").is_ok_and(|v| v.trim() == "0") {
            return;
        }
        let newest = ffx::versions(ffx::CREATE_UPSCALE)
            .into_iter()
            .next()
            .map(|v| v.1);
        if !newest.as_deref().is_some_and(|v| v.starts_with('4')) {
            tracing::info!(
                runs = newest.as_deref().unwrap_or("?"),
                "FSR 4: boot warm-up not needed"
            );
            return;
        }
        *BOOT_WARM.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
        let spawned = std::thread::Builder::new()
            .name("larp-fsr4-boot-warm".into())
            .spawn(|| {
                struct Done;
                impl Drop for Done {
                    fn drop(&mut self) {
                        *BOOT_WARM.0.lock().unwrap_or_else(|e| e.into_inner()) = false;
                        BOOT_WARM.1.notify_all();
                    }
                }
                let _done = Done;
                let [w, h] = BOOT_UPSCALE;
                tracing::info!("FSR 4: boot warm-up started");
                // The context at the largest render size (the title's is the
                // output's); a dispatch per ratio that matters: native AA,
                // quality (1/1.5) and performance (1/2), in case the runtime
                // picks its model by the ratio.
                warm(
                    TITLE_FLAGS,
                    BOOT_UPSCALE,
                    BOOT_UPSCALE,
                    None,
                    &[[w, h], [w * 2 / 3, h * 2 / 3], [w / 2, h / 2]],
                );
            });
        if spawned.is_err() {
            *BOOT_WARM.0.lock().unwrap_or_else(|e| e.into_inner()) = false;
            tracing::warn!("FSR 4: no thread for the boot warm-up");
        }
    });
}

/// Waits for the boot warm-up (the title creating its context meanwhile),
/// feeding the title's watchdog; at most 3 minutes, so a lost device does
/// not hold the title for good.
fn wait_boot_warm() {
    let mut running = BOOT_WARM.0.lock().unwrap_or_else(|e| e.into_inner());
    if !*running {
        return;
    }
    let _w = crate::pipeline::FeedingWatchdog::new();
    let started = std::time::Instant::now();
    tracing::info!("FSR 4: the title's context waits for the boot warm-up");
    let limit = std::time::Duration::from_secs(180);
    while *running && started.elapsed() < limit {
        running = BOOT_WARM
            .1
            .wait_timeout(running, std::time::Duration::from_millis(500))
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    tracing::info!(
        ms = started.elapsed().as_millis() as u64,
        still = *running,
        "FSR 4: boot warm-up waited"
    );
}

/// FSR can answer: [`prepare`] found the runtime and an upscaler.
pub fn ready() -> bool {
    PREPARED.get().is_some_and(Result::is_ok)
}

/// The version the last context made runs, as the runtime names it.
static RUNNING: Mutex<Option<String>> = Mutex::new(None);

/// The FSR version that answers: the one the last context made runs, else
/// the newest the runtime offers (the one it picks).
pub fn version() -> Option<String> {
    let running = RUNNING.lock().unwrap_or_else(|e| e.into_inner()).clone();
    running.or_else(|| if ready() { ffx::versions(ffx::CREATE_UPSCALE).into_iter().next().map(|v| v.1) } else { None })
}

/// The runtime's context. Destroyed when the last share goes: the title's
/// context's, and each host list's that recorded a dispatch of it
/// ([`crate::host::HostList::hold`]), let go once it has run: the runtime
/// releases its resources at once.
struct Runtime {
    /// One caller at a time (`crate::ffx::Api`).
    context: Mutex<Upscaler>,
}

// Only a successful dispatch can consume a pending reset. Keep it per
// context and order it with dispatch under the existing runtime lock.
struct Upscaler {
    handle: ffx::Context,
    gap: bool,
}

impl Upscaler {
    fn record(&mut self, requested: bool, dispatch: impl FnOnce(&mut ffx::Context, bool) -> u32) -> (u32, bool) {
        let reset = requested || self.gap;
        let result = dispatch(&mut self.handle, reset);
        self.gap = result != ffx::OK;
        (result, reset)
    }
}

impl Runtime {
    fn missed(&self) {
        self.context.lock().unwrap_or_else(|e| e.into_inner()).gap = true;
    }
}

// SAFETY: the runtime's handle, used under its lock.
unsafe impl Send for Runtime {}
// SAFETY: as above.
unsafe impl Sync for Runtime {}

impl Drop for Runtime {
    fn drop(&mut self) {
        let Some(api) = ffx::api() else { return };
        let context = self.context.get_mut().unwrap_or_else(|e| e.into_inner());
        // SAFETY: a context the runtime made, used by nothing still to run.
        let result = unsafe { (api.destroy)(&mut context.handle, std::ptr::null()) };
        if result != ffx::OK {
            tracing::warn!(result, "FSR: a context could not be destroyed");
        }
        DESTROYED.fetch_add(1, Relaxed);
    }
}

/// The FSR side of a context the title made: the runtime's, if it made one.
pub(crate) struct Context {
    runtime: Option<Arc<Runtime>>,
}

/// Since the start: contexts made and destroyed, and refused.
static CREATED: AtomicU64 = AtomicU64::new(0);
static DESTROYED: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
/// Since the last report: dispatches recorded, failed, and with nothing
/// recorded (no host list, resource or context).
static EVALUATED: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);

/// The runtime's messages, the first 50.
unsafe extern "C" fn message(kind: u32, text: *const u16) {
    static SAID: AtomicU64 = AtomicU64::new(0);
    if text.is_null() || SAID.fetch_add(1, Relaxed) >= 50 {
        return;
    }
    let mut len = 0;
    // SAFETY: the runtime passes a terminated string, valid for the call.
    while unsafe { text.add(len).read() } != 0 {
        len += 1;
    }
    // SAFETY: `len` characters, read above.
    let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
    let kind = if kind == 0 { "error" } else { "warning" };
    tracing::warn!(kind, "FSR: the runtime says: {}", text.trim_end());
}

/// The version description in the chain of the title's creation, if it has
/// one.
fn title_version(desc: *const u8) -> Option<u32> {
    // SAFETY: the title's description, its header first.
    let mut next = unsafe { desc.cast::<Header>().read_unaligned() }.next;
    // (The title chains two: its console backend's and the version.)
    for _ in 0..8 {
        if next.is_null() {
            return None;
        }
        // SAFETY: a description of the title's chain.
        let header = unsafe { next.read_unaligned() };
        if header.kind == ffx::CREATE_UPSCALE_VERSION {
            // SAFETY: `ffxCreateContextDescUpscaleVersion`.
            return Some(unsafe { next.cast::<UpscaleVersion>().read_unaligned() }.version);
        }
        next = header.next;
    }
    None
}

/// The title's `ffxCreateContextDescUpscale` made on the PC runtime: its
/// flags and sizes, its version description, the host device's backend in
/// place of its console's, and a message callback of ours (the title gives
/// none). Returns the context and the runtime's result; a refused context
/// has no runtime, and its dispatches record nothing.
pub(crate) fn create(desc: *const u8) -> (Context, u32) {
    let _zone = larp_tracy::zone!("upscaler: FSR context");
    // SAFETY: the title's description of this type.
    let title = unsafe { desc.cast::<CreateUpscale>().read_unaligned() };
    let refused = |why: &str, result: u32| {
        REFUSED.fetch_add(1, Relaxed);
        tracing::error!(
            result,
            "FSR: the title's upscaler context was not made: {why}; its dispatches record nothing and the output keeps \
             what it had"
        );
        (Context { runtime: None }, if result == ffx::OK { ffx::ERROR } else { result })
    };
    let Some(api) = ffx::api() else { return refused("no FidelityFX runtime", ffx::ERROR) };
    if ffx::device_removed() {
        return refused("the host device is removed", ffx::ERROR);
    }
    // FSR 4's pipelines made at boot first: one compile, not two.
    wait_boot_warm();
    let Some(mut backend) = ffx::backend() else { return refused("no host device", ffx::ERROR) };
    let version = title_version(desc);
    let mut version_desc = UpscaleVersion { header: Header::new(ffx::CREATE_UPSCALE_VERSION), version: version.unwrap_or(0) };
    if version.is_some() {
        backend.header.next = &mut version_desc.header;
    }
    let mut create = CreateUpscale {
        header: Header { kind: ffx::CREATE_UPSCALE, next: &mut backend.header },
        flags: title.flags,
        max_render: title.max_render,
        max_upscale: title.max_upscale,
        message: Some(message as Message),
    };
    let mut context: ffx::Context = std::ptr::null_mut();
    // (What the context takes of the card is in no pool of the account:
    // the system's figures around its making say it.)
    let memory = |when| {
        if let Some(host) = crate::host::host() {
            host.log_video_memory(when);
        }
    };
    memory("right before the FSR context is made");
    // SAFETY: the runtime's call with a chain of our descriptions, alive
    // for the call.
    let result = unsafe { (api.create)(&mut context, &mut create.header, std::ptr::null()) };
    memory("right after the FSR context is made");
    if result != ffx::OK || context.is_null() {
        return refused("the runtime refused it", result);
    }
    CREATED.fetch_add(1, Relaxed);
    let running = ffx::provider(&mut context);
    tracing::info!(
        flags = format_args!("{:#x}", title.flags),
        max_render = format_args!("{}x{}", title.max_render[0], title.max_render[1]),
        max_upscale = format_args!("{}x{}", title.max_upscale[0], title.max_upscale[1]),
        headers = version.map_or("none".to_owned(), |v| format!("{}.{}.{}", v >> 22, (v >> 12) & 0x3FF, v & 0xFFF)),
        runs = running.as_deref().unwrap_or("?"),
        "FSR: the title's upscaler context made"
    );
    *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = running.clone();
    // FSR 4: its INT8 pipelines are made at the first dispatch, which the
    // NVIDIA driver compiled for 30-40 s in the title's frame (16/12, the
    // runtime called from the render thread, the picture still). Made now,
    // in the menu, on a thread of ours, with the compiling bar shown.
    if running.as_deref().is_some_and(|r| r.starts_with('4')) {
        let (flags, render, upscale) = (title.flags, title.max_render, title.max_upscale);
        let chain_version = version;
        let _ = std::thread::Builder::new().name("larp-fsr4-warm".into()).spawn(move || warm(flags, render, upscale, chain_version, &[render]));
    }
    let upscaler = Upscaler { handle: context, gap: false };
    (Context { runtime: Some(Arc::new(Runtime { context: Mutex::new(upscaler) })) }, ffx::OK)
}

/// One dispatch of a context of our own at the title's largest sizes, on
/// textures and a queue of our own, so the runtime makes its pipelines here
/// and not in the title's frame. Each size and quality is warmed once a run.
fn warm(flags: u32, render: [u32; 2], upscale: [u32; 2], version: Option<u32>, renders: &[[u32; 2]]) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
    static DONE: Mutex<Vec<([u32; 2], [u32; 2])>> = Mutex::new(Vec::new());
    {
        let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
        if done.iter().any(|&(r, u)| r[0] >= render[0] && r[1] >= render[1] && u == upscale) {
            tracing::info!("FSR 4: warm-up already done for these sizes");
            return;
        }
        done.push((render, upscale));
    }
    let started = std::time::Instant::now();
    tracing::info!(
        flags = format_args!("{flags:#x}"),
        render = format_args!("{}x{}", render[0], render[1]),
        upscale = format_args!("{}x{}", upscale[0], upscale[1]),
        dispatches = renders.len(),
        "FSR 4: warm-up start"
    );
    let (Some(api), Some(host), Some(mut backend)) = (ffx::api(), crate::host::host(), ffx::backend()) else { return };
    let device = &host.device;
    let texture = |w: u32, h: u32, format: DXGI_FORMAT, uav: bool| -> Option<ID3D12Resource> {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(w.max(1)),
            Height: h.max(1),
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let state = if uav { D3D12_RESOURCE_STATE_UNORDERED_ACCESS } else { D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE };
        let mut out = None;
        // SAFETY: plain creation with valid descriptions.
        unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut out) }.ok()?;
        out
    };
    let made = (|| {
        let color = texture(render[0], render[1], DXGI_FORMAT_R16G16B16A16_FLOAT, false)?;
        let depth = texture(render[0], render[1], DXGI_FORMAT_R32_FLOAT, false)?;
        let vectors = texture(render[0], render[1], DXGI_FORMAT_R16G16_FLOAT, false)?;
        let output = texture(upscale[0], upscale[1], DXGI_FORMAT_R16G16B16A16_FLOAT, true)?;
        Some((color, depth, vectors, output))
    })();
    let Some((color, depth, vectors, output)) = made else {
        tracing::warn!("FSR 4: warm-up skipped, its textures could not be made");
        return;
    };
    let mut version_desc = UpscaleVersion { header: Header::new(ffx::CREATE_UPSCALE_VERSION), version: version.unwrap_or(0) };
    if version.is_some() {
        backend.header.next = &mut version_desc.header;
    }
    let mut create = CreateUpscale {
        header: Header { kind: ffx::CREATE_UPSCALE, next: &mut backend.header },
        flags,
        max_render: render,
        max_upscale: upscale,
        message: None,
    };
    let mut context: ffx::Context = std::ptr::null_mut();
    // SAFETY: the runtime's call with a chain of our descriptions, alive for the call.
    if unsafe { (api.create)(&mut context, &mut create.header, std::ptr::null()) } != ffx::OK || context.is_null() {
        tracing::warn!("FSR 4: warm-up skipped, the runtime made no context");
        return;
    }
    // SAFETY: plain D3D12 calls on the host device with objects made here;
    // the dispatch records into our open list with our live textures, and
    // the context is destroyed only after the queue finished the list.
    unsafe {
        let mut run = || -> windows::core::Result<()> {
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })?;
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)?;
            let none = ffx::Resource::NONE;
            let mut result = ffx::OK;
            for &size in renders {
                let size = [size[0].clamp(1, render[0]), size[1].clamp(1, render[1])];
                let d = DispatchUpscale {
                    header: Header::new(ffx::DISPATCH_UPSCALE),
                    command_list: list.as_raw(),
                    resources: [
                        ffx::resource(&color, ffx::STATE_COMPUTE_READ),
                        ffx::resource(&depth, ffx::STATE_COMPUTE_READ),
                        ffx::resource(&vectors, ffx::STATE_COMPUTE_READ),
                        none,
                        none,
                        none,
                        ffx::resource(&output, ffx::STATE_UNORDERED_ACCESS),
                    ],
                    jitter: [0.0, 0.0],
                    vectors_scale: [size[0] as f32, size[1] as f32],
                    render: size,
                    upscale,
                    sharpen: 0,
                    sharpness: 0.0,
                    frame_ms: 16.6,
                    pre_exposure: 1.0,
                    reset: 1,
                    planes: [0.1, 10000.0],
                    fov: 1.0,
                    meters: 1.0,
                    flags: 0,
                };
                result = (api.dispatch)(&mut context, &d.header);
                if result != ffx::OK {
                    break;
                }
            }
            list.Close()?;
            if result == ffx::OK {
                queue.ExecuteCommandLists(&[Some(list.cast()?)]);
                let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
                let event = CreateEventW(None, false, false, None)?;
                queue.Signal(&fence, 1)?;
                fence.SetEventOnCompletion(1, event)?;
                WaitForSingleObject(event, INFINITE);
                let _ = CloseHandle(event);
            } else {
                tracing::warn!(result, "FSR 4: warm-up dispatch refused");
            }
            Ok(())
        };
        if let Err(e) = run() {
            tracing::warn!(error = %e, "FSR 4: warm-up failed");
        }
        (api.destroy)(&mut context, std::ptr::null());
    }
    tracing::info!(
        render = format_args!("{}x{}", render[0], render[1]),
        upscale = format_args!("{}x{}", upscale[0], upscale[1]),
        dispatches = renders.len(),
        ms = started.elapsed().as_millis() as u64,
        "FSR 4: warm-up end, shaders ready before play"
    );
}

/// `ffxQuery` on an FSR context: the jitter phase count, jitter offset and
/// memory queries passed to the runtime on its context, with no chain (each
/// is a header, plain values and out pointers into the title's memory).
/// None: not passed (no runtime context, or another query), for
/// [`crate::dlss::query`] to answer.
pub(crate) fn query(ctx: &Context, desc: *mut u8) -> Option<u32> {
    let runtime = ctx.runtime.as_ref()?;
    let api = ffx::api()?;
    // SAFETY: the title's description, its header first.
    let kind = unsafe { desc.cast::<Header>().read_unaligned() }.kind;
    let size = match kind {
        ffx::QUERY_UPSCALE_JITTER_PHASE_COUNT => 0x20,
        ffx::QUERY_UPSCALE_JITTER_OFFSET => 0x28,
        ffx::QUERY_UPSCALE_GPU_MEMORY => 0x18,
        _ => return None,
    };
    let mut copy = [0u64; 5];
    // SAFETY: the title's description of `size` bytes, into ours of 40.
    unsafe { std::ptr::copy_nonoverlapping(desc.cast_const(), copy.as_mut_ptr().cast::<u8>(), size) };
    copy[1] = 0;
    let mut context = runtime.context.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: the runtime's context and a description of the type it names.
    Some(unsafe { (api.query)(&mut context.handle, copy.as_mut_ptr().cast()) })
}

fn once_failed(what: &str, result: u32) {
    FAILED.fetch_add(1, Relaxed);
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::error!(
            what,
            result,
            "FSR: a call failed; the title's upscaled picture is not written (said once; counted)"
        );
    }
}

/// `ffxDispatch` on an FSR context: the title's description recorded by the
/// runtime into the title's host list where the dispatch stands, with the
/// host list and host resources in place of the title's (each described as
/// the host texture is, the runtime's views being made of it), and the
/// layer's sharpening ([`crate::sharpen`]; the title asks none).
pub(crate) fn dispatch(ctx: &Context, ctx_flags: u32, desc: *const u8, title_list: This) -> u32 {
    let _zone = larp_tracy::zone!("upscaler: FSR dispatch");
    // SAFETY: the title's description of this type.
    let title = unsafe { desc.cast::<DispatchUpscale>().read_unaligned() };
    let mut code = ffx::ERROR;
    let mut ran = false;
    crate::list::with_state(title_list, |list, state| {
        ran = true;
        // A refused context can still receive dispatches. Resolve the list
        // first so its miss is attached to the correct deferred recording.
        // Match frame generation's device-loss guard. Keep the miss on this
        // list and skip resource transitions as well as the SDK dispatch.
        let api = ffx::api().filter(|_| !ffx::device_removed());
        let (Some(api), Some(runtime)) = (api, ctx.runtime.as_ref()) else {
            if let Some(runtime) = &ctx.runtime {
                runtime.missed();
            }
            SKIPPED.fetch_add(1, Relaxed);
            crate::dlssfg::missed_upscale(Some(title_list));
            return;
        };
        let named = title.resources.map(|r| r.resource as This);
        // Each resource stated as the title states it, where that holds
        // the runtime's use; else moved for the dispatch (module comment).
        let needs = |i: usize| if i == OUTPUT { ffx::STATE_UNORDERED_ACCESS } else { ffx::STATE_COMPUTE_READ };
        let moved: Vec<(usize, u32, u32)> = (0..7)
            .filter(|&i| !named[i].is_null() && crate::resource::host_side(named[i]).is_some())
            .filter(|&i| title.resources[i].state & needs(i) == 0)
            .map(|i| (i, ffx::legacy_state(title.resources[i].state), ffx::legacy_state(needs(i))))
            .collect();
        for &(i, from, to) in &moved {
            crate::barriers::title_transition(list, named[i] as usize, u32::MAX, from, to);
        }
        let host: Vec<_> = (0..7)
            .map(|i| match i {
                OUTPUT => crate::dlss::output_resource(list, named[i]),
                _ => crate::dlss::input_resource(list, named[i]),
            })
            .collect();
        let missing: Vec<usize> = REQUIRED.into_iter().chain([OUTPUT]).filter(|&i| host[i].is_none()).collect();
        let mut result = None;
        if missing.is_empty() {
            let mut d = title;
            d.header.next = std::ptr::null_mut();
            d.command_list = list.list.as_raw();
            for (i, resource) in d.resources.iter_mut().enumerate() {
                let stated = if moved.iter().any(|m| m.0 == i) { needs(i) } else { title.resources[i].state };
                *resource = match host[i] {
                    Some(h) => ffx::resource(h, stated),
                    None => ffx::Resource::NONE,
                };
            }
            let sharpness = crate::sharpen::strength();
            d.sharpen = u8::from(sharpness > 0.0);
            d.sharpness = sharpness;
            let mut context = runtime.context.lock().unwrap_or_else(|e| e.into_inner());
            result = Some(context.record(title.reset != 0, |handle, reset| {
                d.reset = u8::from(reset);
                // SAFETY: the runtime's context, an open host list and live host resources.
                unsafe { (api.dispatch)(handle, &d.header) }
            }));
        } else {
            runtime.missed();
            SKIPPED.fetch_add(1, Relaxed);
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(
                    missing = ?missing,
                    "FSR: a dispatch recorded nothing; a resource the title named (by its place: colour 0, depth 1, \
                     motion vectors 2, output 6) has no host copy, and the output keeps what it had (said once; counted)"
                );
            }
        }
        for &(i, from, to) in &moved {
            crate::barriers::title_transition(list, named[i] as usize, u32::MAX, to, from);
        }
        let Some((result, reset)) = result else {
            crate::dlssfg::missed_upscale(Some(title_list));
            return;
        };
        // The runtime left the list in a state of its own.
        state.after_foreign(list);
        // The list's run needs the context: destroyed only after it.
        list.hold(Box::new(runtime.clone()));
        if result != ffx::OK {
            crate::dlssfg::missed_upscale(Some(title_list));
            once_failed("dispatching", result);
            return;
        }
        EVALUATED.fetch_add(1, Relaxed);
        code = ffx::OK;
        // The frame's depth, motion vectors and camera, for the frame
        // generated at its present.
        crate::dlssfg::dispatched(
            list,
            title_list,
            &crate::dlssfg::Dispatched {
                depth: named[1],
                vectors: named[2],
                render: title.render,
                upscale: title.upscale,
                vectors_scale: title.vectors_scale,
                jitter: title.jitter,
                reset,
                planes: title.planes,
                fov: title.fov,
                depth_inverted: ctx_flags & DEPTH_INVERTED != 0,
                vectors_jittered: ctx_flags & MV_JITTERED != 0,
                vectors_at_output: ctx_flags & DISPLAY_RESOLUTION_MV != 0,
            },
        );
    });
    if !ran {
        if let Some(runtime) = &ctx.runtime {
            runtime.missed();
        }
        crate::dlssfg::missed_upscale(None);
        SKIPPED.fetch_add(1, Relaxed);
    }
    code
}

/// The FSR part of the upscaler's report line (diagnostics builds).
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) -> String {
    let per = |v: &AtomicU64| v.swap(0, Relaxed) as f64 / frames;
    format!(
        "FSR {:.2} dispatched, {:.2} failed, {:.2} with nothing recorded (no host list, resource or context); since \
         the start {} contexts made, {} destroyed, {} refused",
        per(&EVALUATED),
        per(&FAILED),
        per(&SKIPPED),
        CREATED.load(Relaxed),
        DESTROYED.load(Relaxed),
        REFUSED.load(Relaxed),
    )
}

#[cfg(test)]
mod history_tests;
