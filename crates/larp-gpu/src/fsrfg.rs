//! AMD FSR frame generation: the second of [`crate::dlssfg`]'s two
//! generators, through AMD's runtime ([`crate::ffx`]), which runs the newest
//! version the card has (FSR 4's frame generation on the cards that have
//! it, else FSR 3.1's frame interpolation). It generates one frame to each
//! of the title's.
//!
//! It is driven by hand (`frame-interpolation-api.md`, "Dispatch frame
//! generation"): AMD's replacement swap chain is not made, since
//! [`crate::dlssfg`] shows and paces the pictures itself. The configuration
//! and the preparation name `FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY`
//! (the generation has no flags), which keeps the
//! context off the swap chain, as AMD's sample does where it has no
//! replacement swap chain (`fsrapirendermodule.cpp`).
//!
//! A frame of the title's is given to it by three calls, in the order FSR 4
//! requires (`frame-interpolation-ml.md`, "Call order"), all recorded at the
//! title's present on [`crate::dlssfg`]'s list, on the graphics queue
//! (no asynchronous work): the configuration; the preparation, with the
//! frame's depth, motion vectors, jitter and camera, as the title gives
//! them to its own FidelityFX upscaler; and the generation, with the
//! title's picture in and the frame before it out. The three name one
//! frame number, one more than the last frame's: any other step, or a
//! reset, starts the generation anew.
//!
//! The context is not thread-safe (`frame-interpolation-api.md`, "Thread
//! safety"): it is made, used and destroyed under [`crate::dlssfg`]'s lock
//! of its presenting side.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12GraphicsCommandList, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::{DXGI_SWAP_CHAIN_DESC1, IDXGIFactory2, IDXGISwapChain3, IDXGISwapChain4};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
};
use windows::core::Interface;

use crate::ffx::{self, Header, OK, Resource};

/// `FfxApiCreateContextFramegenerationFlags`.
const MOTION_VECTORS_AT_OUTPUT: u32 = 1 << 1;
const MOTION_VECTORS_JITTERED: u32 = 1 << 2;
const DEPTH_INVERTED: u32 = 1 << 3;
const HIGH_DYNAMIC_RANGE: u32 = 1 << 5;

/// `FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY`.
const NO_SWAP_CHAIN: u32 = 1 << 3;

/// `FFX_FRAMEGENERATION_VERSION`: the headers these descriptions are from
/// (4.0.2).
const HEADERS_VERSION: u32 = (4 << 22) | 2;

/// `FfxApiBackbufferTransferFunction`.
const TRANSFER_SRGB: u32 = 0;
const TRANSFER_PQ: u32 = 1;
const TRANSFER_SCRGB: u32 = 2;

/// `ffxCreateContextDescFrameGeneration`.
#[repr(C)]
struct CreateDesc {
    header: Header,
    flags: u32,
    display: [u32; 2],
    max_render: [u32; 2],
    format: u32,
}

/// `ffxCreateContextDescFrameGenerationVersion`.
#[repr(C)]
struct CreateVersion {
    header: Header,
    version: u32,
}

/// `ffxConfigureDescFrameGeneration`.
#[repr(C)]
struct Configure {
    header: Header,
    swap_chain: *mut c_void,
    present_callback: *const c_void,
    present_callback_context: *mut c_void,
    generation_callback: *const c_void,
    generation_callback_context: *mut c_void,
    enabled: bool,
    allow_async: bool,
    hudless: Resource,
    flags: u32,
    only_generated: bool,
    rect: [i32; 4],
    frame: u64,
}

/// `ffxDispatchDescFrameGenerationPrepareV2`.
#[repr(C)]
struct Prepare {
    header: Header,
    frame: u64,
    flags: u32,
    list: *mut c_void,
    render: [u32; 2],
    jitter: [f32; 2],
    vectors_scale: [f32; 2],
    frame_ms: f32,
    reset: bool,
    near: f32,
    far: f32,
    fov: f32,
    meters: f32,
    depth: Resource,
    vectors: Resource,
    position: [f32; 3],
    up: [f32; 3],
    right: [f32; 3],
    forward: [f32; 3],
}

/// `ffxDispatchDescFrameGenerationPrepareCameraInfo`, chained to the first
/// preparation description (FSR 3.1.4 and on).
#[repr(C)]
struct CameraInfo {
    header: Header,
    position: [f32; 3],
    up: [f32; 3],
    right: [f32; 3],
    forward: [f32; 3],
}

/// Our own frame generation build (TodoVice 67, SDK 2.0, 3.1.5) knows only the
/// first preparation description: the second (`_V2`, 3.1.6) came back as an
/// unknown type, FidelityFX 6, and frame generation turned itself off (16/12).
fn our_build() -> bool {
    static OURS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OURS.get_or_init(|| {
        std::env::var("LARP_FSR_PATH").ok().is_some_and(|d| {
            std::path::Path::new(d.trim_end_matches(['\\', '/'])).join("TODOVICE-MFG.txt").exists()
        })
    })
}

/// `ffxDispatchDescFrameGeneration`.
#[repr(C)]
struct Generate {
    header: Header,
    list: *mut c_void,
    picture: Resource,
    outputs: [Resource; 4],
    count: u32,
    reset: bool,
    transfer: u32,
    luminance: [f32; 2],
    rect: [i32; 4],
    frame: u64,
}

/// `FfxApiEffectMemoryUsage` and `ffxQueryDescFrameGenerationGetGPUMemoryUsage`.
#[repr(C)]
#[derive(Default)]
struct MemoryUsage {
    total: u64,
    aliasable: u64,
}

#[repr(C)]
struct MemoryQuery {
    header: Header,
    usage: *mut MemoryUsage,
}

// The headers' layouts on x64.
const _: () = {
    assert!(std::mem::size_of::<Resource>() == 48);
    assert!(std::mem::size_of::<CreateDesc>() == 40);
    assert!(std::mem::size_of::<Configure>() == 144);
    assert!(std::mem::size_of::<Prepare>() == 232);
    assert!(std::mem::size_of::<Generate>() == 312);
};

/// The context's creation flags for these inputs and pictures; a context
/// is made again when they change.
pub(crate) fn flags(depth_inverted: bool, vectors_jittered: bool, vectors_at_output: bool, picture: DXGI_FORMAT) -> u32 {
    let mut flags = 0;
    for (on, flag) in [
        (depth_inverted, DEPTH_INVERTED),
        (vectors_jittered, MOTION_VECTORS_JITTERED),
        (vectors_at_output, MOTION_VECTORS_AT_OUTPUT),
        (hdr(picture), HIGH_DYNAMIC_RANGE),
    ] {
        if on {
            flags |= flag;
        }
    }
    flags
}

/// The swap chain's colour space is left at DXGI's default, which for a
/// half-float picture is linear scRGB: the one picture format of ours that
/// is high dynamic range.
fn hdr(picture: DXGI_FORMAT) -> bool {
    picture == DXGI_FORMAT_R16G16B16A16_FLOAT
        || (picture == DXGI_FORMAT_R10G10B10A2_UNORM && crate::hdr::hdr_active())
}

fn transfer_and_luminance(picture: DXGI_FORMAT) -> (u32, [f32; 2]) {
    if picture == DXGI_FORMAT_R10G10B10A2_UNORM && crate::hdr::hdr_active() {
        (TRANSFER_PQ, [0.0, 10000.0])
    } else if picture == DXGI_FORMAT_R16G16B16A16_FLOAT {
        (TRANSFER_SCRGB, [0.0, 80.0])
    } else {
        (TRANSFER_SRGB, [0.0, 0.0])
    }
}

/// Why a context for pictures of `size` in the runtime's surface format
/// `format`, from inputs of `render` at most, is not asked of the runtime,
/// if it is not: a size of nothing, inputs larger than the pictures or a
/// format the runtime has no name for (0). What it would make of such a
/// description it does not always return as an error.
fn unfit_context(size: [u32; 2], render: [u32; 2], format: u32) -> Option<String> {
    let [w, h] = size;
    let [rw, rh] = render;
    if w == 0 || h == 0 || rw == 0 || rh == 0 {
        return Some(format!("a size of nothing (pictures {w}x{h}, inputs {rw}x{rh})"));
    }
    if rw > w || rh > h {
        return Some(format!("inputs of {rw}x{rh}, larger than the pictures of {w}x{h}"));
    }
    if format == 0 {
        return Some("a picture format the runtime has no name for".to_owned());
    }
    None
}

/// Why a frame is not given to a context made for pictures of `size` and
/// inputs of `max_render` at most, if it is not: its pictures and inputs
/// are not of the sizes the context was made for, or its depth or motion
/// vector texture is smaller than the part of it the frame uses (the
/// runtime would read outside it).
fn unfit_frame(
    size: [u32; 2],
    max_render: [u32; 2],
    frame: [u32; 2],
    render: [u32; 2],
    depth: [u32; 2],
    vectors: [u32; 2],
    picture: [u32; 2],
    output: [u32; 2],
) -> Option<String> {
    let fits = |inner: [u32; 2], outer: [u32; 2]| inner[0] <= outer[0] && inner[1] <= outer[1];
    let text = |s: [u32; 2]| format!("{}x{}", s[0], s[1]);
    if frame != size || picture != size || output != size {
        return Some(format!(
            "pictures of {} (ours {} and {}) given to a context made for {}",
            text(frame),
            text(picture),
            text(output),
            text(size)
        ));
    }
    if render[0] == 0 || render[1] == 0 || !fits(render, max_render) {
        return Some(format!("inputs of {} given to a context made for {} at most", text(render), text(max_render)));
    }
    if !fits(render, depth) || !fits(render, vectors) {
        return Some(format!(
            "inputs of {} in a depth texture of {} and a motion vector texture of {}",
            text(render),
            text(depth),
            text(vectors)
        ));
    }
    None
}

/// The width and height of a texture.
fn dims(texture: &ID3D12Resource) -> [u32; 2] {
    // SAFETY: a live resource.
    let desc = unsafe { texture.GetDesc() };
    [u32::try_from(desc.Width).unwrap_or(u32::MAX), desc.Height]
}

/// A frame generation context of the runtime's.
pub(crate) struct Context {
    handle: ffx::Context,
    /// The pictures' size and the largest inputs it was made for.
    size: [u32; 2],
    max_render: [u32; 2],
    /// The number of the next frame given to it.
    next: AtomicU64,
    /// The version the runtime runs for it, as it names it.
    pub(crate) provider: String,
    /// The card memory it took, in bytes (0: not said).
    pub(crate) memory: u64,
    /// TodoVice 67 (`LARP_TV_FSR_SWAPCHAIN=1`): AMD's frame generation swap
    /// chain this context was last configured with (0: none). It is
    /// configured off on that swap chain before it is destroyed.
    linked: AtomicU64,
    /// Configured off on that swap chain for a frame presented as it is.
    paused: AtomicBool,
    /// A reference on that swap chain, so it outlives the configuring off
    /// in [`Drop`] (the presenting side lets its own go first).
    keep: Mutex<Option<windows::core::IUnknown>>,
}

// SAFETY: the runtime's handle, used under [`crate::dlssfg`]'s lock.
unsafe impl Send for Context {}
// SAFETY: as above.
unsafe impl Sync for Context {}

impl Drop for Context {
    fn drop(&mut self) {
        let Some(api) = ffx::api() else { return };
        // TodoVice 67: AMD's swap chain calls the context while it presents:
        // off there first, and its presents in the air waited for.
        let linked = self.linked.load(Relaxed);
        if linked != 0 {
            unlink(self.handle, linked as *mut c_void);
        }
        // Every list of ours that named the context has run (as for NGX's
        // feature, `crate::dlssfg`). The SDK's shutdown configures the
        // context off first to flush its replacement swap chain's work,
        // which there is none of here.
        // SAFETY: a context the runtime made.
        let result = unsafe { (api.destroy)(&mut self.handle, std::ptr::null()) };
        if result != OK {
            tracing::warn!(result, "FSR frame generation: the context could not be destroyed");
        }
    }
}

/// What one generation is given.
pub(crate) struct Frame<'a> {
    /// The swap chain the pictures are shown on.
    pub swap_chain: *mut c_void,
    /// Our copies of the frame's depth and motion vectors, in the state of
    /// a shader's read outside the pixel stage.
    pub depth: &'a ID3D12Resource,
    pub vectors: &'a ID3D12Resource,
    /// The title's picture, in the same state; and the generated one's
    /// texture, in the state of unordered access. Each is left as it was.
    pub picture: &'a ID3D12Resource,
    /// TodoVice 67: the picture before the title's HUD, of the picture's
    /// size and format, in the state of a shader's read outside the pixel
    /// stage, if there is one (`crate::dlssfg`'s composite copy).
    pub hudless: Option<&'a ID3D12Resource>,
    /// One target for each frame to generate, earliest first (1 to 4; 2 or
    /// more only with TodoVice 67's own build of AMD's runtime).
    pub outputs: &'a [ID3D12Resource],
    pub size: [u32; 2],
    pub format: DXGI_FORMAT,
    pub render: [u32; 2],
    /// As the title gives them to its upscaler: jitter in render pixels,
    /// the motion vectors' scale to pixels, the two plane distances in its
    /// order and the vertical field of view in radians.
    pub jitter: [f32; 2],
    pub vectors_scale: [f32; 2],
    pub planes: [f32; 2],
    pub fov: f32,
    pub frame_ms: f32,
    pub reset: bool,
    /// The camera in the world: its position and its unit axes.
    pub position: [f32; 3],
    pub up: [f32; 3],
    pub right: [f32; 3],
    pub forward: [f32; 3],
}

impl Context {
    /// A context for pictures of `size` and `format`, from inputs of
    /// `render` at most, with creation `flags` ([`flags`]).
    pub(crate) fn make(size: [u32; 2], format: DXGI_FORMAT, render: [u32; 2], flags: u32) -> Result<Context, String> {
        let api = ffx::api().ok_or("no FidelityFX runtime")?;
        if ffx::device_removed() {
            return Err("the host device is removed".to_owned());
        }
        if let Some(why) = unfit_context(size, render, ffx::surface_format(format)) {
            return Err(format!("the context is not asked for: {why}"));
        }
        let mut backend = ffx::backend().ok_or("no host device")?;
        let mut version =
            CreateVersion { header: Header { kind: ffx::CREATE_FRAMEGENERATION_VERSION, next: &mut backend.header }, version: HEADERS_VERSION };
        let mut desc = CreateDesc {
            header: Header { kind: ffx::CREATE_FRAMEGENERATION, next: &mut version.header },
            flags,
            display: size,
            max_render: render,
            format: ffx::surface_format(format),
        };
        let mut handle: ffx::Context = std::ptr::null_mut();
        // SAFETY: a chain of descriptions that live until the call returns;
        // no allocation callbacks.
        let result = unsafe { (api.create)(&mut handle, &mut desc.header, std::ptr::null()) };
        if result != OK || handle.is_null() {
            return Err(format!("the context could not be made (FidelityFX {result})"));
        }
        let provider = ffx::provider(&mut handle).unwrap_or_else(|| "?".to_owned());
        let mut usage = MemoryUsage::default();
        let mut query = MemoryQuery { header: Header::new(ffx::QUERY_FRAMEGENERATION_GPU_MEMORY_USAGE), usage: &mut usage };
        // SAFETY: a context the runtime made; it writes the usage.
        let memory = if unsafe { (api.query)(&mut handle, &mut query.header) } == OK { usage.total } else { 0 };
        Ok(Context { handle, size, max_render: render, next: AtomicU64::new(0), provider, memory, linked: AtomicU64::new(0), paused: AtomicBool::new(false), keep: Mutex::new(None) })
    }

    /// Records the generation of the frame before `f`'s picture on `list`;
    /// Err: the call that failed and its code.
    pub(crate) fn generate(&self, list: &ID3D12GraphicsCommandList, f: &Frame) -> Result<(), String> {
        self.evaluate(list, f, false)
    }

    /// TodoVice 67 (`LARP_TV_FSR_SWAPCHAIN=1`): with AMD's frame generation
    /// swap chain ([`swap_chain`]) as `f.swap_chain`: only the configuration
    /// (the swap chain and our generation callback named) and the
    /// preparation are recorded on `list`; the generation itself is
    /// dispatched by AMD's swap chain at the next Present, on its own list,
    /// from the back buffer presented, and it shows and paces the pictures.
    pub(crate) fn prepare_for_swap_chain(&self, list: &ID3D12GraphicsCommandList, f: &Frame) -> Result<(), String> {
        self.evaluate(list, f, true)
    }

    fn evaluate(&self, list: &ID3D12GraphicsCommandList, f: &Frame, amd_swap_chain: bool) -> Result<(), String> {
        if !amd_swap_chain && f.outputs.is_empty() {
            return Err("no target for a generated frame".to_owned());
        }
        let api = ffx::api().ok_or("no FidelityFX runtime")?;
        if ffx::device_removed() {
            return Err("the host device is removed".to_owned());
        }
        let unfit = unfit_frame(
            self.size,
            self.max_render,
            f.size,
            f.render,
            dims(f.depth),
            dims(f.vectors),
            dims(f.picture),
            // With AMD's swap chain there are no targets of ours.
            f.outputs.first().map_or(f.size, dims),
        );
        if let Some(why) = unfit {
            return Err(format!("the frame is not given to the context: {why}"));
        }
        let frame = self.next.fetch_add(1, Relaxed);
        let rect = [0, 0, f.size[0] as i32, f.size[1] as i32];
        let mut handle = self.handle;
        // TodoVice 67: with AMD's swap chain, its generation goes through
        // our callback (as AMD's sample: `ffxDispatch` on the context) and
        // the context is told of the swap chain (no NO_SWAPCHAIN flag).
        let (generation_callback, generation_callback_context, flags) = if amd_swap_chain {
            (dispatch_callback as *const c_void, self.handle, 0)
        } else {
            (std::ptr::null(), std::ptr::null_mut(), NO_SWAP_CHAIN)
        };
        let configure = Configure {
            header: Header::new(ffx::CONFIGURE_FRAMEGENERATION),
            swap_chain: f.swap_chain,
            present_callback: std::ptr::null(),
            present_callback_context: std::ptr::null_mut(),
            generation_callback,
            generation_callback_context,
            enabled: true,
            allow_async: false,
            hudless: f.hudless.map_or(Resource::NONE, |h| ffx::resource(h, ffx::STATE_COMPUTE_READ)),
            flags,
            only_generated: false,
            rect,
            frame,
        };
        // SAFETY: a context the runtime made and a description that lives
        // until the call returns.
        let result = unsafe { (api.configure)(&mut handle, &configure.header) };
        if result != OK {
            return Err(format!("configuring returned FidelityFX {result}"));
        }
        if amd_swap_chain {
            if self.linked.swap(f.swap_chain as u64, Relaxed) != f.swap_chain as u64 {
                // SAFETY: the presenting side's live swap chain; a reference of our own.
                let held = unsafe { windows::core::IUnknown::from_raw_borrowed(&f.swap_chain) }.cloned();
                *self.keep.lock().unwrap_or_else(|e| e.into_inner()) = held;
            }
            self.paused.store(false, Relaxed);
        }
        let mut camera = CameraInfo {
            header: Header::new(ffx::DISPATCH_FRAMEGENERATION_PREPARE_CAMERAINFO),
            position: f.position,
            up: f.up,
            right: f.right,
            forward: f.forward,
        };
        let mut prepare = Prepare {
            header: Header::new(ffx::DISPATCH_FRAMEGENERATION_PREPARE_V2),
            frame,
            flags,
            list: list.as_raw(),
            render: f.render,
            jitter: f.jitter,
            vectors_scale: f.vectors_scale.map(|v| if v == 0.0 { 1.0 } else { v }),
            frame_ms: f.frame_ms,
            reset: f.reset,
            near: f.planes[0],
            far: f.planes[1],
            fov: f.fov,
            // As AMD's sample: the runtime's own unit.
            meters: 0.0,
            depth: ffx::resource(f.depth, ffx::STATE_COMPUTE_READ),
            vectors: ffx::resource(f.vectors, ffx::STATE_COMPUTE_READ),
            position: f.position,
            up: f.up,
            right: f.right,
            forward: f.forward,
        };
        if our_build() {
            // The first description, its leading fields the same as the
            // second's; the camera goes in the chained one.
            prepare.header = Header::new(ffx::DISPATCH_FRAMEGENERATION_PREPARE);
            prepare.header.next = std::ptr::addr_of_mut!(camera.header);
        }
        // SAFETY: as above; an open list of ours and live textures; `camera`
        // lives until the call returns.
        let result = unsafe { (api.dispatch)(&mut handle, &prepare.header) };
        if result != OK {
            return Err(format!("the preparation returned FidelityFX {result}"));
        }
        if amd_swap_chain {
            // AMD's swap chain generates at the Present that follows.
            return Ok(());
        }
        let mut outputs = [Resource::NONE; 4];
        let count = f.outputs.len().clamp(1, 4);
        for (slot, target) in outputs.iter_mut().zip(f.outputs.iter().take(count)) {
            *slot = ffx::resource(target, ffx::STATE_UNORDERED_ACCESS);
        }
        let (transfer, luminance) = transfer_and_luminance(f.format);
        let generate = Generate {
            header: Header::new(ffx::DISPATCH_FRAMEGENERATION),
            list: list.as_raw(),
            picture: ffx::resource(f.picture, ffx::STATE_COMPUTE_READ),
            outputs,
            count: count as u32,
            reset: f.reset,
            transfer,
            luminance,
            rect,
            frame,
        };
        // SAFETY: as above.
        let result = unsafe { (api.dispatch)(&mut handle, &generate.header) };
        if result != OK {
            return Err(format!("the generation returned FidelityFX {result}"));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// TodoVice 67: AMD's frame generation swap chain (`LARP_TV_FSR_SWAPCHAIN=1`).
//
// As in the Demon's Souls port (`fsr3-fg.cpp`, Vulkan), FidelityFX's own
// frame interpolation swap chain presents and paces the title's frame and
// the generated one, instead of our pacer thread on our own swap chain.
// Layouts from FidelityFX-SDK `ffx_api_framegeneration_dx12.h` (x64).

/// `FFX_API_CREATE_CONTEXT_DESC_TYPE_FRAMEGENERATIONSWAPCHAIN_FOR_HWND_DX12`:
/// backend DX12 (0), effect `FRAMEGENERATIONSWAPCHAIN` (0x0003_0000), 0x06.
const CREATE_FGSWAPCHAIN_FOR_HWND_DX12: u64 = 0x0003_0006;
/// `FFX_API_DISPATCH_DESC_TYPE_FRAMEGENERATIONSWAPCHAIN_WAIT_FOR_PRESENTS_DX12`.
const DISPATCH_FGSWAPCHAIN_WAIT_FOR_PRESENTS_DX12: u64 = 0x0003_0007;
/// `FFX_API_CONFIGURE_DESC_TYPE_FRAMEGENERATIONSWAPCHAIN_KEYVALUE_DX12`.
const CONFIGURE_FGSWAPCHAIN_KEYVALUE_DX12: u64 = 0x0003_0008;
/// `FFX_API_CONFIGURE_FG_SWAPCHAIN_KEY_FRAMEPACINGTUNING`.
const FG_SWAPCHAIN_KEY_FRAMEPACINGTUNING: u64 = 2;

/// `ffxConfigureDescFrameGenerationSwapChainKeyValueDX12`.
#[repr(C)]
struct SwapChainKeyValue {
    header: Header,
    key: u64,
    u64: u64,
    ptr: *mut c_void,
}

const _: () = assert!(std::mem::size_of::<SwapChainKeyValue>() == 40);

/// `FfxApiSwapchainFramePacingTuning` (`ffx_framegeneration_api_types.h`):
/// the only pacing knobs AMD's swap chain has; no floor of its own.
#[repr(C)]
struct FramePacingTuning {
    safety_margin_ms: f32,
    variance_factor: f32,
    allow_hybrid_spin: bool,
    hybrid_spin_time: u32,
    allow_wait_for_single_object_on_fence: bool,
}

const _: () = assert!(std::mem::size_of::<FramePacingTuning>() == 20);

/// `ffxCreateContextDescFrameGenerationSwapChainForHwndDX12`.
#[repr(C)]
struct SwapChainForHwnd {
    header: Header,
    swap_chain: *mut *mut c_void,
    hwnd: *mut c_void,
    desc: *const DXGI_SWAP_CHAIN_DESC1,
    fullscreen: *const c_void,
    factory: *mut c_void,
    queue: *mut c_void,
}

const _: () = assert!(std::mem::size_of::<SwapChainForHwnd>() == 64);

/// The swap chain's context and the swap chain (raw, for identity).
struct AmdSwapChain {
    context: ffx::Context,
    swap_chain: usize,
}

// SAFETY: the runtime's handle, used under [`AMD_SWAP_CHAIN`]'s lock.
unsafe impl Send for AmdSwapChain {}

static AMD_SWAP_CHAIN: Mutex<Option<AmdSwapChain>> = Mutex::new(None);
static AMD_ON: AtomicBool = AtomicBool::new(false);

/// Whether AMD's swap chain is made: on by default when the generator
/// chosen is FSR's (`LARP_TV_FSR_SWAPCHAIN=0` turns it off,
/// `LARP_TV_FSR_SWAPCHAIN=1` makes it whatever the generator).
pub(crate) fn swap_chain_asked() -> bool {
    static ASKED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    let env = *ASKED.get_or_init(|| {
        std::env::var("LARP_TV_FSR_SWAPCHAIN").ok().and_then(|v| match v.trim().to_ascii_lowercase().as_str() {
            "0" | "off" | "false" => Some(false),
            "1" | "on" | "true" => Some(true),
            _ => None,
        })
    });
    // TodoVice 67 (16/12): con la copia sin HUD tomada antes de Scaleform, vuelve el presentador de AMD
    // (como Demon's Souls) por defecto con FSR; =0 → camino de VODKA con el ritmo de AMD.
    // 17/12: el swap chain de AMD no llegaba a recibir fotogramas (0 en cada informe); por defecto el
    // camino de VODKA, que sí genera, con la copia sin HUD antes de Scaleform y el ritmo de AMD.
    // 17/12 (TV_UICAPA): el único FG suave fue este (DXGI mediana 12,5 ms); vuelve por defecto con
    // FSR, ahora con el HUD de la capa propia (`crate::tv_uicapa`) registrado como capa de AMD.
    env.unwrap_or_else(crate::dlssfg::fsr_chosen)
}

/// Whether the swap chain the title presents on is AMD's.
pub(crate) fn amd_swap_chain_on() -> bool {
    AMD_ON.load(Relaxed)
}

/// Whether `swap_chain` is AMD's frame generation swap chain.
pub(crate) fn is_amd_swap_chain(swap_chain: &IDXGISwapChain3) -> bool {
    let guard = AMD_SWAP_CHAIN.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_ref().is_some_and(|s| s.swap_chain == swap_chain.as_raw() as usize)
}

/// AMD's frame generation swap chain for `hwnd` (made through the system
/// DXGI `factory`, not Streamline's proxy), presenting on `queue`; None
/// (the caller makes its own) unless `LARP_TV_FSR_SWAPCHAIN=1` and the
/// runtime makes one.
pub(crate) fn swap_chain(
    factory: &IDXGIFactory2,
    queue: &ID3D12CommandQueue,
    hwnd: HWND,
    desc: &DXGI_SWAP_CHAIN_DESC1,
) -> Option<IDXGISwapChain3> {
    if !swap_chain_asked() {
        return None;
    }
    if let Err(why) = ffx::prepare() {
        tracing::warn!("FSR FG: AMD swap chain not made ({why}); our own swap chain and pacer");
        return None;
    }
    let api = ffx::api()?;
    let mut previous = AMD_SWAP_CHAIN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = previous.take() {
        // A swap chain made again (another window): the old one's context first.
        let mut context = old.context;
        // SAFETY: a context the runtime made.
        unsafe { (api.destroy)(&mut context, std::ptr::null()) };
        AMD_ON.store(false, Relaxed);
    }
    let mut out: *mut c_void = std::ptr::null_mut();
    let mut create = SwapChainForHwnd {
        header: Header::new(CREATE_FGSWAPCHAIN_FOR_HWND_DX12),
        swap_chain: &mut out,
        hwnd: hwnd.0,
        desc,
        fullscreen: std::ptr::null(),
        factory: factory.as_raw(),
        queue: queue.as_raw(),
    };
    let mut context: ffx::Context = std::ptr::null_mut();
    // SAFETY: a description that lives until the call returns; the runtime
    // writes an owned `IDXGISwapChain4` into `out`.
    let result = unsafe { (api.create)(&mut context, &mut create.header, std::ptr::null()) };
    if result != OK || out.is_null() || context.is_null() {
        tracing::warn!(result, "FSR FG: AMD swap chain not made; our own swap chain and pacer");
        if !context.is_null() {
            // SAFETY: as above.
            unsafe { (api.destroy)(&mut context, std::ptr::null()) };
        }
        return None;
    }
    // SAFETY: the runtime's reference, now ours.
    let made = unsafe { IDXGISwapChain4::from_raw(out) };
    let Ok(made) = made.cast::<IDXGISwapChain3>() else {
        // SAFETY: as above (the swap chain went with `made`).
        unsafe { (api.destroy)(&mut context, std::ptr::null()) };
        return None;
    };
    let tuned = tune_pacing(context);
    *previous = Some(AmdSwapChain { context, swap_chain: made.as_raw() as usize });
    AMD_ON.store(true, Relaxed);
    tracing::info!(
        width = desc.Width,
        height = desc.Height,
        format = desc.Format.0,
        buffers = desc.BufferCount,
        refresh_hz = refresh_hz(),
        pacing_tuning = tuned,
        "FSR FG: AMD swapchain on (FidelityFX frame interpolation swap chain presents and paces FSR frame \
         generation; our pacer is bypassed for FSR; on by default with FSR, LARP_TV_FSR_SWAPCHAIN=0 off)"
    );
    Some(made)
}

/// AMD's pacing tuned on the swap chain's context: 0.1 ms safety margin
/// and 0.1 variance (AMD's defaults), hybrid spin on (sleeps, then spins
/// the last 2 timer periods), fences waited by spinning (exact). Whether
/// the runtime took it.
fn tune_pacing(context: ffx::Context) -> bool {
    let Some(api) = ffx::api() else { return false };
    let mut tuning = FramePacingTuning {
        safety_margin_ms: 0.1,
        variance_factor: 0.1,
        allow_hybrid_spin: true,
        hybrid_spin_time: 2,
        allow_wait_for_single_object_on_fence: false,
    };
    let desc = SwapChainKeyValue {
        header: Header::new(CONFIGURE_FGSWAPCHAIN_KEYVALUE_DX12),
        key: FG_SWAPCHAIN_KEY_FRAMEPACINGTUNING,
        u64: 0,
        ptr: (&raw mut tuning).cast(),
    };
    let mut context = context;
    // SAFETY: the swap chain's context; descriptions that live until the call
    // returns (the runtime copies the values).
    let result = unsafe { (api.configure)(&mut context, &desc.header) };
    if result != OK {
        tracing::warn!(result, "FSR FG: AMD swap chain: frame pacing tuning not taken");
    }
    result == OK
}

/// The primary display's refresh rate (Hz); 60 where it is not known.
pub(crate) fn refresh_hz() -> u32 {
    use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
    let mut mode = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: the current mode of the primary display into a sized struct.
    let ok = unsafe { EnumDisplaySettingsW(windows::core::PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut mode) }.as_bool();
    if ok && mode.dmDisplayFrequency > 1 { mode.dmDisplayFrequency } else { 60 }
}

/// TodoVice 67: the pacing floor on AMD's swap chain (as in the Demon's
/// Souls port: no two pictures closer than one refresh). AMD's swap chain
/// shows two pictures for each of the title's presents and has no floor of
/// its own, so the title's presents to it are held at least two refresh
/// periods apart (8.3 ms at 240 Hz: 240 pictures a second at most). Sleeps
/// to 1 ms before, then spins. Called right before the present.
pub(crate) fn amd_floor() {
    use std::time::{Duration, Instant};
    static PERIOD_NS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let period = Duration::from_nanos(*PERIOD_NS.get_or_init(|| 1_000_000_000 / u64::from(refresh_hz())) * 2);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(at) = *last {
        let due = at + period;
        let now = Instant::now();
        if due > now {
            FLOOR_WAITS.fetch_add(1, Relaxed);
            let left = due - now;
            if left > Duration::from_millis(1) {
                std::thread::sleep(left - Duration::from_millis(1));
            }
            while Instant::now() < due {
                std::hint::spin_loop();
            }
        }
    }
    *last = Some(Instant::now());
}

/// Title presents the floor held back since the last report.
pub(crate) static FLOOR_WAITS: AtomicU64 = AtomicU64::new(0);

/// TodoVice 67: the pictures AMD's swap chain really showed, from DXGI's
/// frame statistics of the swap chain under it (`GetFrameStatistics` is
/// forwarded to the real one): the last sample (present count, QPC of its
/// vblank), the intervals in ms, and how many were exact (one present
/// between two samples; otherwise the time is split evenly).
static SHOWN: Mutex<(Option<(u32, i64)>, Vec<f32>, u64)> = Mutex::new((None, Vec::new(), 0));

/// Samples the swap chain's frame statistics (call before and after each present).
pub(crate) fn sample_shown(swap_chain: &IDXGISwapChain3) {
    use windows::Win32::Graphics::Dxgi::DXGI_FRAME_STATISTICS;
    static FREQ: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    let freq = *FREQ.get_or_init(|| {
        let mut f = 0i64;
        // SAFETY: a writable i64.
        let _ = unsafe { windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut f) };
        f.max(1)
    });
    let mut stats = DXGI_FRAME_STATISTICS::default();
    // SAFETY: a live swap chain and a writable struct.
    if unsafe { swap_chain.GetFrameStatistics(&mut stats) }.is_err() {
        return;
    }
    let mut s = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    let now = (stats.PresentCount, stats.SyncQPCTime);
    if let Some((count, qpc)) = s.0 {
        let n = now.0.wrapping_sub(count);
        let dt = now.1 - qpc;
        if n == 0 || dt <= 0 {
            return;
        }
        if n < 16 && s.1.len() < 100_000 {
            let ms = (dt as f64 * 1000.0 / freq as f64 / f64::from(n)) as f32;
            s.1.extend(std::iter::repeat_n(ms, n as usize));
            if n == 1 {
                s.2 += 1;
            }
        }
    }
    s.0 = Some(now);
}

/// The report's line of the pictures AMD's swap chain showed.
pub(crate) fn report_shown() {
    let (mut v, exact) = {
        let mut s = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
        let exact = std::mem::take(&mut s.2);
        (std::mem::take(&mut s.1), exact)
    };
    let held = FLOOR_WAITS.swap(0, Relaxed);
    if v.len() < 20 {
        tracing::info!("  FSR FG AMD swapchain shown: too few frame statistics ({}; GetFrameStatistics may be refused windowed)", v.len());
        return;
    }
    let changes: Vec<f32> = v.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
    v.sort_by(f32::total_cmp);
    let mut c = changes;
    c.sort_by(f32::total_cmp);
    let q = |v: &[f32], p: f32| v[((v.len() - 1) as f32 * p) as usize];
    tracing::info!(
        "  FSR FG AMD swapchain shown (DXGI frame statistics, real pictures): {} pictures, between them median {:.2} ms, \
         5% {:.2}, 95% {:.2}, 99% {:.2}, longest {:.2}; change from one to the next median {:.2} ms, 95% {:.2}, 99% {:.2}; \
         {} intervals exact, the rest split evenly between samples; floor held {} title presents ({} Hz)",
        v.len(), q(&v, 0.5), q(&v, 0.05), q(&v, 0.95), q(&v, 0.99), v[v.len() - 1],
        q(&c, 0.5), q(&c, 0.95), q(&c, 0.99), exact, held, refresh_hz()
    );
}

/// Waits for AMD's swap chain's presents in the air (bounded by the runtime).
pub(crate) fn wait_for_amd_presents() {
    let Some(api) = ffx::api() else { return };
    let guard = AMD_SWAP_CHAIN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = guard.as_ref() else { return };
    let mut context = s.context;
    let wait = Header::new(DISPATCH_FGSWAPCHAIN_WAIT_FOR_PRESENTS_DX12);
    // SAFETY: the swap chain's context and a description that lives until the call returns.
    let result = unsafe { (api.dispatch)(&mut context, &wait) };
    if result != OK {
        tracing::debug!(result, "FSR FG: AMD swap chain wait for presents");
    }
}

/// `FFX_API_CONFIGURE_DESC_TYPE_FRAMEGENERATIONSWAPCHAIN_REGISTERUIRESOURCE_DX12`.
const CONFIGURE_FGSWAPCHAIN_REGISTERUIRESOURCE_DX12: u64 = 0x0003_0002;
/// `FFX_FRAMEGENERATION_UI_COMPOSITION_FLAG_USE_PREMUL_ALPHA` and
/// `_ENABLE_INTERNAL_UI_DOUBLE_BUFFERING` (the swap chain copies the layer
/// at Present on the title's queue, so ours is written again next frame).
const UI_PREMUL_ALPHA: u32 = 1 << 0;
const UI_DOUBLE_BUFFERING: u32 = 1 << 1;

/// `ffxConfigureDescFrameGenerationSwapChainRegisterUiResourceDX12`.
#[repr(C)]
struct RegisterUi {
    header: Header,
    ui: Resource,
    flags: u32,
}

/// TodoVice 67: the HUD layer (`crate::hudlayer`) AMD's swap chain
/// composites over every picture it shows from the next Present on, in a
/// pixel or compute shader's read state; `None` takes it off. Said once
/// each way; false where the runtime refused.
pub(crate) fn register_ui(ui: Option<&ID3D12Resource>) -> bool {
    static REGISTERED: AtomicBool = AtomicBool::new(false);
    if ui.is_none() && !REGISTERED.load(Relaxed) {
        return true;
    }
    let Some(api) = ffx::api() else { return false };
    let guard = AMD_SWAP_CHAIN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = guard.as_ref() else { return false };
    let desc = RegisterUi {
        header: Header::new(CONFIGURE_FGSWAPCHAIN_REGISTERUIRESOURCE_DX12),
        ui: ui.map_or(Resource::NONE, |r| ffx::resource(r, ffx::STATE_PIXEL_COMPUTE_READ)),
        flags: if ui.is_some() { UI_PREMUL_ALPHA | UI_DOUBLE_BUFFERING } else { 0 },
    };
    let mut context = s.context;
    // SAFETY: the swap chain's context; a description that lives until the call returns.
    let result = unsafe { (api.configure)(&mut context, &desc.header) };
    REGISTERED.store(ui.is_some() && result == OK, Relaxed);
    static SAID: [AtomicBool; 3] = [AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false)];
    let which = if result != OK { 2 } else { usize::from(ui.is_some()) };
    if !SAID[which].swap(true, Relaxed) {
        match which {
            2 => tracing::warn!(result, "FSR FG: AMD swap chain refused the HUD layer (said once)"),
            1 => tracing::info!("FSR FG: AMD swap chain: HUD layer registered (composited over real and generated frames; said once)"),
            _ => tracing::info!("FSR FG: AMD swap chain: no HUD layer this frame (said once)"),
        }
    }
    result == OK
}

/// Frame generation off on AMD's swap chain for `context` (the switch
/// guard): configured off, callbacks let go, presents in the air waited for.
fn unlink(handle: ffx::Context, swap_chain: *mut c_void) {
    register_ui(None);
    configure_off(handle, swap_chain);
    wait_for_amd_presents();
}

/// Frame generation configured off on AMD's swap chain, without waiting.
fn configure_off(handle: ffx::Context, swap_chain: *mut c_void) {
    let Some(api) = ffx::api() else { return };
    let off = Configure {
        header: Header::new(ffx::CONFIGURE_FRAMEGENERATION),
        swap_chain,
        present_callback: std::ptr::null(),
        present_callback_context: std::ptr::null_mut(),
        generation_callback: std::ptr::null(),
        generation_callback_context: std::ptr::null_mut(),
        enabled: false,
        allow_async: false,
        hudless: Resource::NONE,
        flags: 0,
        only_generated: false,
        rect: [0; 4],
        frame: 0,
    };
    let mut handle = handle;
    // SAFETY: a context the runtime made; a description that lives until the call returns.
    let result = unsafe { (api.configure)(&mut handle, &off.header) };
    if result != OK {
        tracing::warn!(result, "FSR FG: AMD swap chain: frame generation could not be configured off");
    }
}

impl Context {
    /// TodoVice 67: frame generation off on AMD's swap chain (FSR FG turned
    /// off or the context about to be replaced); the context stays.
    pub(crate) fn unlink_swap_chain(&self) {
        let linked = self.linked.swap(0, Relaxed);
        if linked != 0 {
            unlink(self.handle, linked as *mut c_void);
            self.keep.lock().unwrap_or_else(|e| e.into_inner()).take();
            tracing::info!("FSR FG: AMD swap chain: frame generation off (switch guard)");
        }
    }

    /// TodoVice 67: a frame of the title's presented as it is (no inputs,
    /// no camera, read back): AMD's swap chain must not generate to it from
    /// the last frame's preparation. Configured off without waiting; the
    /// next frame given to the context configures it on again.
    pub(crate) fn pause_swap_chain(&self) {
        let linked = self.linked.load(Relaxed);
        if linked != 0 && !self.paused.swap(true, Relaxed) {
            register_ui(None);
            configure_off(self.handle, linked as *mut c_void);
        }
    }
}

/// `FfxApiFrameGenerationDispatchFunc`: AMD's swap chain asks for the
/// generation, on its own list, as AMD's sample answers it: `ffxDispatch`
/// on the frame generation context (`user`).
unsafe extern "C" fn dispatch_callback(params: *mut Header, user: *mut c_void) -> u32 {
    let Some(api) = ffx::api() else { return ffx::ERROR };
    if params.is_null() || user.is_null() {
        return ffx::ERROR;
    }
    let mut handle: ffx::Context = user;
    // SAFETY: the runtime's `ffxDispatchDescFrameGeneration` (header first)
    // and a live context (configured off before it is destroyed).
    unsafe { (api.dispatch)(&mut handle, params) }
}

#[cfg(test)]
mod tests {
    use super::{unfit_context, unfit_frame};

    #[test]
    fn a_context_is_asked_only_for_sizes_and_a_format_it_can_take() {
        // The run that crashed: 2560x1440 pictures (R8G8B8A8_UNORM, 10 to
        // the runtime) from FSR Quality's 1712x960.
        assert_eq!(unfit_context([2560, 1440], [1712, 960], 10), None);
        assert_eq!(unfit_context([2560, 1440], [2560, 1440], 10), None);
        assert!(unfit_context([0, 1440], [1712, 960], 10).is_some());
        assert!(unfit_context([2560, 1440], [1712, 0], 10).is_some());
        assert!(unfit_context([1712, 960], [2560, 1440], 10).is_some());
        assert!(unfit_context([2560, 1440], [1712, 960], 0).is_some());
    }

    #[test]
    fn a_frame_is_given_only_as_the_context_was_made() {
        let (size, render) = ([2560, 1440], [1712, 960]);
        // Inputs in textures of the render size or larger (the part the
        // frame uses at their top left), motion vectors at either size.
        assert_eq!(unfit_frame(size, render, size, render, render, render, size, size), None);
        assert_eq!(unfit_frame(size, render, size, render, size, size, size, size), None);
        assert_eq!(unfit_frame(size, render, size, [1280, 720], render, render, size, size), None);
        // Pictures of another size than the context's, or ours not of it.
        assert!(unfit_frame(size, render, [3840, 2160], render, render, render, size, size).is_some());
        assert!(unfit_frame(size, render, size, render, render, render, [3840, 2160], size).is_some());
        assert!(unfit_frame(size, render, size, render, render, render, size, render).is_some());
        // Inputs past the most the context was made for, or of nothing.
        assert!(unfit_frame(size, render, size, [1968, 1104], size, size, size, size).is_some());
        assert!(unfit_frame(size, render, size, [0, 960], render, render, size, size).is_some());
        // A depth or motion vector texture smaller than the part used.
        assert!(unfit_frame(size, render, size, render, [1280, 720], render, size, size).is_some());
        assert!(unfit_frame(size, render, size, render, render, [1712, 720], size, size).is_some());
    }
}
