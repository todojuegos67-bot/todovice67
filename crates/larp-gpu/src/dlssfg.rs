//! Frame generation between the title's presented frames, by one of two
//! generators: NVIDIA's DLSS frame generation, through NVIDIA Streamline
//! ([`crate::streamline`]), or AMD's FSR frame generation
//! ([`crate::fsrfg`]). How many frames are generated to each of
//! the title's (none, or one, two or three: 2x to 4x) and by which
//! generator are asked for at any time ([`ask`], [`ask_generator`], from the
//! layer's settings: at the start and from its menu), within what the
//! generator offers ([`offered`]: DLSS up to three, FSR one); off until
//! asked. Unless one is named, DLSS generates where Streamline is loaded
//! and offers it, else FSR where AMD's runtime does. Either generator works
//! with either of the layer's upscalers: both answer the title's upscaler
//! dispatch, which gives frame generation its inputs.
//!
//! The two differ in who shows the frames. With DLSS, Streamline does: the
//! swap chain is its proxy, a frame's camera and inputs are given to it
//! ([`streamline_frame`]) and the title's present, made as it always is,
//! becomes the generated frames and the title's own, each shown at its time
//! by Streamline's pacing. With FSR the layer does: the context is made and
//! driven through AMD's runtime ([`crate::ffx`]), it writes into pictures of
//! ours, and a thread of ours shows them (below). Both need the same three
//! things of each of the title's frames:
//!
//! - its depth and motion vectors, which the title names in its upscaler
//!   dispatch and may write again before its present: [`dispatched`] copies
//!   them, in the title's list where the dispatch stands, into textures of
//!   ours;
//! - its camera, read from the title's viewport record at the same point
//!   (through what `apps/larp` set with [`set_camera_source`]);
//! - its final picture, which is what the title presents: [`present`].
//!
//! The title records a frame's dispatch, submits its lists and presents on
//! different threads, and it records the next frame while this one is still
//! to be presented; so what [`dispatched`] gathers waits by title list until
//! that list is submitted ([`submitted`], on the thread that also presents).
//!
//! With FSR, at a present the frames between the last picture and this one
//! are generated on a list of ours and the first is shown at once; the others
//! and the title's own picture, kept in a texture of ours, are shown at
//! even steps of the title's frame time by a thread of ours ([`pacer`]).
//! The title's present call never waits for any of it.
//!
//! Where the title presents more planes than its picture (`crate::planes`:
//! its interface, of another size), frames are generated from the picture
//! alone, at its own size. The other planes are copied into textures of
//! ours at the present, since the title draws into its own again before
//! the last of the frame's pictures is shown, and every picture shown is
//! drawn over the window with those copies blended over it: the generated
//! ones carry the interface of the frame they lead up to, and no interface
//! goes through the generation.
//!
//! A count asked for is taken at the title's next present ([`switch`]),
//! the one point where nothing of ours is between two of its frames but
//! what still waits to be shown of the last, which every present catches
//! up with:
//!
//! - FSR on: the presenting side ([`Presenting`]) is made there and the
//!   pacer started; inputs gathered before are let go, so the first frame
//!   generated to is one whose dispatch was copied after; the context is
//!   made at the first frame with inputs;
//! - FSR off: what waits of the last frame is caught up with, our lists are
//!   waited for, and the presenting side, the context, our pictures and
//!   input copies are released; the title's presents go the plain way, as
//!   in a run that never had frame generation;
//! - DLSS on, off, or from one count to another: Streamline is given the
//!   new options ([`crate::streamline::dlssg`]); it keeps its resources
//!   while off;
//! - from one generator to the other: the one before goes off first, then
//!   the other comes on as above; the generation starts anew.
//!
//! FSR given up after failures ([`give_up`]) goes off at the next
//! present and stays off: a count asked of it later is not taken, and
//! [`offered`] says why. A context AMD's runtime refuses to make is not
//! asked of it again for the same picture, render size and flags; FSR
//! steps aside meanwhile, and DLSS does not take over.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Once, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_FENCE_FLAG_NONE, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATES, ID3D12CommandAllocator, ID3D12Fence,
    ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain3;
use windows::core::Interface;

use crate::host::{Host, HostList, transition};
use crate::object::This;

/// The most frames generated to one of the title's (a 4x rate).
const MOST_GENERATED: u32 = 3;

/// The state our input copies are in between the lists that use them.
const INPUT_REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

/// The state our pictures (the kept frame and the generated ones) are in
/// between the lists that use them: the two they are shown from, a copy
/// where a picture has the window's size and nothing lies over it, a draw
/// where not.
const PICTURE_REST: D3D12_RESOURCE_STATES =
    D3D12_RESOURCE_STATES(D3D12_RESOURCE_STATE_COPY_SOURCE.0 | D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0);

/// The state our copies of the planes over the picture are in between the
/// lists that use them: the one they are drawn from.
const OVER_REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;

/// Evaluations that fail in a row before a generator is given up for the
/// run.
const FAILURES_TO_GIVE_UP: u32 = 8;

/// The frames FSR generates to one of the title's: the one between two of
/// them (`frame-interpolation.md`).
const FSR_MOST: u32 = 1;

/// What generates the frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Generator {
    /// NVIDIA's, through Streamline ([`crate::streamline`]), which also
    /// shows the frames.
    Dlss,
    /// AMD's, through its FidelityFX runtime ([`crate::fsrfg`]).
    Fsr,
}

impl Generator {
    const BOTH: [Generator; 2] = [Generator::Dlss, Generator::Fsr];

    fn index(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        match self {
            Generator::Dlss => "DLSS",
            Generator::Fsr => "FSR",
        }
    }
}

/// The count last given to [`ask`].
static ASKED: AtomicU32 = AtomicU32::new(0);

/// The generator last given to [`ask_generator`]: 1 DLSS, 2 FSR, 3 XeSS,
/// 0 the default.
static ASKED_GENERATOR: AtomicU32 = AtomicU32::new(0);

/// [`prepare`]'s findings by generator: the most frames it generates to one
/// of the title's, or why it is not there.
static OFFERED: [OnceLock<Result<u32, String>>; 2] = [OnceLock::new(), OnceLock::new()];

/// The versions of FSR frame generation AMD's runtime offers on the card,
/// newest first; and the one it runs for the last context made.
static FSR_VERSIONS: OnceLock<Vec<String>> = OnceLock::new();
static FSR_RUNS: Mutex<Option<String>> = Mutex::new(None);

/// Why a generator was given up for the run, once it was.
static GAVE_UP: [OnceLock<String>; 2] = [OnceLock::new(), OnceLock::new()];

/// Frame generation does without [`prepare`] only where the layer does not
/// answer the title's upscaler.
const NO_UPSCALER: &str =
    "the layer does not answer the title's upscaler, and the frame's depth and motion vectors come from its dispatch";

const NO_CAMERA_HOOK: &str = "no hook for this build (the title's viewport records): no camera";

/// `generator` can generate in this run.
fn can(generator: Generator) -> bool {
    GAVE_UP[generator.index()].get().is_none() && matches!(OFFERED[generator.index()].get(), Some(Ok(_)))
}

/// The most frames `generator` can generate to one of the title's, or why
/// it cannot in this run.
fn offered_by(generator: Generator) -> Result<u32, String> {
    if let Some(why) = GAVE_UP[generator.index()].get() {
        return Err(format!("given up for the rest of the run: {why}"));
    }
    OFFERED[generator.index()]
        .get()
        .cloned()
        .unwrap_or_else(|| Err(NO_UPSCALER.to_owned()))
        .map(|most| most_now(generator, most))
}

/// The most frames DLSS generates to one of the title's, the highest
/// Streamline has said with its frame generation on (0: not said yet).
/// [`prepare`] asks before the swap chain is made, when Streamline may not
/// know. Only ever raised ([`raise_most`]), while an explicit driver step-down
/// cap (`streamline::stepped_down_max`) acts as a hard ceiling.
static DLSS_MOST: AtomicU32 = AtomicU32::new(0);

/// Takes `most`, a count Streamline just said, into `known` only where it
/// is more: a transient 1 (or 0) on resume or on a first poll never lowers
/// a 4x it said before.
fn raise_most(known: &AtomicU32, most: u32) {
    known.fetch_max(most, Relaxed);
}

/// `offered`, what [`prepare`] found for `generator`, or for DLSS what
/// Streamline has said since (capped only if Streamline explicitly stepped down).
fn most_now(generator: Generator, offered: u32) -> u32 {
    let base = most_for(generator, offered, DLSS_MOST.load(Relaxed));
    match (generator, crate::streamline::stepped_down_max()) {
        (Generator::Dlss, Some(cap)) => base.min(cap),
        _ => base,
    }
}

/// For DLSS the more of `offered` and `said` (what Streamline has said,
/// 0 not yet), held to [`MOST_GENERATED`]: a later lower report never takes
/// back an offered multiplier. For FSR `offered`.
fn most_for(generator: Generator, offered: u32, said: u32) -> u32 {
    match generator {
        Generator::Dlss => offered.max(said).min(MOST_GENERATED),
        Generator::Fsr => offered,
    }
}

/// TodoVice 67: whether FSR's frame generation is the generator chosen
/// (AMD's swap chain is made by default then, [`crate::fsrfg::swap_chain_asked`]).
pub(crate) fn fsr_chosen() -> bool {
    !crate::xefg::on() && chosen() == Generator::Fsr
}

/// The generator [`ask_generator`] named; unless it named one, DLSS where it
/// can generate, else FSR where it can.
fn chosen() -> Generator {
    match ASKED_GENERATOR.load(Relaxed) {
        1 => Generator::Dlss,
        2 => Generator::Fsr,
        _ if !can(Generator::Dlss) && can(Generator::Fsr) => Generator::Fsr,
        _ => Generator::Dlss,
    }
}

/// The generator that generates when frames are asked for, and the most
/// frames it can generate to one of the title's (DLSS 1 to 3, FSR 1); or
/// why there is no frame generation in this run (no upscaler of the
/// layer's, no camera hook, no Streamline, no AMD runtime, given up after
/// failures, ...).
pub fn offered() -> Result<(Generator, u32), String> {
    let generator = chosen();
    offered_by(generator).map(|most| (generator, most)).map_err(|why| {
        if ASKED_GENERATOR.load(Relaxed) == 0 {
            let fsr = offered_by(Generator::Fsr).err().unwrap_or_default();
            format!("DLSS: {why}; FSR: {fsr}")
        } else {
            format!("{}: {why}", generator.name())
        }
    })
}

/// Asks for `count` frames generated to each of the title's (0: off), from
/// any thread at any time; taken at the title's next present. What will be
/// generated: `count` within what [`offered`] says, 0 where it offers none.
pub fn ask(count: u32) -> u32 {
    ASKED.store(count.min(MOST_GENERATED), Relaxed);
    wanted().1
}

/// Asks for a generator (1 DLSS, 2 FSR, 3 XeSS; `None`: the default, DLSS
/// where it can generate, else FSR), from any thread at any time; taken at the
/// title's next present (XeSS is picked up at startup by [`crate::xefg`]).
pub fn ask_generator(which: Option<u32>) {
    ASKED_GENERATOR.store(
        match which {
            Some(n @ (1..=3)) => n,
            _ => 0,
        },
        Relaxed,
    );
}

/// Multiplier (`2..=4`) requested via `settings.ini` when `frame_generator = xess`
/// (`3`) and `frame_generation` is non-zero (`1..=3` generated frames), else `0`.
pub(crate) fn asked_xess_multiplier() -> u32 {
    if ASKED_GENERATOR.load(Relaxed) != 3 {
        return 0;
    }
    let generated = ASKED.load(Relaxed);
    if (1..=3).contains(&generated) { generated + 1 } else { 0 }
}

fn unavailable_status(why: &str) -> String {
    if let Some(reason) = why
        .strip_prefix("DLSS: ")
        .and_then(|s| s.strip_prefix(crate::streamline::SUPPORT_RESULT))
    {
        return format!("DLSS error {reason}.");
    }
    format!("Not there: {why}.")
}

/// For the settings menu: how frame generation stands against what was
/// asked for, and which generator generates; empty while none is asked for.
pub fn status() -> String {
    if crate::xefg::presents() {
        let cap_note = match crate::xefg::capped() {
            Some((req, cap)) => format!(" ({req}x requested; Intel caps XeSS FG at {cap}x on non-Intel GPUs — 3x/4x require Intel Arc)"),
            None => String::new(),
        };
        return match crate::xefg::status() {
            Some((version, shown)) => {
                format!("Intel XeSS {version} {shown}x generates (chosen at startup){cap_note}; these entries count in a run without it.")
            }
            None => format!("Intel XeSS frame generation is on (chosen at startup){cap_note}, waiting for the upscaler's frames; these entries count in a run without it."),
        };
    }
    let asked = asked();
    if asked == 0 {
        return String::new();
    }
    if ASKED_GENERATOR.load(Relaxed) == 3 {
        return "XeSS frame generation is unavailable. Enable it at startup with libxess_fg.dll and libxell.dll installed.".to_owned();
    }
    let (generator, most) = match offered() {
        Ok(found) => found,
        Err(why) => return unavailable_status(&why),
    };
    // The layer's upscaler, whose dispatch gives the inputs: as the title
    // was last told, without fixing what it is told first.
    if !crate::dlss::on() {
        return "Needs the layer's upscaler (DLSS or FSR) on.".to_owned();
    }
    let count = asked.min(most);
    let active = (running(), generated_each()) == (Some(generator), count);
    if generator == Generator::Dlss {
        return dlss_status(asked, most, active.then(|| SL_PRESENTS.load(Relaxed)));
    }
    let mut said = if active {
        format!("FSR generates {count} to each frame ({}x), by {}.", count + 1, fsr_version())
    } else {
        format!("{}: taken at the title's next present.", generator.name())
    };
    if asked > most {
        said.push_str(&format!(" Its most is {}x.", most + 1));
    }
    said
}

/// The version of FSR frame generation that runs: the one AMD's runtime
/// named for the last context made, else the newest it offers, which it
/// makes unless told otherwise.
fn fsr_version() -> String {
    held(&FSR_RUNS).clone().unwrap_or_else(|| {
        FSR_VERSIONS.get().and_then(|v| v.first()).map_or_else(|| "?".to_owned(), |v| format!("{v} (offered)"))
    })
}

/// What was asked for.
fn asked() -> u32 {
    ASKED.load(Relaxed)
}

/// The generator asked for, and the count asked for within what it offers.
/// For XeSS, 0 (FSR's, which turns the layer's generation off): that is
/// Intel's swap chain (`crate::xefg`), taken at startup, and the layer's
/// own generators never stand in for it.
fn wanted() -> (Generator, u32) {
    if ASKED_GENERATOR.load(Relaxed) == 3 {
        return (Generator::Fsr, 0);
    }
    let generator = chosen();
    match OFFERED[generator.index()].get() {
        Some(Ok(most)) if can(generator) => (generator, asked().min(most_now(generator, *most))),
        _ => (generator, 0),
    }
}

/// Whether DLSS Frame Generation through Streamline is currently requested.
pub(crate) fn dlss_wanted() -> bool {
    !crate::xefg::on() && {
        let (generator, count) = wanted();
        generator == Generator::Dlss && count != 0
    }
}

/// The frames generated to each of the title's as of its last present (0:
/// off), and the generator (its index and one; 0: off); changed only by
/// [`switch`], under the lock of [`PRESENTING`], which holds a presenting
/// side exactly while they are not 0.
static GENERATED_EACH: AtomicU32 = AtomicU32::new(0);
static RUNNING: AtomicU32 = AtomicU32::new(0);

/// The frames generated to each of the title's now (0: off).
pub fn generated_each() -> u32 {
    GENERATED_EACH.load(Relaxed)
}

/// The generator that generates now.
pub fn running() -> Option<Generator> {
    Generator::BOTH.into_iter().find(|g| g.index() as u32 + 1 == RUNNING.load(Relaxed))
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title's camera for the frame it is drawing: its camera matrix (rows
/// right, up, back and position in the world; a point of the camera's
/// space times the matrix is the point in the world) and its projection's
/// near and far distance, vertical field of view in degrees and aspect.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub matrix: [[f32; 4]; 4],
    pub near: f32,
    pub far: f32,
    pub fov_degrees: f32,
    pub aspect: f32,
}

static CAMERA_SOURCE: OnceLock<fn() -> Option<Camera>> = OnceLock::new();

/// Sets what reads the title's camera on the thread that records its
/// upscaler dispatch. Without one no frame is generated.
pub fn set_camera_source(source: fn() -> Option<Camera>) {
    let _ = CAMERA_SOURCE.set(source);
}

/// Asks each generator whether it is there, and keeps the answers for
/// [`offered`]: Streamline, set up when the host device was made, and AMD's
/// runtime, once [`crate::ffx::prepare`] loaded it. The lines to print:
/// each generator's answer, and what frame generation starts with.
pub fn prepare() -> Vec<String> {
    let mut lines = Vec::new();
    for generator in Generator::BOTH {
        let found = OFFERED[generator.index()]
            .get_or_init(|| match generator {
                Generator::Dlss => available_dlss(),
                Generator::Fsr => available_fsr(),
            })
            .clone();
        let name = generator.name();
        lines.push(match found {
            Ok(most) => format!(
                "frame generation by {name} available: at most {most} generated to each frame of the title ({}x){}",
                most + 1,
                match generator {
                    Generator::Dlss => String::new(),
                    Generator::Fsr => format!("; versions {}", FSR_VERSIONS.get().map_or(String::new(), |v| v.join(", "))),
                }
            ),
            Err(why) => format!("frame generation by {name} not there: {why}"),
        });
    }
    let ((generator, start), asked) = (wanted(), asked());
    let name = generator.name();
    lines.push(format!(
        "frame generation {}; changed in the layer's menu, made at the first present it is on for",
        match start {
            0 => "off at the start".to_owned(),
            n if n < asked => format!("by {name} at the start, {n} generated to each frame ({}x; asked {}x)", n + 1, asked + 1),
            n => format!("by {name} at the start, {n} generated to each frame ({}x)", n + 1),
        },
    ));
    lines
}

/// The most frames DLSS generates to one of the title's, or why it is not
/// there: Streamline with its frame generation, which it loads only on a
/// card and driver that support it.
fn available_dlss() -> Result<u32, String> {
    if !crate::streamline::active() {
        return Err(crate::streamline::status().unwrap_or_else(|| "Streamline is not set up".to_owned()));
    }
    if CAMERA_SOURCE.get().is_none() {
        return Err(NO_CAMERA_HOOK.to_owned());
    }
    // The MFG Unlocker generates up to 4x whatever Streamline reports (#198).
    if crate::streamline::mfg_unlocker_loaded() {
        return Ok(MOST_GENERATED);
    }
    // One until Streamline says more ([`DLSS_MOST`]).
    Ok(crate::streamline::dlssg_state().map_or(1, |(_, _, most)| most.clamp(1, MOST_GENERATED)))
}

/// The most frames FSR generates to one of the title's, or why it is not
/// there: AMD's runtime, and a version of its frame generation for the card.
fn available_fsr() -> Result<u32, String> {
    crate::ffx::prepare().map_err(|why| format!("AMD's FidelityFX runtime is not there: {why}"))?;
    if CAMERA_SOURCE.get().is_none() {
        return Err(NO_CAMERA_HOOK.to_owned());
    }
    let versions: Vec<String> = crate::ffx::versions(crate::ffx::CREATE_FRAMEGENERATION).into_iter().map(|(_, name)| name).collect();
    if versions.is_empty() {
        return Err("AMD's FidelityFX runtime offers no frame generation on this card".to_owned());
    }
    let _ = FSR_VERSIONS.set(versions);
    // TodoVice 67: our own build of AMD's frame generation (the Demon's Souls
    // port's multi frame generation patch, scripts/build-fsr4.ps1) generates up
    // to 3 frames to each of the title's (4x); it leaves TODOVICE-MFG.txt beside it.
    let ours = std::env::var_os("LARP_FSR_PATH")
        .map(|dir| std::path::Path::new(&dir).join("TODOVICE-MFG.txt").is_file())
        .unwrap_or(false);
    if ours {
        tracing::info!("FSR frame generation: TodoVice 67 build, up to 3 generated to each frame (4x)");
        return Ok(3);
    }
    Ok(FSR_MOST)
}

/// What the layer's answer to the title's upscaler dispatch (DLSS's or
/// FSR's) knows of the frame.
pub(crate) struct Dispatched {
    /// The title's depth and motion vector textures.
    pub depth: This,
    pub vectors: This,
    pub render: [u32; 2],
    pub upscale: [u32; 2],
    pub vectors_scale: [f32; 2],
    /// As passed to the upscaler, in render pixels.
    pub jitter: [f32; 2],
    pub reset: bool,
    /// The two plane distances of the description (the title swaps them
    /// when its depth is inverted) and its vertical field of view, radians.
    pub planes: [f32; 2],
    pub fov: f32,
    pub depth_inverted: bool,
    pub vectors_jittered: bool,
    pub vectors_at_output: bool,
}

/// Our copies of a frame's depth and motion vectors. Whoever names them in
/// a list holds a share until the list has run.
struct InputCopies {
    depth: ID3D12Resource,
    vectors: ID3D12Resource,
    made_for: [D3D12_RESOURCE_DESC; 2],
}

/// A frame's inputs, from its dispatch to its present.
struct Inputs {
    copies: Arc<InputCopies>,
    render: [u32; 2],
    /// The part of the motion vector texture the frame uses.
    vectors_size: [u32; 2],
    vectors_scale: [f32; 2],
    jitter: [f32; 2],
    reset: bool,
    planes: [f32; 2],
    fov: f32,
    depth_inverted: bool,
    vectors_jittered: bool,
    vectors_at_output: bool,
    camera: Option<Camera>,
    consumed: crate::framewarp::ConsumedInput,
    // An NR activation and its dispatch. Zero means NR was inactive.
    serial: u64,
    nr_epoch: u64,
}

/// A slot with no references outside the pool is safe to write again.
/// Sized with headroom for record-ahead lists, submitted inputs, and pacer/SL holds.
const COPY_SLOTS: usize = 12;
static COPIES: Mutex<Vec<Arc<InputCopies>>> = Mutex::new(Vec::new());

#[derive(Debug, PartialEq, Eq)]
enum CopySlot {
    Reuse(usize),
    Replace(usize),
    New,
}

fn copy_slot<T>(pool: &[Arc<T>], fits: impl Fn(&T) -> bool) -> Option<CopySlot> {
    let mut idle = None;
    for (index, copies) in pool.iter().enumerate() {
        if Arc::strong_count(copies) == 1 {
            if fits(copies) {
                return Some(CopySlot::Reuse(index));
            }
            idle = Some(index);
        }
    }
    idle.map(CopySlot::Replace).or_else(|| (pool.len() < COPY_SLOTS).then_some(CopySlot::New))
}

/// Inputs by title list until submission, or `None` if the upscale or
/// the input copy failed.
static PENDING: Mutex<Vec<(usize, Option<Inputs>)>> = Mutex::new(Vec::new());
static PENDING_ANY: AtomicBool = AtomicBool::new(false);

/// The last submitted dispatch, until present. Some(None) is an explicit
/// miss: a recovery before that same present cannot reuse pre-miss history.
static SUBMITTED: Mutex<Option<Option<Inputs>>> = Mutex::new(None);

fn take_submitted() -> Option<Inputs> {
    let submitted = held(&SUBMITTED).take();
    if matches!(submitted, Some(None)) && crate::framewarp::active() {
        crate::framewarp::missed_present();
    }
    submitted.flatten()
}

/// `None` means no earlier dispatch. A failed copy, like an explicit cut,
/// breaks continuity even if a later dispatch supplies usable resources.
fn carry_reset<T>(
    previous: Option<&mut Option<T>>,
    next: &mut Option<T>,
    reset: impl Fn(&mut T) -> &mut bool,
) {
    if let (Some(prior), Some(input)) = (previous, next) {
        *reset(input) |= prior.as_mut().is_none_or(|earlier| *reset(earlier));
    }
}

// Since the last report.
/// By generator ([`Generator::index`]).
static GENERATED: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static PRESENTED: AtomicU64 = AtomicU64::new(0);
static TITLE_FRAMES: AtomicU64 = AtomicU64::new(0);
/// By generator.
static FAILED: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static NO_INPUTS: AtomicU64 = AtomicU64::new(0);
static NO_CAMERA: AtomicU64 = AtomicU64::new(0);
/// TodoVice 67: frames AMD's swap chain was given no generation for, its
/// HUD layer wanted and not had (`crate::hudlayer`).
static NO_HUD_LAYER: AtomicU64 = AtomicU64::new(0);
static STEPPED_ASIDE: AtomicU64 = AtomicU64::new(0);
static RESETS: AtomicU64 = AtomicU64::new(0);
static LATE: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static COPIED: AtomicU64 = AtomicU64::new(0);
static UNSUBMITTED: AtomicU64 = AtomicU64::new(0);
/// Since the start; by generator.
static FEATURES: AtomicU64 = AtomicU64::new(0);
static COPIES_MADE: AtomicU64 = AtomicU64::new(0);

fn describe(texture: &ID3D12Resource) -> (D3D12_RESOURCE_DESC, (u64, u32, i32)) {
    // SAFETY: a live resource.
    let desc = unsafe { texture.GetDesc() };
    (desc, (desc.Width, desc.Height, desc.Format.0))
}

/// A texture of ours like `desc`, in `state`.
fn texture(desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> Option<ID3D12Resource> {
    let host = crate::host::host()?;
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a texture.
    match unsafe { host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut made) } {
        Ok(()) => made.inspect(|t| crate::hostmem::committed(crate::hostmem::Pool::FrameGen, &heap, t)),
        Err(e) => {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(
                    error = %e,
                    width = desc.Width,
                    height = desc.Height,
                    format = desc.Format.0,
                    "frame generation: a texture of ours could not be made (said once)"
                );
            }
            None
        }
    }
}

/// Reuses idle copies of the same shape, or makes a pair in a free slot.
/// If all six are held by lists or presents, this frame skips generation.
fn input_copies(depth: &ID3D12Resource, vectors: &ID3D12Resource) -> Option<Arc<InputCopies>> {
    let (depth_desc, depth_key) = describe(depth);
    let (vectors_desc, vectors_key) = describe(vectors);
    // As the title's, less what only its own use needs: a copy is written
    // by copies and read by the feature.
    let like = |mut desc: D3D12_RESOURCE_DESC| {
        desc.Alignment = 0;
        desc.Flags &= D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        desc
    };
    let made_for = [like(depth_desc), like(vectors_desc)];
    let mut pool = held(&COPIES);
    let replace = match copy_slot(&pool, |copies| copies.made_for == made_for)? {
        CopySlot::Reuse(index) => return Some(pool[index].clone()),
        CopySlot::Replace(index) => Some(index),
        CopySlot::New => None,
    };
    let made = Arc::new(InputCopies {
        depth: texture(&made_for[0], INPUT_REST)?,
        vectors: texture(&made_for[1], INPUT_REST)?,
        made_for,
    });
    COPIES_MADE.fetch_add(1, Relaxed);
    tracing::debug!(
        depth = format_args!("{}x{} format {}", depth_key.0, depth_key.1, depth_key.2),
        motion_vectors = format_args!("{}x{} format {}", vectors_key.0, vectors_key.1, vectors_key.2),
        "frame generation: copies of the frame's depth and motion vectors made"
    );
    if let Some(index) = replace {
        pool[index] = made.clone();
    } else {
        pool.push(made.clone());
    }
    Some(made)
}

fn wants_inputs() -> bool {
    generated_each() != 0 || crate::xefg::presents() || crate::framewarp::wants_inputs() || crate::dlss::nr::epoch() != 0
}

// CopyResource reads every mip, slice and plane. The submitted layout alone
// can be stale at this dispatch, even when it covers the whole texture.
fn guide_transitions(
    [mips, slices, planes]: [u32; 3],
    mut layout_now: impl FnMut(u32) -> Option<u32>,
    mut transition: impl FnMut([u32; 6], u32),
) -> Option<()> {
    for index in 0..mips.checked_mul(slices)?.checked_mul(planes)? {
        let layout = layout_now(index)?;
        if !crate::barriers::holds(layout, crate::barriers::ACCESS_COPY_SOURCE) {
            transition([index, 0, 0, 0, 0, 0], layout);
        }
    }
    Some(())
}

/// The title's upscaler dispatch was answered on `list`, the host side of
/// `title_list`: the frame's depth and motion vectors are copied where the
/// dispatch stands, and its camera is read.
pub(crate) fn dispatched(list: &HostList, title_list: This, d: &Dispatched) {
    if !wants_inputs() {
        return;
    }
    let _zone = larp_tracy::zone!("frame generation: copy the frame's inputs");
    let (Some(depth), Some(vectors)) = (crate::resource::host_copy(d.depth), crate::resource::host_copy(d.vectors)) else {
        missed_upscale(Some(title_list));
        return;
    };
    let Some(copies) = input_copies(&depth.texture, &vectors.texture) else {
        missed_upscale(Some(title_list));
        return;
    };
    use crate::barriers::{ACCESS_COPY_SOURCE, ACCESS_SHADER_RESOURCE, around, holds, record_textures};
    let (mut read, mut restore) = (Vec::new(), Vec::new());
    let distinct_vectors = (depth.texture != vectors.texture).then_some(&vectors);
    for source in std::iter::once(&depth).chain(distinct_vectors) {
        // HostList::uses manages legacy states for layer-owned resources.
        if source.rest().is_some() {
            continue;
        }
        let result = guide_transitions(source.shape(), |i| list.layout_of_now(source, i), |sub, layout| {
            let [mut to, mut back] = around(&source.texture, sub, layout, ACCESS_COPY_SOURCE);
            if holds(layout, ACCESS_SHADER_RESOURCE) {
                to.access[0] = ACCESS_SHADER_RESOURCE;
                back.access[1] = ACCESS_SHADER_RESOURCE;
            }
            read.push(to);
            restore.push(back);
        });
        if result.is_none() {
            missed_upscale(Some(title_list));
            return;
        }
    }
    list.uses(d.depth, &depth, ACCESS_COPY_SOURCE);
    list.uses(d.vectors, &vectors, ACCESS_COPY_SOURCE);
    list.flush_pending_barriers();
    record_textures(&list.list, &read);
    // SAFETY: both guides are copy-readable here. Every list returns our
    // destinations to their resting state and restores the guides below.
    unsafe {
        list.list.ResourceBarrier(&[
            transition(&copies.depth, INPUT_REST, D3D12_RESOURCE_STATE_COPY_DEST),
            transition(&copies.vectors, INPUT_REST, D3D12_RESOURCE_STATE_COPY_DEST),
        ]);
        list.list.CopyResource(&copies.depth, &depth.texture);
        list.list.CopyResource(&copies.vectors, &vectors.texture);
        list.list.ResourceBarrier(&[
            transition(&copies.depth, D3D12_RESOURCE_STATE_COPY_DEST, INPUT_REST),
            transition(&copies.vectors, D3D12_RESOURCE_STATE_COPY_DEST, INPUT_REST),
        ]);
    }
    record_textures(&list.list, &restore);
    list.hold(Box::new(copies.clone()));
    COPIED.fetch_add(1, Relaxed);
    // COPIED resets at each diagnostics report and cannot identify a frame.
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let nr_epoch = crate::dlss::nr::epoch();
    let serial = if nr_epoch == 0 { 0 } else { SERIAL.fetch_add(1, Relaxed) + 1 };
    let inputs = Inputs {
        copies,
        render: d.render,
        vectors_size: if d.vectors_at_output { d.upscale } else { d.render },
        vectors_scale: d.vectors_scale,
        jitter: d.jitter,
        reset: d.reset,
        planes: d.planes,
        fov: d.fov,
        depth_inverted: d.depth_inverted,
        vectors_jittered: d.vectors_jittered,
        vectors_at_output: d.vectors_at_output,
        camera: CAMERA_SOURCE.get().and_then(|read| read()),
        consumed: crate::framewarp::snapshot_consumed(),
        serial,
        nr_epoch,
    };
    let warp = crate::framewarp::active().then(|| {
        let view = inputs.camera.as_ref().filter(|_| !inputs.reset).and_then(|c| View::of(c, &inputs));
        (view, inputs.consumed)
    });
    let cut = pending_input(title_list, Some(inputs));
    if let Some((view, consumed)) = warp {
        crate::framewarp::publish_view(view.filter(|_| !cut), consumed);
    }
}

/// Replace inputs from an earlier dispatch on this list. Clear the
/// submitted slot only if the list itself actually reaches submission.
pub(crate) fn missed_upscale(title_list: Option<This>) {
    if let Some(title_list) = title_list && wants_inputs() {
        pending_input(title_list, None);
    }
    if crate::framewarp::active() {
        crate::framewarp::publish_view(None, crate::framewarp::snapshot_consumed());
    }
}

fn pending_input(title_list: This, mut inputs: Option<Inputs>) -> bool {
    // (The list the submission will name: with calls written down, not the
    // title's, `crate::list::thin`.)
    let key = crate::list::submitted_as(title_list) as usize;
    if key == 0 {
        return true;
    }
    let mut pending = held(&PENDING);
    let prior = pending.iter_mut().find(|(k, _)| *k == key).map(|(_, item)| item);
    carry_reset(prior, &mut inputs, |i| &mut i.reset);
    let cut = inputs.as_ref().is_none_or(|i| i.reset);
    record_pending(&mut pending, key, inputs);
    PENDING_ANY.store(true, Relaxed);
    cut
}

fn discard_pending<T>(pending: &mut Vec<(usize, Option<T>)>, key: usize) {
    pending.retain(|(k, _)| *k != key);
}

/// A discarded recording never reaches submitted(). Its pointer can be
/// reused for a list with no upscale at all, including a recycled back list.
pub(crate) fn discard_recording(list: This) {
    if PENDING_ANY.load(Relaxed) {
        let mut pending = held(&PENDING);
        let before = pending.len();
        discard_pending(&mut pending, list as usize);
        if pending.len() < before {
            UNSUBMITTED.fetch_add(1, Relaxed);
        }
        PENDING_ANY.store(!pending.is_empty(), Relaxed);
    }
}

fn record_pending<T>(pending: &mut Vec<(usize, Option<T>)>, key: usize, inputs: Option<T>) {
    // One entry per live recording, removed at submit, list reset or drop.
    // The copy pool limits the GPU resources. Misses still need their list
    // identity, since other recordings can be submitted first or abandoned.
    discard_pending(pending, key);
    pending.push((key, inputs));
}

/// The title submits `lists`, in this order, on the thread that presents:
/// on the card's queue now, or held by their queue and run by the next
/// present at the latest (`crate::queue::release_held`).
pub(crate) fn submitted(lists: &[This]) {
    if !PENDING_ANY.load(Relaxed) {
        return;
    }
    let mut pending = held(&PENDING);
    submit_pending(&mut pending, lists, |mut inputs| {
        let mut submitted = held(&SUBMITTED);
        // A dispatch no present took: its reset still counts.
        carry_reset(submitted.as_mut(), &mut inputs, |i| &mut i.reset);
        *submitted = Some(inputs);
    });
    PENDING_ANY.store(!pending.is_empty(), Relaxed);
}

fn submit_pending<T>(pending: &mut Vec<(usize, Option<T>)>, lists: &[This], mut submit: impl FnMut(Option<T>)) {
    for &list in lists {
        if let Some(i) = pending.iter().position(|(k, _)| *k == list as usize) {
            submit(pending.remove(i).1);
        }
    }
}

// TodoVice 67: the picture before the HUD. GTA VI draws its interface
// (Scaleform) into the same target as the scene (its interface plane is
// empty), so the picture the title presents has the HUD in it and the
// generators moved the HUD and its text with the scene (trails). Its last
// post-process pass (`PS_LateComposite`, else `PS_Composite`:
// `crate::pipeline::composite`) runs right before the HUD: its target is
// copied after that draw, kept by host list until the list is submitted,
// and taken by the next present as the HUD-less colour of FSR's and DLSS's
// frame generation where it has the picture's size and format.

/// Our copy of the composite's target ([`composite_drawn`]), in
/// [`INPUT_REST`] between the lists that use it.
struct HudlessCopy {
    texture: ID3D12Resource,
    made_for: D3D12_RESOURCE_DESC,
}

/// A copy and what it is of.
#[derive(Clone)]
struct Hudless {
    copy: Arc<HudlessCopy>,
    size: [u32; 2],
    format: DXGI_FORMAT,
    /// 2 late composite, 1 plain.
    rank: u32,
    /// TV: where it was taken (`POINT_*`): the present takes the highest that fits.
    point: usize,
}

/// TV: copy points, counted per present in `TV_HUD` (0: none reached the present).
const POINT_COMPOSITE: usize = 1;
const POINT_DITHER: usize = 2;
const POINT_SCALEFORM: usize = 3;
static HUD_POINTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// TV: presents so far (+1 per `take_hudless`): one Scaleform copy per present.
static HUD_EPOCH: AtomicU64 = AtomicU64::new(1);
/// TV: the target `PS_CopyDithering` drew into last, until the next other draw into it.
static HUD_DITHER: AtomicUsize = AtomicUsize::new(0);

/// TV: `scaleform=.. copydithering=.. composite=.. ninguna=..` of the presents since the last call.
pub(crate) fn hud_points_text() -> String {
    let v: Vec<u64> = HUD_POINTS.iter().map(|c| c.swap(0, Relaxed)).collect();
    format!("copia: scaleform={} copydithering={} composite={} ninguna={}", v[3], v[2], v[1], v[0])
}

/// TV: the typed format a copy of a `from` texture is made in, so that it
/// matches the presented one (`host::swap_format`: typeless and sRGB 8-bit
/// targets are presented as 28/87; a copy keeps the bits within its group).
fn typed_like_presented(from: DXGI_FORMAT) -> DXGI_FORMAT {
    match from.0 {
        27 | 29 => DXGI_FORMAT(28),
        90 | 91 => DXGI_FORMAT(87),
        23 => DXGI_FORMAT(24),
        _ => from,
    }
}

/// Copies in flight at most: written by one frame's list, read by its
/// present's list, held by the lists until they have run.
const HUDLESS_SLOTS: usize = 14;
static HUDLESS_COPIES: Mutex<Vec<Arc<HudlessCopy>>> = Mutex::new(Vec::new());
/// Copies by the host list they were recorded on ([`HostList::id`]) until
/// its submission; a few at most (a recording never submitted is dropped
/// with the oldest).
static HUDLESS_PENDING: Mutex<Vec<(u64, Hudless)>> = Mutex::new(Vec::new());
static HUDLESS_PENDING_ANY: AtomicBool = AtomicBool::new(false);
/// The last copy submitted, until the next present takes it.
static HUDLESS_SUBMITTED: Mutex<Vec<Hudless>> = Mutex::new(Vec::new());
/// The best composite seen (2 late, 1 plain): a plain one is not copied
/// once a late one has been.
static HUDLESS_BEST: AtomicU32 = AtomicU32::new(0);
static HUDLESS_COPIED: AtomicU64 = AtomicU64::new(0);
/// A late composite's copy was not the presented picture's size or format
/// (it runs before the upscaler, say): the plain composite's is taken.
static HUDLESS_LATE_UNFIT: AtomicBool = AtomicBool::new(false);

/// `LARP_HUDLESS=0` leaves the HUD-less copy out (the presented picture is
/// given as before).
fn hudless_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("LARP_HUDLESS").is_ok_and(|v| v.trim() == "0");
        if !on {
            tracing::info!("frame generation: no HUD-less picture (LARP_HUDLESS=0); the presented one is given");
        }
        on
    })
}

/// A free copy like `made_for`: an idle one of the same shape, else one
/// made in a free slot; `None` if all are held.
fn hudless_copy(made_for: &D3D12_RESOURCE_DESC) -> Option<Arc<HudlessCopy>> {
    let mut pool = held(&HUDLESS_COPIES);
    let mut idle = None;
    for (index, copy) in pool.iter().enumerate() {
        if Arc::strong_count(copy) == 1 {
            if copy.made_for == *made_for {
                return Some(copy.clone());
            }
            idle = Some(index);
        }
    }
    if idle.is_none() && pool.len() >= HUDLESS_SLOTS {
        return None;
    }
    let made = Arc::new(HudlessCopy { texture: texture(made_for, INPUT_REST)?, made_for: *made_for });
    match idle {
        Some(index) => pool[index] = made.clone(),
        None => pool.push(made.clone()),
    }
    Some(made)
}

/// A draw of the title's final composite (`rank`: 2 late, 1 plain;
/// `crate::pipeline::composite`) was recorded on `list` into `target`: its
/// first subresource is copied there, before the HUD goes over it.
pub(crate) fn composite_drawn(list: &HostList, target: This, rank: u8) {
    if generated_each() == 0 || !hudless_on() {
        return;
    }
    // TV: the next draw into this target that is not the composite is the
    // first of the interface: the copy is taken again right before it.
    HUD_ARMED.store(target as usize, Relaxed);
    let rank = u32::from(rank);
    if hudless_at().is_some() {
        // TV: the fallback when no Scaleform draw comes before the present
        // (frame generation never off for want of a copy).
        if rank == 2 && HUDLESS_LATE_UNFIT.load(Relaxed) {
            return;
        }
        copy_target(list, target, rank, POINT_COMPOSITE, if rank == 2 { "after PS_LateComposite" } else { "after PS_Composite" });
        return;
    }
    if rank == 2 && HUDLESS_LATE_UNFIT.load(Relaxed) {
        return;
    }
    if rank < HUDLESS_BEST.fetch_max(rank, Relaxed) {
        return;
    }
    copy_target(list, target, rank, POINT_COMPOSITE, if rank == 2 { "after PS_LateComposite" } else { "after PS_Composite" });
}

/// TV: the composite's target, until the first other draw into it.
static HUD_ARMED: AtomicUsize = AtomicUsize::new(0);
/// TV: the frame the `LARP_HUDLESS_AT` copy was last taken in (+1).
static HUD_AT_FRAME: AtomicU64 = AtomicU64::new(0);
/// TV: the presented picture's size (`w << 32 | h`), 0 before the first present.
static HUD_PRESENT_SIZE: AtomicU64 = AtomicU64::new(0);
/// TV: the frame whose draws into the presented size are listed (+1), and when the last list was said.
static HUD_LIST_FRAME: AtomicU64 = AtomicU64::new(0);
static HUD_LIST_NEXT_MS: AtomicU64 = AtomicU64::new(0);
static HUD_LIST_AFTER: AtomicBool = AtomicBool::new(false);
fn hud_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}
/// TV: (name id, after the composite) of the listed frame, in draw order, distinct in a row.
static HUD_LIST: Mutex<Vec<(u32, bool)>> = Mutex::new(Vec::new());

/// `LARP_HUDLESS_AT=<name part>`: the copy is taken right before the first
/// draw each frame whose pixel program's name holds it (case ignored),
/// instead of around the composite.
const SCALEFORM: &str = "<scaleform>";

fn hudless_at() -> Option<&'static str> {
    static AT: OnceLock<Option<String>> = OnceLock::new();
    AT.get_or_init(|| {
        // TodoVice 67 (log 16/12: PS_Composite > PS_CopyDithering > FTexTGCxformEAlpha > FSolid > ...):
        // el HUD es Scaleform (shaders F...) y se pinta tras PS_CopyDithering en la imagen final.
        // Por defecto la copia se toma antes del primer shader de Scaleform; =composite: como antes.
        let at = match std::env::var("LARP_HUDLESS_AT").ok().map(|v| v.trim().to_ascii_lowercase()) {
            Some(v) if v == "scaleform" => Some(SCALEFORM.to_string()),
            Some(v) if !v.is_empty() && v != "composite" => Some(v),
            // 17/12: copiar antes de dibujos dentro de la pasada daba glitches; por defecto, como antes.
            _ => None,
        };
        if let Some(at) = &at {
            tracing::info!(at = %at, "TV_HUD: the picture before the HUD is copied before the first draw named like LARP_HUDLESS_AT");
        }
        at
    })
    .as_deref()
}

/// TV: once every 30 s, the pixel programs drawing into a target of the
/// presented picture's size during one frame, in order (the last 15
/// distinct; `*` after the composite).
fn hud_list(target: This, id: u32, rank: u8) {
    let frame = crate::frame::current() + 1;
    let listed = HUD_LIST_FRAME.load(Relaxed);
    if listed != frame {
        if listed != 0 && listed < frame {
            // The listed frame is over: said once, then a new one in 30 s.
            if HUD_LIST_FRAME.compare_exchange(listed, 0, Relaxed, Relaxed).is_ok() {
                let list = std::mem::take(&mut *held(&HUD_LIST));
                let mut seen: Vec<u32> = Vec::new();
                let mut order: Vec<String> = Vec::new();
                for &(id, after) in list.iter().rev() {
                    if seen.contains(&id) {
                        continue;
                    }
                    seen.push(id);
                    order.push(format!("{}{}", crate::tv_parpadeo::name(id), if after { "*" } else { "" }));
                    if order.len() == 15 {
                        break;
                    }
                }
                order.reverse();
                tracing::info!(
                    draws = list.len(),
                    "TV_HUD: pases en el destino del tamano de la imagen (ultimos 15 distintos, en orden; * = tras el composite): {}",
                    order.join(" > ")
                );
            }
            return;
        }
        let now = hud_ms();
        if now < HUD_LIST_NEXT_MS.load(Relaxed) || HUD_PRESENT_SIZE.load(Relaxed) == 0 {
            return;
        }
        if HUD_LIST_FRAME.compare_exchange(0, frame, Relaxed, Relaxed).is_err() {
            return;
        }
        HUD_LIST_NEXT_MS.store(now + 30_000, Relaxed);
        HUD_LIST_AFTER.store(false, Relaxed);
        held(&HUD_LIST).clear();
    }
    let Some(source) = crate::resource::host_copy(target) else { return };
    let (desc, _) = describe(&source.texture);
    if ((desc.Width << 32) | u64::from(desc.Height)) != HUD_PRESENT_SIZE.load(Relaxed) {
        return;
    }
    if rank != 0 {
        HUD_LIST_AFTER.store(true, Relaxed);
    }
    let after = rank == 0 && HUD_LIST_AFTER.load(Relaxed);
    let mut list = held(&HUD_LIST);
    if list.last().is_none_or(|&(last, _)| last != id) && list.len() < 4096 {
        list.push((id, after));
    }
}

/// TV: a draw with the pixel program `id` (`crate::pipeline::tv_id`) and
/// composite rank `rank` is about to be recorded on `list` into `target`.
/// Right before the first draw into the composite's target after the
/// composite (the interface's first), that target is copied as the picture
/// before the HUD; with `LARP_HUDLESS_AT`, before the first draw so named.
pub(crate) fn before_draw(list: &HostList, target: This, id: u32, rank: u8) {
    if generated_each() == 0 || !hudless_on() {
        return;
    }
    hud_list(target, id, rank);
    if let Some(at) = hudless_at() {
        // Once per present (the title's frame counter runs ahead of the
        // recording of the frame's last lists, so it is not used here).
        let epoch = HUD_EPOCH.load(Relaxed);
        if HUD_AT_FRAME.load(Relaxed) == epoch || id == 0 {
            return;
        }
        let name = crate::tv_parpadeo::name(id);
        let n = name.to_ascii_lowercase();
        let es = if at == SCALEFORM {
            ["ftex", "fsolid", "fvertex", "ftext", "fbatch", "fyuv", "fbox", "fcmatrix"].iter().any(|p| n.starts_with(p))
        } else {
            n.contains(at)
        };
        if n.contains("copydithering") {
            HUD_DITHER.store(target as usize, Relaxed);
            return;
        }
        let dither = HUD_DITHER.load(Relaxed);
        if !es {
            // The first other draw over the dithered picture: copied before
            // it (the fallback after PS_CopyDithering).
            if dither != 0 && dither == target as usize && HUD_DITHER.compare_exchange(dither, 0, Relaxed, Relaxed).is_ok() {
                copy_target(list, target, 3, POINT_DITHER, &format!("after PS_CopyDithering (before {name})"));
            }
            return;
        }
        if HUD_AT_FRAME.swap(epoch, Relaxed) == epoch {
            return;
        }
        if dither == target as usize {
            HUD_DITHER.store(0, Relaxed);
        }
        copy_target(list, target, 3, POINT_SCALEFORM, &format!("before {name} (LARP_HUDLESS_AT)"));
        return;
    }
    if rank != 0 {
        return;
    }
    let armed = HUD_ARMED.load(Relaxed);
    if armed == 0 || armed != target as usize {
        return;
    }
    if HUD_ARMED.compare_exchange(armed, 0, Relaxed, Relaxed).is_err() {
        return;
    }
    HUDLESS_BEST.store(3, Relaxed);
    let name = crate::tv_parpadeo::name(id);
    copy_target(list, target, 3, POINT_SCALEFORM, &format!("before {name} (first draw over the composite)"));
}

/// `target`'s first subresource copied on `list` as the picture before the
/// HUD (`rank`: 3 before the interface, 2 late composite, 1 plain), told
/// once with `at`.
fn copy_target(list: &HostList, target: This, rank: u32, point: usize, at: &str) {
    let Some(source) = crate::resource::host_copy(target) else { return };
    let (desc, _) = describe(&source.texture);
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || desc.SampleDesc.Count != 1 {
        return;
    }
    let made_for = D3D12_RESOURCE_DESC {
        Alignment: 0,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: Default::default(),
        Flags: D3D12_RESOURCE_FLAG_NONE,
        // TV: typeless/sRGB 8-bit targets copied into the presented typed
        // format (same bits; CopyTextureRegion allows it within the group).
        Format: typed_like_presented(desc.Format),
        ..desc
    };
    let Some(copy) = hudless_copy(&made_for) else { return };
    let _zone = larp_tracy::zone!("frame generation: copy the picture before the HUD");
    use crate::barriers::{ACCESS_COPY_SOURCE, around, holds, record_textures};
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    };
    // As `crate::list::copy_into_block`: a title texture bracketed to a
    // copy's read where its layout here does not hold one (a target's
    // does not), else ordered after the draw; ours by `uses`.
    let bracket = if source.rest().is_none() {
        list.layout_of_now(&source, 0)
            .filter(|&l| !holds(l, ACCESS_COPY_SOURCE))
            .map(|l| around(&source.texture, [0, 0, 0, 0, 0, 0], l, ACCESS_COPY_SOURCE))
    } else {
        None
    };
    crate::list::uses(list, target, ACCESS_COPY_SOURCE);
    list.flush_pending_barriers();
    if let Some([to, _]) = &bracket {
        record_textures(&list.list, std::slice::from_ref(to));
    } else if source.rest().is_none() {
        crate::barriers::wait(list, crate::barriers::Wait::CopyBefore);
    }
    list.note_gpu_work();
    list.bump_indirect_epoch();
    // SAFETY: an open list; the title's texture copy-readable here, ours
    // brought from its rest to a copy's destination and back; the list
    // holds ours until it has run.
    unsafe {
        list.list.ResourceBarrier(&[transition(&copy.texture, INPUT_REST, D3D12_RESOURCE_STATE_COPY_DEST)]);
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&copy.texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&source.texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        list.list.ResourceBarrier(&[transition(&copy.texture, D3D12_RESOURCE_STATE_COPY_DEST, INPUT_REST)]);
    }
    if let Some([_, back]) = &bracket {
        record_textures(&list.list, std::slice::from_ref(back));
    } else if source.rest().is_none() {
        crate::barriers::wait(list, crate::barriers::Wait::CopyAfter);
    }
    list.hold(Box::new(copy.clone()));
    let size = [desc.Width as u32, desc.Height];
    HUDLESS_COPIED.fetch_add(1, Relaxed);
    static SAID: AtomicU32 = AtomicU32::new(0);
    if SAID.fetch_or(1 << point, Relaxed) & (1 << point) == 0 {
        tracing::info!(
            size = format_args!("{}x{}", size[0], size[1]),
            format = desc.Format.0,
            at,
            "TV_HUD: la imagen sin HUD se copia {at} (LARP_HUDLESS=0: off; LARP_HUDLESS_AT=<nombre>: otro punto)"
        );
    }
    let key = list.id();
    let mut pending = held(&HUDLESS_PENDING);
    pending.retain(|(k, h)| !(*k == key && h.point == point));
    if pending.len() >= 12 {
        pending.remove(0);
    }
    pending.push((key, Hudless { copy, size, format: made_for.Format, rank, point }));
    HUDLESS_PENDING_ANY.store(true, Relaxed);
}

/// The title submits `lists` (before their host sides are taken): the
/// copy the last of them made is the next present's.
pub(crate) fn hudless_submitting(lists: &[This]) {
    if !HUDLESS_PENDING_ANY.load(Relaxed) {
        return;
    }
    let ids: Vec<u64> = lists.iter().flat_map(|&l| crate::list::host_list_ids(l)).collect();
    let mut pending = held(&HUDLESS_PENDING);
    let mut submitted = held(&HUDLESS_SUBMITTED);
    for id in ids {
        while let Some(i) = pending.iter().position(|(k, _)| *k == id) {
            let (_, copy) = pending.remove(i);
            // One per point: a later one of the same point is the newer picture.
            submitted.retain(|h| h.point != copy.point);
            submitted.push(copy);
        }
    }
    HUDLESS_PENDING_ANY.store(!pending.is_empty(), Relaxed);
}

/// The copy submitted since the last present, if it has `size` and
/// `format` (said once where it does not).
fn take_hudless(size: [u32; 2], format: DXGI_FORMAT) -> Option<Arc<HudlessCopy>> {
    HUD_PRESENT_SIZE.store((u64::from(size[0]) << 32) | u64::from(size[1]), Relaxed);
    // A frame's composite target is not carried into the next.
    HUD_ARMED.store(0, Relaxed);
    HUD_DITHER.store(0, Relaxed);
    HUD_EPOCH.fetch_add(1, Relaxed);
    let mut copies = std::mem::take(&mut *held(&HUDLESS_SUBMITTED));
    // The highest point that fits: Scaleform, else after PS_CopyDithering, else the composite.
    copies.sort_by_key(|h| std::cmp::Reverse(h.point));
    let fits = |h: &Hudless| h.size == size && (h.format == format || hudless_convertible(h.format, format));
    if let Some(i) = copies.iter().position(fits) {
        let copy = copies.swap_remove(i);
        HUD_POINTS[copy.point].fetch_add(1, Relaxed);
        // Another format: converted to the presented one on our list
        // ([`fit_hudless`]) before it is given.
        return Some(copy.copy);
    }
    HUD_POINTS[0].fetch_add(1, Relaxed);
    let copy = copies.into_iter().next()?;
    if copy.rank == 2 && !HUDLESS_LATE_UNFIT.swap(true, Relaxed) {
        HUDLESS_BEST.store(1, Relaxed);
        tracing::info!("frame generation: the late composite does not fit the presented picture; the plain one is tried");
    }
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::info!(
            composite = format_args!("{}x{} format {}", copy.size[0], copy.size[1], copy.format.0),
            picture = format_args!("{}x{} format {}", size[0], size[1], format.0),
            "frame generation: the picture before the HUD is not the presented picture's size or format; \
             the presented one is given (said once)"
        );
    }
    None
}

/// TodoVice 67: the composite is drawn into a 10:10:10:2 target (24) and
/// the title presents an 8:8:8:8 picture (28, 87): in SDR both hold the
/// same gamma-encoded values (the step between them changes only the
/// format), so a plain sampled draw converts one into the other.
fn hudless_convertible(from: DXGI_FORMAT, to: DXGI_FORMAT) -> bool {
    from.0 == 24 && matches!(to.0, 28 | 87) && !crate::hdr::hdr_active()
}

/// `copy` as the HUD-less input of a picture of `size` and `format`: itself
/// where it has that format, else drawn into a copy of ours of that format
/// on `list` (an open list of ours; both left in `INPUT_REST`). `None`: no
/// copy free or the pass refused; the presented picture is given then.
fn fit_hudless(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    copy: &Arc<HudlessCopy>,
    size: [u32; 2],
    format: DXGI_FORMAT,
) -> Option<Arc<HudlessCopy>> {
    let from = copy.made_for.Format;
    if from == format {
        return Some(copy.clone());
    }
    if !hudless_convertible(from, format) {
        return None;
    }
    let made_for = D3D12_RESOURCE_DESC {
        Format: format,
        Flags: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..copy.made_for
    };
    let fitted = hudless_copy(&made_for)?;
    let _zone = larp_tracy::zone!("frame generation: convert the picture before the HUD");
    // SAFETY: an open list of ours; both textures ours, in `INPUT_REST`,
    // brought to a draw's states and back.
    let drawn = unsafe {
        list.ResourceBarrier(&[
            transition(&copy.texture, INPUT_REST, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE),
            transition(&fitted.texture, INPUT_REST, D3D12_RESOURCE_STATE_RENDER_TARGET),
        ]);
        let drawn = crate::planes::record(host, list, &fitted.texture, size, format, &copy.texture, from, false);
        list.ResourceBarrier(&[
            transition(&copy.texture, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, INPUT_REST),
            transition(&fitted.texture, D3D12_RESOURCE_STATE_RENDER_TARGET, INPUT_REST),
        ]);
        drawn
    };
    if !drawn {
        return None;
    }
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::info!("frame generation: hudless converted {}->{} (said once)", from.0, format.0);
    }
    Some(fitted)
}

/// The state the HUD layer ([`crate::hudlayer`]) is in between the lists
/// that use it: the one it is registered in with AMD's swap chain.
const UI_REST: D3D12_RESOURCE_STATES =
    D3D12_RESOURCE_STATES(D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0 | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0);

/// The HUD layer's target: one, of the picture's size and format (AMD's
/// swap chain copies it at each Present, on the title's queue, before our
/// next frame's list writes it again).
static HUD_LAYER: Mutex<Option<ID3D12Resource>> = Mutex::new(None);

/// The HUD layer's target for pictures of `size` and `format`, made again
/// where it changed (the old one kept until `p`'s lists have run).
fn hud_layer_target(p: &mut Presenting, size: [u32; 2], format: DXGI_FORMAT) -> Option<ID3D12Resource> {
    let mut held_layer = held(&HUD_LAYER);
    if let Some(ui) = held_layer.as_ref() {
        let (desc, _) = describe(ui);
        if desc.Width == u64::from(size[0]) && desc.Height == size[1] && desc.Format == format {
            return Some(ui.clone());
        }
    }
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Alignment: 0,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: Default::default(),
        Flags: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    };
    let made = texture(&desc, UI_REST)?;
    if let Some(old) = held_layer.replace(made.clone()) {
        // The swap chain may still name it: off before it goes.
        crate::fsrfg::register_ui(None);
        p.retire(Box::new(old));
    }
    Some(made)
}

/// TV_UICAPA on AMD's swap chain: the HUD layer `capa` (the title's target's
/// size; RGBA16F, premultiplied, resting in COMMON) copied into a texture
/// of ours that rests in [`UI_REST`] (the state it is registered in) and
/// registered with AMD's swap chain (`crate::fsrfg::register_ui`: premultiplied,
/// double buffered). False: not registered (the caller keeps it as a plane).
fn register_capa_amd(host: &Host, p: &mut Presenting, capa: &crate::resource::HostTexture, size: [u32; 2]) -> bool {
    static MADE: Mutex<Option<ID3D12Resource>> = Mutex::new(None);
    let (desc, _) = describe(&capa.texture);
    if desc.Width != u64::from(size[0]) || desc.Height != size[1] {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(
                capa = format_args!("{}x{}", desc.Width, desc.Height),
                picture = format_args!("{}x{}", size[0], size[1]),
                "TV_UICAPA: la capa no es del tamaño de la imagen; con AMD va como plano (dicho una vez)"
            );
        }
        return false;
    }
    let ui = {
        let mut made = held(&MADE);
        let fits = made.as_ref().is_some_and(|t| {
            let (d, _) = describe(t);
            d.Width == desc.Width && d.Height == desc.Height && d.Format == desc.Format
        });
        if !fits {
            let want = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Alignment: 0,
                Width: desc.Width,
                Height: desc.Height,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: desc.Format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: Default::default(),
                Flags: D3D12_RESOURCE_FLAG_NONE,
            };
            let Some(t) = texture(&want, UI_REST) else { return false };
            if let Some(old) = made.replace(t) {
                crate::fsrfg::register_ui(None);
                p.retire(Box::new(old));
            }
        }
        let Some(t) = made.clone() else { return false };
        t
    };
    let source = capa.texture.clone();
    let copied = p.run(host, |list| {
        // SAFETY: an open list of ours; the layer rests in COMMON between
        // the title's lists (promoted to a copy's read here); ours in UI_REST, left there.
        unsafe {
            list.ResourceBarrier(&[transition(&ui, UI_REST, D3D12_RESOURCE_STATE_COPY_DEST)]);
            list.CopyResource(&ui, &source);
            list.ResourceBarrier(&[transition(&ui, D3D12_RESOURCE_STATE_COPY_DEST, UI_REST)]);
        }
    });
    p.retire(Box::new((ui.clone(), source)));
    copied && crate::fsrfg::register_ui(Some(&ui))
}

/// What XeSS frame generation ([`crate::xefg`]) takes of the frame the title presents next.
pub(crate) struct XefgInputs {
    pub(crate) depth: ID3D12Resource,
    pub(crate) vectors: ID3D12Resource,
    pub(crate) vectors_size: [u32; 2],
    pub(crate) vectors_scale: [f32; 2],
    pub(crate) jitter: [f32; 2],
    pub(crate) reset: bool,
    pub(crate) depth_inverted: bool,
    pub(crate) vectors_jittered: bool,
    pub(crate) vectors_at_output: bool,
    pub(crate) camera: Option<([[f32; 4]; 4], [[f32; 4]; 4])>,
}

/// What neural rendering ([`crate::dlss::nr`]) reads of the frame the title
/// presents next.
pub(crate) struct NrInputs {
    pub(crate) depth: ID3D12Resource,
    pub(crate) vectors: ID3D12Resource,
    /// The part of the depth texture the frame uses.
    pub(crate) render: [u32; 2],
    /// The part of the motion vector texture the frame uses.
    pub(crate) vectors_size: [u32; 2],
    pub(crate) vectors_scale: [f32; 2],
    pub(crate) reset: bool,
    pub(crate) depth_inverted: bool,
    /// Which dispatch they are of ([`Inputs::serial`]).
    pub(crate) serial: u64,
    /// The share of the copies: kept until the list that names them has
    /// run, or the pool writes them again.
    pub(crate) hold: Box<dyn std::any::Any + Send>,
}

/// The inputs of the last frame submitted, for neural rendering, which
/// runs at the present before any generator or Frame Warp: left where they
/// are, for the generator or warp that takes them at the same present, and
/// taken where none will (so a reset no present took is not counted
/// twice). Our copies rest in [`INPUT_REST`] between lists.
pub(crate) fn peek_for_nr(epoch: u64) -> Option<NrInputs> {
    let taken_later = crate::xefg::presents()
        || wanted().1 != 0
        || generated_each() != 0
        || crate::framewarp::active();
    read_nr(&mut held(&SUBMITTED), taken_later, |i| {
        if i.nr_epoch != epoch {
            return None;
        }
        Some(NrInputs {
            depth: i.copies.depth.clone(),
            vectors: i.copies.vectors.clone(),
            render: i.render,
            vectors_size: i.vectors_size,
            vectors_scale: i.vectors_scale,
            reset: i.reset,
            depth_inverted: i.depth_inverted,
            serial: i.serial,
            hold: Box::new(i.copies.clone()),
        })
    })
}

// Preserve both the input and an explicit miss for a later consumer.
// In particular take_submitted must still notify Frame Warp on a miss.
fn read_nr<T, R>(submitted: &mut Option<Option<T>>, shared: bool, read: impl FnOnce(&T) -> Option<R>) -> Option<R> {
    let result = submitted.as_ref().and_then(Option::as_ref).and_then(read);
    if !shared {
        *submitted = None;
    }
    result
}

pub(crate) fn release_nr_inputs() {
    if !wants_inputs() && wanted().1 == 0 {
        forget_inputs();
        // Other references on recorded or submitted lists still own their
        // resources until the corresponding fences pass.
        held(&COPIES).clear();
    }
}

/// The inputs of the last frame submitted, taken. Our copies rest in [`INPUT_REST`] between lists.
pub(crate) fn take_for_xefg() -> Option<XefgInputs> {
    let i = take_submitted()?;
    let camera = i
        .camera
        .as_ref()
        .and_then(|c| View::of(c, &i))
        .map(|v| (single(&v.from_world), single(&v.to_clip)));
    Some(XefgInputs {
        depth: i.copies.depth.clone(),
        vectors: i.copies.vectors.clone(),
        vectors_size: i.vectors_size,
        vectors_scale: i.vectors_scale,
        jitter: i.jitter,
        reset: i.reset,
        depth_inverted: i.depth_inverted,
        vectors_jittered: i.vectors_jittered,
        vectors_at_output: i.vectors_at_output,
        camera,
    })
}

/// Takes the submitted upscaler depth + camera inputs for Reflex 2 Frame Warp
/// when frame generation is not consuming them.
pub(crate) fn take_for_framewarp() -> Option<crate::framewarp::WarpFrameInputs> {
    let i = take_submitted()?;
    let view = i.camera.as_ref().and_then(|c| View::of(c, &i))?;
    Some(crate::framewarp::WarpFrameInputs {
        depth: i.copies.depth.clone(),
        depth_size: i.render,
        depth_inverted: i.depth_inverted,
        reset: i.reset,
        view,
        consumed: i.consumed,
    })
}

/// Warped HUDless texture produced inside `streamline_frame` when Frame Warp is
/// active alongside DLSS FG / MFG-Unlocker, consumed immediately by `host::present`
/// so Streamline's `HUDLessColor` tag and the swapchain backbuffer stay identical.
static SL_WARPED: Mutex<Option<ID3D12Resource>> = Mutex::new(None);

pub(crate) fn take_streamline_warped() -> Option<ID3D12Resource> {
    held(&SL_WARPED).take()
}

/// The state our input copies rest in between lists.
pub(crate) const XEFG_INPUT_STATE: D3D12_RESOURCE_STATES = INPUT_REST;

type M4 = [[f64; 4]; 4];

fn mul(a: &M4, b: &M4) -> M4 {
    let mut out = [[0.0; 4]; 4];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = (0..4).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    out
}

fn single(m: &M4) -> [[f32; 4]; 4] {
    m.map(|row| row.map(|v| v as f32))
}

/// A camera as the feature wants it. Vectors are rows and a matrix stands
/// to their right, as in the title: translation in the fourth row.
#[derive(Clone, Copy)]
pub(crate) struct View {
    /// Camera space to the world, and back.
    pub(crate) to_world: M4,
    pub(crate) from_world: M4,
    /// Camera space to clip space without jitter, and back.
    pub(crate) to_clip: M4,
    pub(crate) from_clip: M4,
    pub(crate) near: f32,
    pub(crate) far: f32,
    /// Radians.
    pub(crate) fov: f32,
    pub(crate) aspect: f32,
}

impl View {
    /// From the title's camera, if it is one: finite, its axes of length
    /// one and at right angles, and its projection the one the dispatch
    /// names.
    fn of(camera: &Camera, inputs: &Inputs) -> Option<View> {
        let m = camera.matrix;
        let axis = |i: usize| [f64::from(m[i][0]), f64::from(m[i][1]), f64::from(m[i][2])];
        let (right, up, back, at) = (axis(0), axis(1), axis(2), axis(3));
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let all = [right, up, back, at];
        if !all.iter().flatten().all(|v| v.is_finite()) {
            return None;
        }
        let unit = |a: [f64; 3]| (dot(a, a) - 1.0).abs() < 0.02;
        let square = |a: [f64; 3], b: [f64; 3]| dot(a, b).abs() < 0.02;
        if !(unit(right) && unit(up) && unit(back) && square(right, up) && square(up, back) && square(back, right)) {
            return None;
        }
        // Whichever way round the record has them (the title swaps the
        // dispatch's two when its depth is inverted).
        let (near, far) = (f64::from(camera.near.min(camera.far)), f64::from(camera.near.max(camera.far)));
        let fov = f64::from(camera.fov_degrees).to_radians();
        let aspect = f64::from(camera.aspect);
        if !(near > 0.0 && far > near && far.is_finite() && fov > 0.01 && fov < 3.1 && aspect > 0.1 && aspect < 10.0) {
            return None;
        }
        // The dispatch's planes and field of view come from this record.
        let (least, most) = (f64::from(inputs.planes[0].min(inputs.planes[1])), f64::from(inputs.planes[0].max(inputs.planes[1])));
        let close = |a: f64, b: f64| (a - b).abs() <= 1e-3 * a.abs().max(b.abs());
        if !(close(near, least) && close(far, most) && close(fov, f64::from(inputs.fov))) {
            return None;
        }
        let to_world = [
            [right[0], right[1], right[2], 0.0],
            [up[0], up[1], up[2], 0.0],
            [back[0], back[1], back[2], 0.0],
            [at[0], at[1], at[2], 1.0],
        ];
        // The inverse of a rotation and a translation.
        let from_world = [
            [right[0], up[0], back[0], 0.0],
            [right[1], up[1], back[1], 0.0],
            [right[2], up[2], back[2], 0.0],
            [-dot(at, right), -dot(at, up), -dot(at, back), 1.0],
        ];
        // The camera looks down its negative third axis; depth runs from 0
        // at the near plane to 1 at the far one, or the other way round.
        let (sx, sy) = (1.0 / ((fov / 2.0).tan() * aspect), 1.0 / (fov / 2.0).tan());
        let (a, b) = if inputs.depth_inverted {
            (near / (far - near), near * far / (far - near))
        } else {
            (far / (near - far), near * far / (near - far))
        };
        let to_clip = [[sx, 0.0, 0.0, 0.0], [0.0, sy, 0.0, 0.0], [0.0, 0.0, a, -1.0], [0.0, 0.0, b, 0.0]];
        let from_clip = [[1.0 / sx, 0.0, 0.0, 0.0], [0.0, 1.0 / sy, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0 / b], [0.0, 0.0, -1.0, a / b]];
        Some(View { to_world, from_world, to_clip, from_clip, near: near as f32, far: far as f32, fov: fov as f32, aspect: aspect as f32 })
    }

    /// This camera's clip space to `other`'s.
    pub(crate) fn clip_to_clip_of(&self, other: &View) -> M4 {
        mul(&mul(&mul(&self.from_clip, &self.to_world), &other.from_world), &other.to_clip)
    }

    // On a reset both transforms must use the current camera, even if a
    // previous present left a view behind (vaststudios #672, e52c97c1).
    fn set_history(&self, constants: &mut crate::streamline::Constants, earlier: Option<&View>, reset: bool) -> bool {
        let previous = earlier.filter(|_| !reset);
        let before = previous.unwrap_or(self);
        constants.clip_to_prev_clip = single(&self.clip_to_clip_of(before));
        constants.prev_clip_to_clip = single(&before.clip_to_clip_of(self));
        constants.reset = u8::from(previous.is_none());
        previous.is_none()
    }

    /// The camera in the world: its right, up and forward axes and its
    /// position.
    fn axes(&self) -> [[f32; 3]; 4] {
        let row = |i: usize, sign: f64| [0, 1, 2].map(|j| (self.to_world[i][j] * sign) as f32);
        [row(0, 1.0), row(1, 1.0), row(2, -1.0), row(3, 1.0)]
    }
}

/// A list of ours and its allocator, and our fence's value behind its
/// last run.
struct OwnList {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    sent: u64,
}

/// The pictures of ours a frame goes through: the title's own, kept until
/// it is shown, and the generated ones; and our copies of the planes the
/// title lays over its picture, each with the format it is read in.
struct Pictures {
    kept: ID3D12Resource,
    generated: Vec<ID3D12Resource>,
    over: Vec<(ID3D12Resource, DXGI_FORMAT)>,
    made_for: (u32, u32, i32),
    /// Width, height and format of each of the title's planes over it.
    over_for: Vec<(u64, u32, i32)>,
}

/// What FSR's context is made for: one is made again when any of it
/// changes.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Made {
    /// The pictures' width, height and format.
    picture: (u32, u32, i32),
    render: [u32; 2],
    /// FSR's creation flags ([`crate::fsrfg::flags`]).
    flags: u32,
}

/// FSR's context, AMD's runtime's, and what it was made for.
struct Feature {
    context: crate::fsrfg::Context,
    made_for: Made,
}

/// One of our pictures to show.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Generated(usize),
    Kept,
}

/// Everything the presenting side has, under one lock: the thread that
/// presents the title's frames and [`pacer`] take turns.
struct Presenting {
    swap_chain: IDXGISwapChain3,
    /// The size and format of the swap chain's buffers.
    window: ([u32; 2], DXGI_FORMAT),
    fence: ID3D12Fence,
    /// The value last signalled behind a list of ours.
    sent: u64,
    lists: Vec<OwnList>,
    pictures: Option<Arc<Pictures>>,
    feature: Option<Arc<Feature>>,
    /// What a feature that could not be made was asked for: not asked again.
    refused: Option<Made>,
    warp_field: Option<crate::framewarp::field::Field>,
    field_refused: bool,
    /// Things lists of ours name, each until our fence passes its value.
    retiring: Vec<(u64, Box<dyn std::any::Any + Send>)>,
    /// The pictures still to show of the title's last frame, with their times.
    waiting: VecDeque<(Instant, Shown)>,
    /// The title's last present, and the time between its presents.
    last: Option<Instant>,
    interval: Duration,
    /// TodoVice 67: when our pictures are shown ([`crate::fgpace`]), on a
    /// clock of µs from `epoch`.
    pace: crate::fgpace::Pace,
    epoch: Instant,
    /// TodoVice 67 (`LARP_TV_RITMO`): AMD's pacing; while `ritmo_delta` is
    /// set, each waiting picture goes out that long after `shown_at` (when
    /// the one before it was presented), not at its own time.
    ritmo: crate::fgpace::Ritmo,
    ritmo_delta: Option<Duration>,
    shown_at: Option<Instant>,
    /// The last frame's camera, if the frame before this one was generated to.
    earlier: Option<View>,
    /// The next evaluation starts anew: the frame before it was not given
    /// to the feature.
    anew: bool,
    /// The time between the title's last two presents.
    step: Duration,
    failures: u32,
}

// SAFETY: host objects that are free-threaded (a swap chain, a fence, lists
// used by whoever holds the lock) and plain values.
unsafe impl Send for Presenting {}

static PRESENTING: Mutex<Option<Presenting>> = Mutex::new(None);

/// Told when [`Presenting::waiting`] gains a picture.
static WAITING: Condvar = Condvar::new();

impl Presenting {
    fn new(host: &Host, swap_chain: &IDXGISwapChain3, window: ([u32; 2], DXGI_FORMAT)) -> Option<Presenting> {
        // SAFETY: plain object creation.
        let fence = unsafe { host.device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
        Some(Presenting {
            swap_chain: swap_chain.clone(),
            window,
            fence,
            sent: 0,
            lists: Vec::new(),
            pictures: None,
            feature: None,
            refused: None,
            warp_field: None,
            field_refused: false,
            retiring: Vec::new(),
            waiting: VecDeque::new(),
            last: None,
            interval: Duration::from_micros(33_333),
            pace: crate::fgpace::Pace::default(),
            epoch: Instant::now(),
            ritmo: crate::fgpace::Ritmo::default(),
            ritmo_delta: None,
            shown_at: None,
            earlier: None,
            anew: true,
            step: Duration::from_micros(33_333),
            failures: 0,
        })
    }

    fn reap(&mut self) -> u64 {
        // SAFETY: our fence.
        let finished = unsafe { self.fence.GetCompletedValue() };
        self.retiring.retain(|(value, _)| *value > finished);
        finished
    }

    /// Records with `record` into a list of ours whose last run has
    /// finished (a new one if none has), runs it on the graphics queue and
    /// signals our fence behind it. False if there was no list or it did
    /// not run.
    fn run(&mut self, host: &Host, record: impl FnOnce(&ID3D12GraphicsCommandList)) -> bool {
        let finished = self.reap();
        let index = match self.lists.iter().position(|l| l.sent <= finished) {
            Some(i) => i,
            None => {
                // SAFETY: plain object creation.
                let made = unsafe {
                    (|| -> windows::core::Result<OwnList> {
                        let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                        let list: ID3D12GraphicsCommandList =
                            host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                        list.Close()?;
                        Ok(OwnList { allocator, list, sent: 0 })
                    })()
                };
                match made {
                    Ok(list) => {
                        self.lists.push(list);
                        self.lists.len() - 1
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "frame generation: no host list");
                        return false;
                    }
                }
            }
        };
        let own = &mut self.lists[index];
        // SAFETY: the list's last run has finished and `record` records into an open list.
        let recorded = unsafe {
            (|| -> windows::core::Result<()> {
                own.allocator.Reset()?;
                own.list.Reset(&own.allocator, None)?;
                record(&own.list);
                own.list.Close()
            })()
        };
        if let Err(error) = recorded {
            tracing::warn!(%error, "frame generation: a list of ours did not record");
            return false;
        }
        // The queue may have accepted the list before signaling failed.
        // Its resources cannot be reclaimed without a completion fence.
        if let Err(error) = host.run_own(&own.list, &self.fence, self.sent + 1) {
            crate::host::fail(format_args!("frame generation: a submitted list could not be tracked ({error})"));
        }
        self.sent += 1;
        own.sent = self.sent;
        true
    }

    /// Keeps `thing` until the list of ours run last has finished.
    fn retire(&mut self, thing: Box<dyn std::any::Any + Send>) {
        self.retiring.push((self.sent, thing));
    }

    /// Shows one of our pictures: put into the swap chain's buffer on a
    /// list of ours, with the planes over it, then presented.
    fn show(&mut self, host: &Host, shown: Shown) {
        let Some(pictures) = self.pictures.clone() else { return };
        let source = match shown {
            Shown::Kept => &pictures.kept,
            Shown::Generated(i) => &pictures.generated[i],
        };
        // SAFETY: our swap chain.
        let back = unsafe {
            let index = self.swap_chain.GetCurrentBackBufferIndex();
            self.swap_chain.GetBuffer::<ID3D12Resource>(index)
        };
        let Ok(back) = back else { return };
        let (size, format) = self.window;
        // Copied where it has the window's size, drawn stretched where not.
        let whole = [pictures.made_for.0, pictures.made_for.1] == size;
        // The layer's panel over the picture, if one shows: its buffer.
        let mut panel = None;
        let ran = self.run(host, |list| {
            let mut state = D3D12_RESOURCE_STATE_PRESENT;
            let to = |state: &mut D3D12_RESOURCE_STATES, next: D3D12_RESOURCE_STATES| {
                if *state != next {
                    // SAFETY: an open list of ours and the swap chain's
                    // current buffer, in the state the list left it in.
                    unsafe { list.ResourceBarrier(&[transition(&back, *state, next)]) };
                    *state = next;
                }
            };
            // SAFETY: an open list of ours, the swap chain's current buffer
            // and textures of ours in their states of rest.
            unsafe {
                if whole {
                    to(&mut state, D3D12_RESOURCE_STATE_COPY_DEST);
                    list.CopyResource(&back, source);
                }
                if !whole || !pictures.over.is_empty() {
                    to(&mut state, D3D12_RESOURCE_STATE_RENDER_TARGET);
                    if !whole {
                        crate::planes::record(host, list, &back, size, format, source, DXGI_FORMAT(pictures.made_for.2), false);
                    }
                    for (plane, viewed) in &pictures.over {
                        crate::planes::record(host, list, &back, size, format, plane, *viewed, true);
                    }
                }
                if crate::overlay::shown() {
                    to(&mut state, D3D12_RESOURCE_STATE_COPY_DEST);
                    panel = crate::overlay::record(host, list, &back, format, size[0], size[1]);
                }
                to(&mut state, D3D12_RESOURCE_STATE_PRESENT);
            }
        });
        if let Some(panel) = panel {
            // Until that list has run (or at once, if it did not).
            self.retire(Box::new(panel));
        }
        if ran {
            // As AMD's presenter thread: the time taken just before Present.
            self.shown_at = Some(Instant::now());
            self.present();
        }
    }

    fn present(&self) {
        let _zone = larp_tracy::zone!("frame generation: swap chain Present");
        let (sync_interval, flags) = crate::host::present_params();
        // SAFETY: our swap chain, whose current buffer a list on the queue writes.
        crate::host::presented(unsafe { self.swap_chain.Present(sync_interval, flags) });
        PRESENTED.fetch_add(1, Relaxed);
        // TodoVice 67: the time between every picture shown with frame
        // generation (the title's and the generated), for the report.
        let now = Instant::now();
        let mut s = held(&INTERVALS);
        if let Some(last) = s.0.replace(now) {
            let ms = now.duration_since(last).as_secs_f32() * 1000.0;
            if s.1.len() < 4096 {
                s.1.push(ms);
            }
        }
    }

    /// The title's next frame is here: of what still waits, the generated
    /// pictures are let go and the title's own picture is shown now.
    fn catch_up(&mut self, host: &Host) {
        while let Some((_, shown)) = self.waiting.pop_front() {
            match shown {
                Shown::Generated(_) => {
                    DROPPED.fetch_add(1, Relaxed);
                }
                Shown::Kept => {
                    LATE.fetch_add(1, Relaxed);
                    self.show(host, Shown::Kept);
                }
            }
        }
    }

    /// Waits until every list of ours has run (bounded: a removed device
    /// never signals).
    fn wait(&self) {
        let until = Instant::now() + Duration::from_secs(2);
        // SAFETY: our fence.
        while unsafe { self.fence.GetCompletedValue() } < self.sent && Instant::now() < until {
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    /// Our pictures for a frame of this size and format, with `count`
    /// generated ones, and our copies for the planes `over` it.
    fn pictures_for(&mut self, size: [u32; 2], format: DXGI_FORMAT, count: usize, over: &[Over]) -> Option<Arc<Pictures>> {
        let key = (size[0], size[1], format.0);
        let (over_descs, over_for): (Vec<_>, Vec<_>) = over.iter().map(|plane| describe(&plane.0.texture)).unzip();
        if let Some(p) =
            self.pictures.as_ref().filter(|p| p.made_for == key && p.generated.len() == count && p.over_for == over_for)
        {
            return Some(p.clone());
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size[0]),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let kept = texture(&desc, PICTURE_REST)?;
        let generated = (0..count).map(|_| texture(&desc, PICTURE_REST)).collect::<Option<Vec<_>>>()?;
        // As the title's, less what only its own use needs: a copy is
        // written by copies and read by the draw.
        let over = over_descs
            .into_iter()
            .zip(over)
            .map(|(mut desc, plane)| {
                desc.Alignment = 0;
                desc.Flags = D3D12_RESOURCE_FLAG_NONE;
                Some((texture(&desc, OVER_REST)?, plane.1))
            })
            .collect::<Option<Vec<_>>>()?;
        let made = Arc::new(Pictures { kept, generated, over, made_for: key, over_for });
        if let Some(old) = self.pictures.replace(made.clone()) {
            self.retire(Box::new(old));
        }
        Some(made)
    }
}

/// Makes FSR's context for `made`.
fn make_feature(made: Made) -> Option<Feature> {
    let _zone = larp_tracy::zone!("frame generation: make the feature");
    let (picture, render) = (made.picture, made.render);
    // (What the context takes of the card is in no pool of the account:
    // the system's figures around its making say it.)
    let memory = |when| {
        if let Some(host) = crate::host::host() {
            host.log_video_memory(when);
        }
    };
    memory("right before the frame generation feature is made");
    let context = crate::fsrfg::Context::make([picture.0, picture.1], DXGI_FORMAT(picture.2), render, made.flags);
    memory("right after the frame generation feature is made");
    let context = match context {
        Ok(context) => context,
        Err(why) => {
            tracing::error!(
                picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
                render = format_args!("{}x{}", render[0], render[1]),
                flags = format_args!("{:#x}", made.flags),
                "FSR frame generation: {why}; the title's frames are presented as they are"
            );
            return None;
        }
    };
    FEATURES.fetch_add(1, Relaxed);
    *held(&FSR_RUNS) = Some(context.provider.clone());
    tracing::info!(
        picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
        render = format_args!("{}x{}", render[0], render[1]),
        flags = format_args!("{:#x}", made.flags),
        version = %context.provider,
        card_memory_mb = context.memory / (1 << 20),
        "FSR frame generation: context made"
    );
    Some(Feature { context, made_for: made })
}

/// A plane the title lays over its picture (a title texture's host copy)
/// and the format it is read in.
pub(crate) type Over<'a> = (&'a crate::resource::HostTexture, DXGI_FORMAT);

/// `generator` goes off at the title's next present ([`switch`]) and stays
/// off: what failed would fail again.
fn give_up(generator: Generator, why: std::fmt::Arguments) {
    if GAVE_UP[generator.index()].set(why.to_string()).is_ok() {
        let after = if ASKED_GENERATOR.load(Relaxed) == 0 {
            "the other generator takes over where it can"
        } else {
            "the title's frames are presented as they are"
        };
        tracing::error!("{} frame generation is off for the rest of the run: {why}; {after}", generator.name());
    }
}

/// Inputs gathered so far are let go: no present takes them.
fn forget_inputs() {
    // Changing generators must not discard queued NR or shared warp guides.
    if crate::dlss::nr::epoch() != 0 {
        return;
    }
    {
        let mut pending = held(&PENDING);
        pending.clear();
        PENDING_ANY.store(false, Relaxed);
        *held(&SUBMITTED) = None;
    }
    held(&COPIES).retain(|copies| Arc::strong_count(copies) > 1);
}

/// Releases stopped FSR state only after its last submitted list finishes.
fn drop_finished(presenting: &mut Option<Presenting>) {
    if presenting.as_mut().is_some_and(|p| p.reap() >= p.sent) {
        *presenting = None;
    }
}

/// Takes up `wanted`, the generator and count asked for, at this present
/// of the title's where they are not the ones in use (the module's comment
/// says what each change does); the count in use after.
fn switch(
    presenting: &mut Option<Presenting>,
    host: &Host,
    swap_chain: &IDXGISwapChain3,
    window: ([u32; 2], DXGI_FORMAT),
    (generator, wanted): (Generator, u32),
) -> u32 {
    let current = generated_each();
    if wanted == current && (wanted == 0 || running() == Some(generator)) {
        return current;
    }
    if wanted == 0 {
        if let Some(p) = presenting.as_mut() {
            // Show the last frame's own picture before the caller presents this one.
            p.catch_up(host);
            // TodoVice 67: AMD's swap chain stops generating before the
            // title's presents go the plain way (switch guard).
            if let Some(feature) = p.feature.as_ref() {
                feature.context.unlink_swap_chain();
            }
        }
        drop_finished(presenting);
        forget_inputs();
        GENERATED_EACH.store(0, Relaxed);
        RUNNING.store(0, Relaxed);
        tracing::info!("frame generation: off; the title's frames are presented as they are");
        return 0;
    }
    match presenting {
        Some(p) => {
            p.anew = true;
            p.earlier = None;
            p.failures = 0;
        }
        None => {
            // Of frames before it was on, and maybe of one long before.
            forget_inputs();
            let Some(made) = Presenting::new(host, swap_chain, window) else {
                give_up(generator, format_args!("no fence"));
                return 0;
            };
            *presenting = Some(made);
            static PACER: Once = Once::new();
            PACER.call_once(|| {
                let _ = std::thread::Builder::new().name("larp-frame-pacer".into()).spawn(pacer);
            });
        }
    }
    GENERATED_EACH.store(wanted, Relaxed);
    RUNNING.store(generator.index() as u32 + 1, Relaxed);
    tracing::info!(
        generated_each = wanted,
        "{} frame generation: on, {wanted} generated to each frame of the title ({}x)",
        generator.name(),
        wanted + 1
    );
    wanted
}

/// The title presents `shown` (a title texture's host copy of `size`)
/// with the planes `over` it, in a window of `window`; `format` is the
/// swap chain's, which fits `shown`. True: its picture is shown by us,
/// after the frames generated before it. False: the caller presents it as
/// it always did (`plain`: it has to, the frame is read back at once), and
/// nothing of ours waits to be shown.
pub(crate) fn present(
    host: &Host,
    swap_chain: &IDXGISwapChain3,
    shown: &crate::resource::HostTexture,
    over: &[Over],
    size: [u32; 2],
    window: [u32; 2],
    format: DXGI_FORMAT,
    plain: bool,
) -> bool {
    // Taken at every present, so a copy is never given to a later one.
    let composite = take_hudless(size, format);
    // VODKA 0.7.7 (#2918): Frame Warp's direct-queue timing is harvested here.
    crate::framewarp::finish_direct(host);
    if crate::xefg::presents() {
        // Intel's swap chain generates (`crate::xefg`): one generator at a time.
        return false;
    }
    let target = wanted();
    // TodoVice 67: on AMD's swap chain (`LARP_TV_FSR_SWAPCHAIN=1`) Streamline
    // has no proxy: DLSS-G cannot generate there.
    if target.0 == Generator::Dlss && target.1 != 0 && crate::fsrfg::is_amd_swap_chain(swap_chain) {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(
                "frame generation: DLSS-G asked on AMD's FSR swap chain (made because FSR was chosen at start; LARP_TV_FSR_SWAPCHAIN=0 avoids it); restart the game for DLSS-G, not available \
                 there, choose FSR frame generation (said once)"
            );
        }
        let mut presenting = held(&PRESENTING);
        if running() == Some(Generator::Fsr) {
            switch(&mut presenting, host, swap_chain, (window, format), (Generator::Fsr, 0));
        } else {
            drop_finished(&mut presenting);
        }
        return false;
    }
    // DLSS: Streamline generates, presents and paces.
    if target.0 == Generator::Dlss {
        {
            // The layer's own generation (FSR's) goes off first.
            let mut presenting = held(&PRESENTING);
            if running() == Some(Generator::Fsr) {
                switch(&mut presenting, host, swap_chain, (window, format), (Generator::Fsr, 0));
            } else {
                drop_finished(&mut presenting);
            }
        }
        return streamline_frame(host, swap_chain, shown, over, size, window, format, plain, target.1, composite);
    }
    // FSR, shown by the layer; Streamline's goes off first.
    if SL_EACH.load(Relaxed) != 0 {
        streamline_off();
    } else if crate::streamline::active() && let Some(side) = held(&SL_SIDE).as_mut() {
        side.reap();
    }
    let mut presenting = held(&PRESENTING);
    if target.1 == 0 && generated_each() == 0 {
        drop_finished(&mut presenting);
        return false;
    }
    let _zone = larp_tracy::zone!("frame generation: present");
    let each = switch(&mut presenting, host, swap_chain, (window, format), target);
    if each == 0 {
        return false;
    }
    let generator = target.0;
    if crate::framewarp::active() {
        // FSR FG takes no distortion field, and this path records no warp.
        crate::framewarp::note(crate::framewarp::WarpState::BlockedByFg);
    }
    let Some(p) = presenting.as_mut() else { return false };
    if p.swap_chain != *swap_chain {
        p.swap_chain = swap_chain.clone();
    }
    // What still waits is shown in the window as it was when it was made.
    p.catch_up(host);
    // Even a present with no captured inputs must free finished slots.
    p.reap();
    p.window = (window, format);
    TITLE_FRAMES.fetch_add(1, Relaxed);
    let now = Instant::now();
    if let Some(last) = p.last.replace(now) {
        p.step = now.duration_since(last);
        crate::frame::real_step(p.step);
        // Half the last step and half the one before: one long frame does
        // not double the next frame's steps.
        let step = p.step.clamp(Duration::from_millis(4), Duration::from_millis(100));
        p.interval = (p.interval + step) / 2;
    }
    let inputs = take_submitted();
    // Why this frame is presented as it is, if it is.
    let aside = |p: &mut Presenting, counter: &AtomicU64| {
        counter.fetch_add(1, Relaxed);
        // TodoVice 67: AMD's swap chain generates nothing to a frame the
        // context was not given.
        if let Some(feature) = p.feature.as_ref() {
            feature.context.pause_swap_chain();
            // TV_UICAPA: the caller lays the HUD layer over this frame
            // itself; AMD must not composite it a second time.
            crate::fsrfg::register_ui(None);
        }
        p.pace.reset();
        p.anew = true;
        p.earlier = None;
        false
    };
    if plain {
        return aside(p, &STEPPED_ASIDE);
    }
    let Some(inputs) = inputs else { return aside(p, &NO_INPUTS) };
    let Some(view) = inputs.camera.as_ref().and_then(|camera| View::of(camera, &inputs)) else {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(
                camera = ?inputs.camera,
                planes = ?inputs.planes,
                fov = inputs.fov,
                "frame generation: the title's viewport record is not the camera of its upscaler dispatch (no \
                 record, axes not of length one and at right angles, or other planes or field of view); such frames \
                 are presented as they are (said once; counted)"
            );
        }
        return aside(p, &NO_CAMERA);
    };
    {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::debug!(
                camera = ?inputs.camera,
                render = format_args!("{}x{}", inputs.render[0], inputs.render[1]),
                motion_vectors = format_args!("{}x{} scale {} {}", inputs.vectors_size[0], inputs.vectors_size[1], inputs.vectors_scale[0], inputs.vectors_scale[1]),
                jitter = format_args!("{} {}", inputs.jitter[0], inputs.jitter[1]),
                depth_inverted = inputs.depth_inverted,
                picture = format_args!("{}x{} format {}", size[0], size[1], format.0),
                window = format_args!("{}x{}", window[0], window[1]),
                planes_over = over.len(),
                "frame generation: the first frame with inputs"
            );
        }
    }
    let failed = &FAILED[generator.index()];
    let picture = (size[0], size[1], format.0);
    let wanted = Made {
        picture,
        render: inputs.render,
        flags: crate::fsrfg::flags(inputs.depth_inverted, inputs.vectors_jittered, inputs.vectors_at_output, format),
    };
    if p.refused == Some(wanted) {
        return aside(p, failed);
    }
    // TodoVice 67: AMD's swap chain generates into its own pictures.
    let amd = crate::fsrfg::is_amd_swap_chain(&p.swap_chain);
    // TodoVice 67 (TV_UICAPA): on AMD's swap chain the HUD drawn into its
    // own layer (`crate::tv_uicapa`) is copied into a texture of ours and
    // registered with AMD, which composites it over the real and the
    // generated frames; the picture given (the title's target) has no HUD.
    // Refused: the layer stays a plane over the back buffer and nothing is
    // generated to this frame (the HUD would move with the scene).
    let capa_amd = amd && crate::tv_uicapa::on() && !crate::hdr::hdr_active();
    let mut capa_registrada = false;
    let sin_capa: Vec<Over>;
    let over: &[Over] = match capa_amd.then(|| over.iter().position(|o| crate::tv_uicapa::es_capa(o.0))).flatten() {
        Some(i) => {
            let capa = over[i].0;
            capa_registrada = register_capa_amd(host, &mut *p, capa, size);
            if capa_registrada {
                sin_capa = over.iter().enumerate().filter(|&(j, _)| j != i).map(|(_, o)| *o).collect();
                &sin_capa
            } else {
                over
            }
        }
        None => {
            if capa_amd {
                // No HUD this frame (nothing drawn into the layer).
                crate::fsrfg::register_ui(None);
            }
            over
        }
    };
    let capa_horneada = capa_amd && !capa_registrada && over.iter().any(|o| crate::tv_uicapa::es_capa(o.0));
    let Some(pictures) = p.pictures_for(size, format, if amd { 0 } else { each as usize }, over) else {
        give_up(generator, format_args!("no textures for the generated frames"));
        return aside(p, failed);
    };
    let reset = p.anew || inputs.reset || p.earlier.is_none();
    let mut feature = p.feature.clone().filter(|f| f.made_for == wanted);
    let mut made = None;
    // Why the generation failed, if it did.
    let mut failure: Option<String> = None;
    let swap_chain = p.swap_chain.as_raw();
    // The real time since the title's last present (frameTimeDelta).
    let frame_ms = p.step.as_secs_f32() * 1000.0;
    if amd && feature.is_none() {
        // A context made again: the old one off AMD's swap chain first.
        if let Some(old) = p.feature.as_ref() {
            old.context.unlink_swap_chain();
        }
    }
    let mut fitted: Option<Arc<HudlessCopy>> = None;
    // TodoVice 67: on AMD's swap chain the HUD goes as a layer of its own
    // (`crate::hudlayer`): drawn here, registered before the Present.
    // The old difference layer only without TV_UICAPA.
    let layer_wanted = amd && !capa_amd && crate::hudlayer::wanted();
    if layer_wanted && composite.is_none() {
        // TodoVice 67: no HUD-less copy this frame (the composite was not
        // caught): its picture has the HUD in it and AMD's swap chain would
        // move it with the scene (doubled letters). Presented as it is,
        // nothing generated to it; the next frame starts anew.
        crate::hudlayer::note(crate::hudlayer::Frame::NoHudless);
        return aside(p, &NO_HUD_LAYER);
    }
    let ui = if layer_wanted { hud_layer_target(&mut *p, size, format) } else { None };
    let mut layered = false;
    let ran = p.run(host, |list| {
        fitted = composite.as_ref().and_then(|c| fit_hudless(host, list, c, size, format));
        if feature.is_none() {
            made = Some(make_feature(wanted).map(Arc::new));
            feature = made.clone().flatten();
        }
        // SAFETY: an open list of ours; the title's textures, read where
        // the layouts they have hold a copy's read or bracketed to where
        // one does (`crate::barriers::bracket`); our pictures and copies in
        // their states of rest, which they are left in.
        unsafe {
            let (mut read, mut unread) = crate::barriers::bracket(shown, crate::barriers::ACCESS_COPY_SOURCE);
            for plane in over {
                let (there, from) = crate::barriers::bracket(plane.0, crate::barriers::ACCESS_COPY_SOURCE);
                read.extend(there);
                unread.extend(from);
            }
            crate::barriers::record_textures(list, &read);
            list.ResourceBarrier(&[transition(&pictures.kept, PICTURE_REST, D3D12_RESOURCE_STATE_COPY_DEST)]);
            list.CopyResource(&pictures.kept, &shown.texture);
            for ((ours, _), plane) in pictures.over.iter().zip(over) {
                list.ResourceBarrier(&[transition(ours, OVER_REST, D3D12_RESOURCE_STATE_COPY_DEST)]);
                list.CopyResource(ours, &plane.0.texture);
                list.ResourceBarrier(&[transition(ours, D3D12_RESOURCE_STATE_COPY_DEST, OVER_REST)]);
            }
            crate::barriers::record_textures(list, &unread);
            list.ResourceBarrier(&[transition(
                &pictures.kept,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
            if let (Some(ui), Some(h), true) = (ui.as_ref(), fitted.as_ref(), feature.is_some()) {
                // The layer: the picture where it differs from the HUD-less
                // copy (both of `size` and `format`: `take_hudless`,
                // `fit_hudless`). The back buffer gets the copy after a
                // generation that succeeded (below).
                let both = D3D12_RESOURCE_STATES(
                    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0 | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0,
                );
                list.ResourceBarrier(&[
                    transition(&pictures.kept, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, both),
                    transition(&h.texture, INPUT_REST, both),
                    transition(ui, UI_REST, D3D12_RESOURCE_STATE_RENDER_TARGET),
                ]);
                layered = crate::hudlayer::record(host, list, ui, size, format, &pictures.kept, &h.texture);
                list.ResourceBarrier(&[
                    transition(&pictures.kept, both, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
                    transition(&h.texture, both, INPUT_REST),
                    transition(ui, D3D12_RESOURCE_STATE_RENDER_TARGET, UI_REST),
                ]);
            }
            if let Some(feature) = &feature {
                let to_write: Vec<_> = pictures
                    .generated
                    .iter()
                    .map(|g| transition(g, PICTURE_REST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS))
                    .collect();
                if !to_write.is_empty() {
                    list.ResourceBarrier(&to_write);
                }
                let [right, up, forward, position] = view.axes();
                let frame = crate::fsrfg::Frame {
                    swap_chain,
                    depth: &inputs.copies.depth,
                    vectors: &inputs.copies.vectors,
                    picture: &pictures.kept,
                    // With the layer the back buffer is the HUD-less copy:
                    // nothing of the HUD left to tell apart.
                    hudless: fitted.as_ref().filter(|_| !layered).map(|c| &c.texture),
                    outputs: &pictures.generated,
                    size,
                    format,
                    render: inputs.render,
                    jitter: inputs.jitter,
                    vectors_scale: inputs.vectors_scale,
                    planes: inputs.planes,
                    fov: inputs.fov,
                    frame_ms,
                    reset,
                    position,
                    up,
                    right,
                    forward,
                };
                failure = if amd {
                    feature.context.prepare_for_swap_chain(list, &frame).err()
                } else {
                    feature.context.generate(list, &frame).err()
                };
                let to_show: Vec<_> = pictures
                    .generated
                    .iter()
                    .map(|g| transition(g, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, PICTURE_REST))
                    .collect();
                if !to_show.is_empty() {
                    list.ResourceBarrier(&to_show);
                }
            }
            list.ResourceBarrier(&[transition(&pictures.kept, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, PICTURE_REST)]);
        }
    });
    // What the list names, until it has run.
    p.retire(Box::new((pictures.clone(), inputs.copies.clone(), feature.clone(), composite.clone(), fitted.clone())));
    // NR can release its output on the very next present. Its own fence
    // covers evaluation, while this list has a later, independent fence.
    if shown.rest().is_some() {
        p.retire(Box::new(shown.texture.clone()));
    }
    match made {
        Some(Some(new)) => {
            if let Some(old) = p.feature.replace(new) {
                p.retire(Box::new(old));
            }
        }
        Some(None) => p.refused = Some(wanted),
        None => {}
    }
    if !ran {
        // Nothing of ours ran: the caller's copy shows the frame.
        give_up(generator, format_args!("a list of ours did not run"));
        return aside(p, failed);
    }
    if feature.is_none() || failure.is_some() {
        failed.fetch_add(1, Relaxed);
        if let Some(why) = failure {
            static SAID: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];
            if !SAID[generator.index()].swap(true, Relaxed) {
                tracing::error!(
                    "{} frame generation: {why}; the frame is presented as it is (said once; counted)",
                    generator.name()
                );
            }
            p.failures += 1;
            if p.failures >= FAILURES_TO_GIVE_UP {
                give_up(generator, format_args!("{FAILURES_TO_GIVE_UP} generations failed in a row, the last: {why}"));
            }
        }
        // TodoVice 67: AMD's swap chain generates nothing to it.
        if amd && let Some(feature) = feature.as_ref() {
            feature.context.pause_swap_chain();
        }
        // The title's picture is in ours: shown from there, once.
        p.pace.reset();
        p.anew = true;
        p.earlier = None;
        p.show(host, Shown::Kept);
        return true;
    }
    p.failures = 0;
    p.anew = false;
    p.earlier = Some(view);
    RESETS.fetch_add(u64::from(reset), Relaxed);
    GENERATED[generator.index()].fetch_add(u64::from(each), Relaxed);
    if amd {
        // TodoVice 67: the title's picture into AMD's swap chain's back
        // buffer (with the planes and the panel over it) and presented there:
        // its Present generates the frame before it and shows and paces
        // both. Our pacer is bypassed: nothing waits.
        p.pace.reset();
        // The floor (two refresh periods between the title's presents: one
        // between the pictures AMD shows) and the real shown intervals.
        // The HUD-less copy into the picture shown (the HUD comes back as
        // the layer AMD's swap chain composites over it and over the
        // generated frame); else no layer.
        let mut registered = false;
        if layered && let (Some(ui), Some(h)) = (ui.as_ref(), fitted.as_ref()) {
            let kept = &pictures.kept;
            let copied = p.run(host, |list| {
                // SAFETY: an open list of ours; our textures in their states of rest, left there.
                unsafe {
                    list.ResourceBarrier(&[
                        transition(kept, PICTURE_REST, D3D12_RESOURCE_STATE_COPY_DEST),
                        transition(&h.texture, INPUT_REST, D3D12_RESOURCE_STATE_COPY_SOURCE),
                    ]);
                    list.CopyResource(kept, &h.texture);
                    list.ResourceBarrier(&[
                        transition(kept, D3D12_RESOURCE_STATE_COPY_DEST, PICTURE_REST),
                        transition(&h.texture, D3D12_RESOURCE_STATE_COPY_SOURCE, INPUT_REST),
                    ]);
                }
            });
            p.retire(Box::new((h.clone(), ui.clone())));
            registered = copied && crate::fsrfg::register_ui(Some(ui));
            if copied && !registered {
                // Refused: the picture with its HUD again.
                let shown_texture = shown.texture.clone();
                let _ = p.run(host, |list| {
                    // SAFETY: as above; the title's picture read as in the first list.
                    unsafe {
                        let (read, unread) = crate::barriers::bracket(shown, crate::barriers::ACCESS_COPY_SOURCE);
                        crate::barriers::record_textures(list, &read);
                        list.ResourceBarrier(&[transition(kept, PICTURE_REST, D3D12_RESOURCE_STATE_COPY_DEST)]);
                        list.CopyResource(kept, &shown_texture);
                        list.ResourceBarrier(&[transition(kept, D3D12_RESOURCE_STATE_COPY_DEST, PICTURE_REST)]);
                        crate::barriers::record_textures(list, &unread);
                    }
                });
            }
        }
        if !registered && !capa_amd {
            crate::fsrfg::register_ui(None);
        }
        if capa_horneada {
            // TV_UICAPA: AMD refused the layer; it is a plane over the back
            // buffer this frame: nothing generated to it.
            if let Some(feature) = feature.as_ref() {
                feature.context.pause_swap_chain();
            }
            p.anew = true;
            p.earlier = None;
        }
        if layer_wanted {
            if registered {
                crate::hudlayer::note(crate::hudlayer::Frame::Layer);
            } else {
                // TodoVice 67: no layer (pass, conversion or registration
                // failed): never a generation with the HUD in the picture;
                // this one shown as it is and the next starts anew.
                crate::hudlayer::note(crate::hudlayer::Frame::NoLayer);
                NO_HUD_LAYER.fetch_add(1, Relaxed);
                if let Some(feature) = feature.as_ref() {
                    feature.context.pause_swap_chain();
                }
                p.anew = true;
                p.earlier = None;
            }
        }
        crate::fsrfg::amd_floor();
        crate::fsrfg::sample_shown(&p.swap_chain);
        p.show(host, Shown::Kept);
        crate::fsrfg::sample_shown(&p.swap_chain);
        AMD_PRESENTS.fetch_add(1, Relaxed);
        crate::tv_uicapa::nota_amd(!capa_horneada, capa_registrada);
        return true;
    }
    // The first generated frame now; the others and the title's own at
    // even steps of its frame time.
    // TodoVice 67: the pictures at even steps of the title's median frame
    // time, the first one step after the last one shown (half a step late at
    // most) so frames that come in early show no two pictures back to back.
    if reset {
        p.pace.reset();
    }
    if generator == Generator::Fsr && crate::fgpace::ritmo_on() {
        // TodoVice 67: AMD's pacing (`crate::fgpace::Ritmo`): the generated
        // pictures and then the title's own, each `delta` after the one
        // before went out; the first one too (held, as AMD holds it).
        static FLOOR_US: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        let floor_us = *FLOOR_US.get_or_init(|| 1_000_000 / u64::from(crate::fsrfg::refresh_hz().max(1)));
        let now_us = now.duration_since(p.epoch).as_micros() as u64;
        let delta = p.ritmo.title_frame(now_us, each, reset, floor_us);
        p.ritmo_delta = Some(Duration::from_micros(delta));
        for k in 0..each {
            p.waiting.push_back((now, Shown::Generated(k as usize)));
        }
        p.waiting.push_back((now, Shown::Kept));
        drop(presenting);
        WAITING.notify_one();
        return true;
    }
    p.ritmo_delta = None;
    let plan = p.pace.title_frame(now.duration_since(p.epoch).as_micros() as u64, each);
    let first = p.epoch + Duration::from_micros(plan.first_us);
    let step = Duration::from_micros(plan.step_us);
    if first <= now {
        p.show(host, Shown::Generated(0));
    } else {
        p.waiting.push_back((first, Shown::Generated(0)));
    }
    for k in 1..each {
        p.waiting.push_back((first + step * k, Shown::Generated(k as usize)));
    }
    p.waiting.push_back((first + step * each, Shown::Kept));
    drop(presenting);
    WAITING.notify_one();
    true
}

/// DLSS, through Streamline: the frames generated to each of the title's
/// as last given to it (0: off); the camera of the last frame given to
/// DLSS-G; our lists (and the HUD-less picture) for the tags, which are not
/// shown by us and start no pacer.
static SL_EACH: AtomicU32 = AtomicU32::new(0);
static SL_EARLIER: Mutex<Option<View>> = Mutex::new(None);
static SL_SIDE: Mutex<Option<Presenting>> = Mutex::new(None);

// The presentation thread keeps the last eight valid Streamline counts, one
// per byte. F10 can read a single snapshot without another SDK call or lock.
static SL_PRESENTS: AtomicU64 = AtomicU64::new(0);

// Streamline reports the preceding present. Clear the old history on a
// reset and discard the reset present itself when its count arrives.
fn continuous_interval(skip_previous: &AtomicBool, reset: bool) -> bool {
    !skip_previous.swap(reset, Relaxed) && !reset
}

fn recent_presents(previous: u64, continuous: bool, state: Option<(u32, u32, u32)>) -> u64 {
    match state {
        Some((0, n @ 1..=255, _)) if continuous => (previous << 8) | u64::from(n),
        _ => 0,
    }
}

/// Counts are generated frames. Streamline's observations include the real
/// frame too. None means the requested mode hasn't taken effect yet.
fn dlss_status(asked: u32, most: u32, recent: Option<u64>) -> String {
    let configured = asked.min(most) + 1;
    let mut said = match recent {
        None => "DLSS: taken at the title's next present.".to_owned(),
        Some(0) => format!("DLSS {configured}x configured, waiting for samples."),
        Some(history) => {
            let counts = history.to_ne_bytes();
            let samples = counts.iter().filter(|&&n| n != 0).count();
            let shown: u32 = counts.into_iter().map(u32::from).sum();
            let average = f64::from(shown) / samples as f64;
            format!("DLSS {configured}x configured, recent average {average:.1}x.")
        }
    };
    if asked > most {
        said.push_str(&format!(" {}x requested, cap {}x.", asked + 1, most + 1));
    }
    said
}

/// Streamline's frame generation off, its resources kept.
fn streamline_off() {
    crate::streamline::dlssg(false, 1);
    SL_PRESENTS.store(0, Relaxed);
    SL_EACH.store(0, Relaxed);
    GENERATED_EACH.store(0, Relaxed);
    RUNNING.store(0, Relaxed);
    if let Some(side) = held(&SL_SIDE).as_mut() {
        side.reap();
    }
    forget_inputs();
    *held(&SL_EARLIER) = None;
    tracing::info!("DLSS frame generation: off; the title's frames are presented as they are");
}

/// The HUD-less picture for Streamline where the title's picture is
/// stretched to the window: a render target of the window's size and
/// format, in [`PICTURE_REST`] between uses, made again when either changes.
fn sl_stretched(side: &mut Presenting, window: [u32; 2], format: DXGI_FORMAT) -> Option<ID3D12Resource> {
    static MADE: Mutex<Option<(ID3D12Resource, [u32; 2], i32)>> = Mutex::new(None);
    let mut made = held(&MADE);
    if let Some((t, w, f)) = made.as_ref()
        && *w == window
        && *f == format.0
    {
        return Some(t.clone());
    }
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(window[0]),
        Height: window[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..Default::default()
    };
    let t = texture(&desc, PICTURE_REST)?;
    // The one made before may still be read by lists in flight.
    if let Some((old, _, _)) = made.replace((t.clone(), window, format.0)) {
        side.retire(Box::new(old));
    }
    Some(t)
}

// A field describes this frame's warp only. An unsuccessful warp can still
// have recorded GPU work, but its output must never reach either picture.
fn use_warped_picture(path: Option<crate::framewarp::WarpPath>, warped: bool, recorded: bool) -> bool {
    use crate::framewarp::WarpPath;
    warped && match path {
        Some(WarpPath::FrameGeneration) => true,
        Some(WarpPath::RotationField) => recorded,
        _ => false,
    }
}

/// The title presents a frame with DLSS chosen, `count` frames to be
/// generated to each (0: off): its camera and inputs are given to Streamline
/// for the present the caller then makes as it always does (false: the
/// caller presents), which Streamline turns into the generated frames and
/// this one, each shown at its time. A frame without inputs (a menu, the
/// loading screen, one read back at once) has DLSS-G off for its present.
#[allow(clippy::too_many_arguments)]
fn streamline_frame(
    host: &Host,
    swap_chain: &IDXGISwapChain3,
    shown: &crate::resource::HostTexture,
    _over: &[Over],
    size: [u32; 2],
    window: [u32; 2],
    format: DXGI_FORMAT,
    plain: bool,
    count: u32,
    composite: Option<Arc<HudlessCopy>>,
) -> bool {
    let _zone = larp_tracy::zone!("frame generation: Streamline's inputs");
    let changed = count != SL_EACH.load(Relaxed);
    if changed {
        if count == 0 {
            streamline_off();
            return false;
        }
        SL_PRESENTS.store(0, Relaxed);
        SL_EACH.store(count, Relaxed);
        GENERATED_EACH.store(count, Relaxed);
        RUNNING.store(Generator::Dlss.index() as u32 + 1, Relaxed);
        tracing::info!(
            generated_each = count,
            "DLSS frame generation: on, {count} generated to each frame of the title ({}x); Streamline presents \
             and paces",
            count + 1
        );
    }
    if count == 0 {
        return false;
    }
    TITLE_FRAMES.fetch_add(1, Relaxed);
    let inputs = take_submitted();
    let frame = crate::reflex::presenting_frame();
    let mut earlier = held(&SL_EARLIER);
    let mut side = held(&SL_SIDE);
    if let Some(p) = side.as_mut() {
        p.reap();
    }
    static SL_WAS_ON: AtomicBool = AtomicBool::new(false);
    let off = |earlier: &mut Option<View>, counter: &AtomicU64, reason: &'static str| {
        counter.fetch_add(1, Relaxed);
        SL_PRESENTS.store(0, Relaxed);
        *earlier = None;
        if SL_WAS_ON.swap(false, Relaxed) {
            tracing::info!(reason, "DLSS frame generation: paused for frame");
        }
        crate::streamline::dlssg(false, count);
        false
    };
    if plain {
        return off(&mut earlier, &STEPPED_ASIDE, "plain");
    }
    let Some(inputs) = inputs else { return off(&mut earlier, &NO_INPUTS, "no_inputs") };
    let Some(view) = inputs.camera.as_ref().and_then(|camera| View::of(camera, &inputs)) else {
        return off(&mut earlier, &NO_CAMERA, "no_camera");
    };
    if frame == 0 {
        // No Reflex marker carries this present: its constants would
        // match none.
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!("DLSS frame generation: a present without a Reflex frame; such frames are not generated to (said once)");
        }
        return off(&mut earlier, &FAILED[Generator::Dlss.index()], "no_reflex");
    }
    // Track window focus so Alt-Tabbing never permanently exhausts SL_STUCK_TRIES
    // and regaining focus immediately re-arms Streamline DLSS-G.
    let focused = unsafe {
        swap_chain.GetHwnd().ok().is_none_or(|hwnd| {
            let fg = windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
            fg.0.is_null() || fg == hwnd
        })
    };
    static WAS_FOCUSED: AtomicBool = AtomicBool::new(true);
    let focus_regained = focused && !WAS_FOCUSED.swap(true, Relaxed);
    if !focused {
        WAS_FOCUSED.store(false, Relaxed);
    }
    if focus_regained {
        *earlier = None;
    }
    let [right, up, forward, position] = view.axes();
    let scale = |v: f32| if v == 0.0 { 1.0 } else { v };
    let mut constants = crate::streamline::Constants::default();
    constants.view_to_clip = single(&view.to_clip);
    constants.clip_to_view = single(&view.from_clip);
    let reset = view.set_history(&mut constants, earlier.as_ref(), inputs.reset);
    constants.jitter = inputs.jitter;
    // Streamline wants the vectors normalised (a screen's width is 1): the
    // upscaler's scale (to pixels of the vectors' texture) over that size,
    // as Darner gives it.
    constants.mvec_scale = [
        scale(inputs.vectors_scale[0]) / inputs.vectors_size[0].max(1) as f32,
        scale(inputs.vectors_scale[1]) / inputs.vectors_size[1].max(1) as f32,
    ];
    constants.position = position;
    constants.up = up;
    constants.right = right;
    constants.forward = forward;
    constants.near = view.near;
    constants.far = view.far;
    constants.fov = view.fov;
    constants.aspect = view.aspect;
    constants.depth_inverted = u8::from(inputs.depth_inverted);
    constants.camera_motion_included = 1;
    constants.motion_vectors_3d = 0;
    constants.motion_vectors_jittered = u8::from(inputs.vectors_jittered);
    if !crate::streamline::set_constants(frame, &constants) {
        return off(&mut earlier, &FAILED[Generator::Dlss.index()], "set_constants");
    }
    if side.is_none() {
        *side = Presenting::new(host, swap_chain, (window, format));
    }
    let Some(p) = side.as_mut() else { return off(&mut earlier, &FAILED[Generator::Dlss.index()], "presenting_new") };
    // The HUD-less colour, at the back buffer's size: the title's picture
    // before its interface planes and our panel go over it (a copy where it
    // has the window's size, drawn stretched where not). With it DLSS-G
    // leaves the interface and the panel out of what it moves.
    let hudless: Option<ID3D12Resource> = if size == window {
        p.pictures_for(size, format, 0, &[]).map(|pictures| pictures.kept.clone())
    } else {
        sl_stretched(p, window, format)
    };
    let stretch = size != window;
    let mut tagged = false;
    let mut warped_for_present: Option<ID3D12Resource> = None;
    let path = crate::framewarp::generation_path(p.field_refused);
    if crate::framewarp::active() {
        // Say why no warp is recorded under DLSS-G; a recorded one says its own.
        use crate::framewarp::{WarpState, note};
        if hudless.is_some() && stretch {
            note(WarpState::Stretched);
        } else if path.is_none() {
            note(if p.field_refused { WarpState::FieldRefused } else { WarpState::BlockedByFg });
        }
    }
    let mut work = crate::framewarp::WarpWork::default();
    let mut field = p.warp_field.take();
    let mut field_recorded = false;
    let mut field_failed = false;
    let mut fitted: Option<Arc<HudlessCopy>> = None;
    let ran = p.run(host, |list| {
        if !stretch {
            fitted = composite.as_ref().and_then(|c| fit_hudless(host, list, c, window, format));
        }
        // SAFETY: an open list of ours; the title's picture read where its
        // layout holds a copy's read or bracketed to where one does; our
        // picture and input copies in their states of rest, left in them.
        unsafe {
            if let Some(kept) = &hudless {
                if stretch {
                    let (read, unread) = crate::barriers::bracket(shown, crate::barriers::ACCESS_SHADER_RESOURCE);
                    crate::barriers::record_textures(list, &read);
                    list.ResourceBarrier(&[transition(kept, PICTURE_REST, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
                    crate::planes::record(host, list, kept, window, format, &shown.texture, format, false);
                    list.ResourceBarrier(&[transition(kept, D3D12_RESOURCE_STATE_RENDER_TARGET, PICTURE_REST)]);
                    crate::barriers::record_textures(list, &unread);
                } else {
                    let target = path.and_then(|path| {
                        let fw_in = crate::framewarp::WarpFrameInputs {
                            depth: inputs.copies.depth.clone(),
                            depth_size: inputs.render,
                            depth_inverted: inputs.depth_inverted,
                            reset,
                            view,
                            consumed: inputs.consumed,
                        };
                        crate::framewarp::record_warp(
                            host,
                            list,
                            shown,
                            window,
                            format,
                            &fw_in,
                            path,
                            &mut work,
                        )
                    });
                    // After the first warp explicitly write a zero field on
                    // still frames. Never recycle the preceding rotation.
                    if path == Some(crate::framewarp::WarpPath::RotationField) && (target.is_some() || field.is_some()) {
                        match crate::framewarp::field::Field::ensure(&mut field, &host.device, window) {
                            Ok(()) => {
                                field_recorded = field.as_ref().is_some_and(|f| {
                                    f.record(list, &view, &target.unwrap_or(view), constants.mvec_scale)
                                });
                                field_failed = !field_recorded;
                            }
                            Err(error) => {
                                tracing::warn!(%error, "frame warp: could not create the DLSS-G distortion field");
                                field_failed = true;
                            }
                        }
                    }
                    let fw_src = work.output.as_ref().filter(|_| use_warped_picture(path, target.is_some(), field_recorded));
                    let (read, unread) = if fw_src.is_none() {
                        crate::barriers::bracket(shown, crate::barriers::ACCESS_COPY_SOURCE)
                    } else {
                        Default::default()
                    };
                    crate::barriers::record_textures(list, &read);
                    list.ResourceBarrier(&[transition(kept, PICTURE_REST, D3D12_RESOURCE_STATE_COPY_DEST)]);
                    list.CopyResource(kept, fw_src.unwrap_or(&shown.texture));
                    list.ResourceBarrier(&[transition(kept, D3D12_RESOURCE_STATE_COPY_DEST, PICTURE_REST)]);
                    crate::barriers::record_textures(list, &unread);
                    if fw_src.is_some() {
                        warped_for_present = Some(kept.clone());
                    }
                }
            }
        }
        let extent = |w: u32, h: u32| crate::streamline::Extent { top: 0, left: 0, width: w, height: h };
        tagged = crate::streamline::tag(
            frame,
            list,
            crate::streamline::Tag {
                texture: &inputs.copies.depth,
                state: INPUT_REST.0 as u32,
                extent: extent(inputs.render[0], inputs.render[1]),
            },
            crate::streamline::Tag {
                texture: &inputs.copies.vectors,
                state: INPUT_REST.0 as u32,
                extent: extent(inputs.vectors_size[0], inputs.vectors_size[1]),
            },
            hudless.as_ref().map(|kept| match fitted.as_ref().filter(|_| !stretch && warped_for_present.is_none()) {
                // The picture before the HUD (TodoVice 67), where there is
                // one of the window's size and nothing warped what is shown.
                Some(c) => crate::streamline::Tag {
                    texture: &c.texture,
                    state: INPUT_REST.0 as u32,
                    extent: extent(window[0], window[1]),
                },
                None => crate::streamline::Tag {
                    texture: kept,
                    state: PICTURE_REST.0 as u32,
                    extent: extent(window[0], window[1]),
                },
            }),
            field.as_ref().filter(|_| field_recorded).map(|f| crate::streamline::Tag {
                texture: &f.texture,
                state: crate::framewarp::field::REST.0 as u32,
                extent: extent(f.size[0], f.size[1]),
            }),
        );
    });
    let has_hudless = hudless.is_some();
    p.retire(Box::new((hudless, inputs.copies.clone(), composite, fitted)));
    // NR can release its output on the very next present. Its own fence
    // covers evaluation, while this list has a later, independent fence.
    if shown.rest().is_some() {
        p.retire(Box::new(shown.texture.clone()));
    }
    if work.output.is_some() || field_recorded {
        p.retire(Box::new((work, field.as_ref().filter(|_| field_recorded).cloned())));
    }
    if field_failed || (field_recorded && !tagged) {
        p.field_refused = true;
        crate::framewarp::note(crate::framewarp::WarpState::FieldRefused);
        tracing::warn!("frame warp: distortion field unavailable, leaving DLSS-G unwarped until resize");
    } else {
        p.warp_field = field;
    }
    if !ran || !tagged {
        *held(&SL_WARPED) = None;
        return off(&mut earlier, &FAILED[Generator::Dlss.index()], "tag_failed");
    }
    *held(&SL_WARPED) = warped_for_present;
    static REARM_GRACE: AtomicU32 = AtomicU32::new(0);
    const POST_REARM_GRACE: u32 = 5;
    static SKIP_PREVIOUS: AtomicBool = AtomicBool::new(false);
    let continuous = continuous_interval(&SKIP_PREVIOUS, reset);
    let rearm = |requested, grace| {
        SL_PRESENTS.store(0, Relaxed);
        SKIP_PREVIOUS.store(true, Relaxed);
        let result = crate::streamline::dlssg_rearm(requested);
        // Only allow estimated presentations after a successful off call.
        REARM_GRACE.store(if result.is_some() { grace } else { 0 }, Relaxed);
        result
    };
    let active_count = if focus_regained {
        let Some(rearmed) = rearm(count, POST_REARM_GRACE) else {
            // Focus recovery already cleared the previous view and tried Off.
            // Do not send a second slDLSSGSetOptions on this frame (#227).
            FAILED[Generator::Dlss.index()].fetch_add(1, Relaxed);
            SL_WAS_ON.store(false, Relaxed);
            tracing::warn!(
                requested = count,
                "DLSS frame generation: window focus regained; re-arm failed, will retry on the next eligible present"
            );
            return false;
        };
        tracing::info!(
            generated_each = rearmed,
            "DLSS frame generation: window focus regained; DLSS-G re-enable scheduled"
        );
        rearmed
    } else {
        let Some(active) = crate::streamline::dlssg(true, count) else {
            return off(&mut earlier, &FAILED[Generator::Dlss.index()], "dlssg_on_failed");
        };
        active
    };
    SL_WAS_ON.store(true, Relaxed);
    if active_count != count {
        SL_EACH.store(active_count, Relaxed);
        GENERATED_EACH.store(active_count, Relaxed);
    }
    let continuous = continuous && focused && !changed && active_count == count;
    *earlier = Some(view);
    RESETS.fetch_add(u64::from(reset), Relaxed);
    GENERATED[Generator::Dlss.index()].fetch_add(u64::from(active_count), Relaxed);
    // How DLSS-G stands (as of the last present), each frame: a change of
    // status is said at once, the rest every ten seconds or so. As Darner
    // does: on, asked for 2 or more, yet showing one frame a present for
    // SL_STUCK_AFTER presents in a row, it is switched off (on again at the
    // next frame), at most SL_STUCK_TRIES times until it shows more again.
    let state = crate::streamline::dlssg_state();
    // This reading covers the preceding interval. Exclude transitions and
    // record it before F9 applies its post-rearm grace estimate.
    SL_PRESENTS.store(recent_presents(SL_PRESENTS.load(Relaxed), continuous, state), Relaxed);
    let (status, presented) = if let Some((status, presented, most)) = state {
        // The panel's shown rate (F9) counts only the frames Streamline actually
        // generated. Allow a brief post-rearm grace window (5 presents) so
        // Alt-Tab recovery does not flicker to 1x, but never fabricate generated
        // frames when DLSS-G has genuinely stopped (#157).
        let grace = REARM_GRACE.fetch_update(Relaxed, Relaxed, |n| Some(n.saturating_sub(1))).unwrap_or(0);
        let extra = if presented >= 2 {
            REARM_GRACE.store(0, Relaxed);
            presented - 1
        } else if status == 0 && focused && grace > 0 {
            active_count
        } else {
            0
        };
        crate::overlay::perf::presented_more(u64::from(extra));
        // What the menu offers and a count asked for is held to (monotonic: a
        // transient 1 on resume never downgrades an offered 4x).
        raise_most(&DLSS_MOST, most);
        static STATUS: AtomicU32 = AtomicU32::new(0);
        if STATUS.swap(status, Relaxed) != status {
            tracing::warn!(
                status = format_args!("{status:#x}"),
                "DLSS frame generation: DLSS-G status changed (0 fine; bits: 1 resolution too low, \
                 2 Reflex not seen, 4 HDR format, 8 constants invalid, 16 GetCurrentBackBufferIndex not called)"
            );
        }
        static LAST: Mutex<Option<Instant>> = Mutex::new(None);
        let mut last = held(&LAST);
        if last.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
            *last = Some(Instant::now());
            tracing::info!(
                status = format_args!("{status:#x}"),
                presented_each = presented,
                most_generated = most,
                hudless = has_hudless,
                "DLSS frame generation: running"
            );
        }
        (status, presented)
    } else {
        // Issue #205: persistent slDLSSGGetState failures must still feed stuck-FG recovery
        // rather than silently bypassing it.
        (u32::MAX, 1)
    };
    static STUCK: AtomicU32 = AtomicU32::new(0);
    static TRIES: AtomicU32 = AtomicU32::new(0);
    static LAST_RETRY: Mutex<Option<Instant>> = Mutex::new(None);
    const SL_STUCK_AFTER: u32 = 90;
    const SL_STUCK_TRIES: u32 = 3;
    const SL_RETRY_COOLDOWN: Duration = Duration::from_secs(15);
    if focus_regained || presented >= 2 {
        STUCK.store(0, Relaxed);
        TRIES.store(0, Relaxed);
        *held(&LAST_RETRY) = None;
    } else if !focused {
        // While Alt-Tabbed / unfocused, DWM pauses DLSS-G frame pacing;
        // never burn retry attempts while unfocused.
        STUCK.store(0, Relaxed);
    } else if TRIES.load(Relaxed) < SL_STUCK_TRIES {
        let stuck = STUCK.fetch_add(1, Relaxed) + 1;
        if stuck >= SL_STUCK_AFTER {
            STUCK.store(0, Relaxed);
            let tries = TRIES.fetch_add(1, Relaxed) + 1;
            *held(&LAST_RETRY) = Some(Instant::now());
            // During stuck retries keep reporting only observed presentations.
            let outcome = if rearm(active_count, 0).is_some() {
                "DLSS-G re-enable scheduled"
            } else {
                "DLSS-G re-arm failed"
            };
            tracing::warn!(
                presents = SL_STUCK_AFTER,
                tries,
                state_ok = state.is_some(),
                status = format_args!("{status:#x}"),
                "DLSS frame generation: showed one frame per present; {outcome}"
            );
        }
    } else {
        // Issue #67 / #205: 30-fps pause/map screens or transient SDK errors can exhaust
        // SL_STUCK_TRIES while the window stays focused. After a cooldown, re-arm automatically
        // so gameplay recovers FG without needing an Alt-Tab cycle.
        let ready_to_rearm = held(&LAST_RETRY).is_some_and(|t| t.elapsed() >= SL_RETRY_COOLDOWN);
        if ready_to_rearm {
            STUCK.store(0, Relaxed);
            TRIES.store(0, Relaxed);
            *held(&LAST_RETRY) = Some(Instant::now());
            *earlier = None;
            match rearm(active_count, POST_REARM_GRACE) {
                Some(rearmed) => tracing::info!(
                    generated_each = rearmed,
                    state_ok = state.is_some(),
                    status = format_args!("{status:#x}"),
                    "DLSS frame generation: cooldown elapsed after stuck retries; DLSS-G re-enable scheduled"
                ),
                None => tracing::warn!(
                    requested = active_count,
                    state_ok = state.is_some(),
                    status = format_args!("{status:#x}"),
                    "DLSS frame generation: cooldown re-arm failed; Streamline unavailable or refused slDLSSGSetOptions"
                ),
            }
        }
    }
    false
}

/// The swap chain's buffers are about to be made again: nothing of ours
/// waits to be shown, and no list of ours that names a buffer still runs.
pub(crate) fn before_resize() {
    if crate::streamline::active() && SL_EACH.load(Relaxed) != 0 {
        // Off for the resize (DLSS-G presents on a thread of its own while
        // on); the next frame with inputs turns it on again.
        crate::streamline::resizing();
        SL_PRESENTS.store(0, Relaxed);
        *held(&SL_EARLIER) = None;
    }
    if let Some(p) = held(&SL_SIDE).as_mut() {
        p.wait();
        p.reap();
        p.warp_field = None;
        p.field_refused = false;
        crate::framewarp::clear_field_refused();
    }
    let mut presenting = held(&PRESENTING);
    let Some(p) = presenting.as_mut() else { return };
    // TodoVice 67: AMD's swap chain generates nothing across the resize
    // (its buffers and format change); the next frame given configures it on.
    if let Some(feature) = p.feature.as_ref() {
        feature.context.pause_swap_chain();
        crate::fsrfg::wait_for_amd_presents();
    }
    DROPPED.fetch_add(p.waiting.len() as u64, Relaxed);
    p.waiting.clear();
    p.pace.reset();
    p.anew = true;
    p.earlier = None;
    p.wait();
}

/// The thread that shows the pictures that wait, each at its time.
fn pacer() {
    crate::host::frame_thread();
    let Some(host) = crate::host::host() else { return };
    let mut presenting = held(&PRESENTING);
    loop {
        // TodoVice 67: with AMD's pacing, `delta` after the last picture shown.
        let due = presenting.as_ref().and_then(|p| {
            p.waiting.front().map(|(at, _)| p.ritmo_delta.zip(p.shown_at).map_or(*at, |(delta, shown)| shown + delta))
        });
        let margin = if presenting.as_ref().is_some_and(|p| p.ritmo_delta.is_some()) {
            // AMD's hybrid spin: sleep until two timer periods (1 ms each) before.
            (Duration::from_micros(3000), Duration::from_millis(2))
        } else {
            (Duration::from_micros(1500), Duration::from_millis(1))
        };
        presenting = match due {
            None => WAITING.wait(presenting).unwrap_or_else(|e| e.into_inner()),
            Some(at) => {
                let now = Instant::now();
                if at > now + margin.0 {
                    // Sleep until 1 ms before (the system's timers are only
                    // that precise)...
                    WAITING.wait_timeout(presenting, at - now - margin.1).unwrap_or_else(|e| e.into_inner()).0
                } else if at > now {
                    // ...and the last stretch spinning, lock released, so each
                    // picture goes out at its time to the tenth of a millisecond.
                    drop(presenting);
                    while Instant::now() < at {
                        std::hint::spin_loop();
                    }
                    held(&PRESENTING)
                } else {
                    if let Some(p) = presenting.as_mut()
                        && let Some((_, shown)) = p.waiting.pop_front()
                    {
                        let _zone = larp_tracy::zone!("frame generation: show a waiting picture");
                        p.show(host, shown);
                    }
                    presenting
                }
            }
        };
    }
}

/// The report's line (diagnostics builds): what was counted since the last;
/// none for a stretch it was off all through.
/// Last present of frame generation and the intervals since the report.
static INTERVALS: Mutex<(Option<Instant>, Vec<f32>)> = Mutex::new((None, Vec::new()));

/// TodoVice 67: the title's frames presented on AMD's swap chain with
/// frame generation, and its present count at the last report.
static AMD_PRESENTS: AtomicU64 = AtomicU64::new(0);
static AMD_LAST_COUNT: AtomicU64 = AtomicU64::new(0);

pub(crate) fn report(frames: f64) {
    if crate::fsrfg::amd_swap_chain_on() {
        // Our intervals below are between the title's presents to AMD's
        // swap chain; the pictures it shows are counted by DXGI.
        // SAFETY: a live swap chain.
        let count = held(&PRESENTING)
            .as_ref()
            .and_then(|p| unsafe { p.swap_chain.GetLastPresentCount() }.ok().map(u64::from));
        let title = AMD_PRESENTS.swap(0, Relaxed);
        match count {
            Some(n) => {
                let was = AMD_LAST_COUNT.swap(n, Relaxed);
                tracing::info!(
                    "  FSR FG: AMD swapchain on: {title} frames of the title given to it since the last report; \
                     its present count {n} (+{} since the last report, as AMD's swap chain reports it); the \
                     pacing line below is between the title's presents, not the pictures AMD shows",
                    n.saturating_sub(was)
                );
            }
            None => tracing::info!(
                "  FSR FG: AMD swapchain on: {title} frames of the title given to it since the last report \
                 (no present count from it)"
            ),
        }
        crate::fsrfg::report_shown();
    }
    {
        let mut s = held(&INTERVALS);
        let mut v = std::mem::take(&mut s.1);
        if v.len() >= 20 {
            let changes: Vec<f32> = v.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
            v.sort_by(f32::total_cmp);
            let mut c = changes;
            c.sort_by(f32::total_cmp);
            let q = |v: &[f32], p: f32| v[((v.len() - 1) as f32 * p) as usize];
            tracing::info!(
                "  frame generation pacing: {} pictures shown, between them median {:.1} ms, 5% {:.1}, 95% {:.1}, 99% {:.1}, longest {:.1}; change from one to the next median {:.1} ms, 95% {:.1}",
                v.len(), q(&v, 0.5), q(&v, 0.05), q(&v, 0.95), q(&v, 0.99), v[v.len() - 1], q(&c, 0.5), q(&c, 0.95)
            );
        }
    }
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let seconds = held(&LAST).replace(Instant::now()).map_or(0.0, |last| last.elapsed().as_secs_f64());
    if generated_each() == 0 && TITLE_FRAMES.load(Relaxed) == 0 {
        return;
    }
    let take = |v: &AtomicU64| v.swap(0, Relaxed) as f64;
    let per_second = |v: f64| if seconds > 0.0 { v / seconds } else { 0.0 };
    let [dlss, fsr] = [Generator::Dlss, Generator::Fsr].map(|g| g.index());
    let (presented, title) = (take(&PRESENTED), take(&TITLE_FRAMES));
    tracing::info!(
        "  frame generation {}: per second {:.1} frames generated by DLSS and {:.1} by FSR, {:.1} presented by \
         it, {:.1} of the title's frames; per frame of the title {:.2} input copies, {:.2} presented as they are \
         for no submitted dispatch, {:.2} for no camera, {:.2} read back at once, {:.2} failed with DLSS and \
         {:.2} with FSR (generation, feature or list), {:.2} resets, {:.2} of its own pictures shown late (the \
         next frame was there), {:.2} generated pictures let go; {} inputs of lists never submitted; since the \
         start {} FSR contexts made, {} input copy pairs",
        match (running(), generated_each()) {
            (Some(generator), n) if n != 0 => format!("{} {}x", generator.name(), n + 1),
            _ => "off".to_owned(),
        },
        per_second(take(&GENERATED[dlss])),
        per_second(take(&GENERATED[fsr])),
        per_second(presented),
        per_second(title),
        take(&COPIED) / frames,
        take(&NO_INPUTS) / frames,
        take(&NO_CAMERA) / frames,
        take(&STEPPED_ASIDE) / frames,
        take(&FAILED[dlss]) / frames,
        take(&FAILED[fsr]) / frames,
        take(&RESETS) / frames,
        take(&LATE) / frames,
        take(&DROPPED) / frames,
        UNSUBMITTED.swap(0, Relaxed),
        FEATURES.load(Relaxed),
        COPIES_MADE.load(Relaxed),
    );
}

#[cfg(test)]
mod tests {
    use super::{Arc, AtomicBool, COPY_SLOTS, CopySlot, continuous_interval, copy_slot, dlss_status, recent_presents};

    #[test]
    fn guide_copy_brackets_queue_specific_srvs_on_the_recording_list() {
        use crate::barriers::{ACCESS_SHADER_RESOURCE, holds, resolve_subresource_layout};
        let shape = [2, 2, 2];
        let entries = [([1, 0, 0, 0, 0, 0], 21), ([7, 0, 0, 0, 0, 0], 27)];
        let mut changes = Vec::new();
        super::guide_transitions(
            shape,
            |i| resolve_subresource_layout(shape, if i < 4 { 19 } else { 25 }, entries, i),
            |sub, layout| changes.push((sub[0], layout)),
        ).unwrap();
        assert_eq!(changes, [(1, 21), (7, 27)]);
        assert!(changes.iter().all(|&(_, layout)| holds(layout, ACCESS_SHADER_RESOURCE)));
    }

    #[test]
    fn frame_history_ignores_the_old_camera_on_reset_then_resumes_motion() {
        use super::View;
        let translation = |x| [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [x, 0.0, 0.0, 1.0]];
        let camera = |x: f64| View {
            to_world: translation(x),
            from_world: translation(-x),
            to_clip: translation(0.0),
            from_clip: translation(0.0),
            near: 0.1,
            far: 100.0,
            fov: 1.0,
            aspect: 1.0,
        };
        let mut constants = crate::streamline::Constants::default();
        let mut earlier = None;
        for (x, requested, expected_reset, motion) in [
            (2.0, false, true, 0.0),
            (5.0, false, false, 3.0),
            (90.0, true, true, 0.0),
            (91.0, false, false, 1.0),
        ] {
            let current = camera(x);
            assert_eq!(current.set_history(&mut constants, earlier.as_ref(), requested), expected_reset);
            assert_eq!(constants.reset, u8::from(expected_reset));
            assert_eq!(constants.clip_to_prev_clip, super::single(&translation(motion)));
            assert_eq!(constants.prev_clip_to_clip, super::single(&translation(-motion)));
            earlier = Some(current);
        }
    }

    #[test]
    fn nr_preserves_warp_only_inputs_and_explicit_misses() {
        for value in [Some(7), None] {
            let mut slot = Some(value);
            assert_eq!(super::read_nr(&mut slot, true, |i| Some(*i)), value);
            assert_eq!(slot, Some(value));
            assert_eq!(super::read_nr(&mut slot, false, |i| Some(*i)), value);
            assert_eq!(slot, None);
            assert_eq!(super::read_nr(&mut slot, false, |i| Some(*i)), None);
        }
    }

    #[test]
    fn distortion_field_and_warped_picture_are_paired() {
        use crate::framewarp::WarpPath::{FrameGeneration, RotationField};
        for recorded in [false, true] {
            assert!(!super::use_warped_picture(None, true, recorded));
            assert!(!super::use_warped_picture(Some(RotationField), false, recorded));
            assert!(!super::use_warped_picture(Some(FrameGeneration), false, recorded));
            assert!(super::use_warped_picture(Some(FrameGeneration), true, recorded));
            assert_eq!(super::use_warped_picture(Some(RotationField), true, recorded), recorded);
        }
    }

    #[test]
    fn dlss_support_status_fits_f10_and_preserves_other_failures() {
        // settings/menu.rs reserves one column at each edge of its 76-column panel.
        for code in [2, 3, 4, 6, 7, 42, i32::MIN, i32::MAX] {
            let why = format!("DLSS: {}", crate::streamline::support_error(code));
            let text = super::unavailable_status(&why);
            assert!(text.starts_with(&format!("DLSS error {code} - ")));
            assert!(text.chars().count() <= 74, "{text}");
            assert!(super::unavailable_status(&format!("{why}; FSR: missing")).ends_with("; FSR: missing."));
        }
        for why in ["FSR: missing", "DLSS: no camera", "DLSS: no camera; FSR: missing"] {
            assert_eq!(super::unavailable_status(why), format!("Not there: {why}."));
        }
    }

    #[test]
    fn abandoned_recording_cannot_clear_or_replay_inputs_after_pointer_reuse() {
        use super::{This, discard_pending, record_pending, submit_pending};
        let ids = [0u32; 2];
        let [a, b]: [This; 2] = ids.each_ref().map(|id| std::ptr::from_ref(id).cast());
        for stale in [None, Some("discarded")] {
            let mut pending = Vec::new();
            record_pending(&mut pending, a as usize, stale);
            record_pending(&mut pending, b as usize, Some("valid"));
            discard_pending(&mut pending, a as usize);
            let mut seen = Vec::new();
            submit_pending(&mut pending, &[b, a], |input| seen.push(input));
            assert_eq!(seen, [Some("valid")]);
        }
    }

    #[test]
    fn frame_history_recovers_after_a_missed_copy_with_one_reset() {
        use super::{This, carry_reset, discard_pending, record_pending, submit_pending};

        let ids = [0u32; 2];
        let [a, b]: [This; 2] = ids.each_ref().map(|id| std::ptr::from_ref(id).cast());
        // The bool represents the input's reset flag, without GPU resources.
        let mut pending = Vec::new();
        let record = |p: &mut Vec<(usize, Option<bool>)>, list: This, mut next: Option<bool>| {
            let key = list as usize;
            let prior = p.iter_mut().find(|(k, _)| *k == key).map(|(_, input)| input);
            carry_reset(prior, &mut next, |flag| flag);
            record_pending(p, key, next);
        };
        let present = |p: &mut Vec<(usize, Option<bool>)>, lists: &[This]| {
            let mut submitted: Option<Option<bool>> = None;
            for list in lists {
                submit_pending(p, std::slice::from_ref(list), |mut input| {
                    carry_reset(submitted.as_mut(), &mut input, |flag| flag);
                    submitted = Some(input);
                });
            }
            submitted.flatten()
        };
        for previous in [None, Some(true), Some(false)] {
            for same in [true, false] {
                record(&mut pending, a, previous);
                record(&mut pending, if same { a } else { b }, Some(false));
                assert_eq!(present(&mut pending, &[a, b]), Some(previous.unwrap_or(true)));
                record(&mut pending, b, Some(false));
                assert_eq!(present(&mut pending, &[b]), Some(false));
            }
        }
        record(&mut pending, a, None);
        discard_pending(&mut pending, a as usize);
        record(&mut pending, a, Some(false));
        assert_eq!(present(&mut pending, &[a]), Some(false));
        record(&mut pending, a, Some(true));
        record(&mut pending, b, None);
        assert_eq!(present(&mut pending, &[a, b]), None);
        let others = [0u32; COPY_SLOTS];
        record(&mut pending, a, None);
        for id in &others {
            record(&mut pending, std::ptr::from_ref(id).cast(), Some(false));
        }
        record(&mut pending, b, Some(false));
        assert_eq!(present(&mut pending, &[a, b]), Some(true));
        assert_eq!(pending.len(), COPY_SLOTS);
        record(&mut pending, a, None);
        record(&mut pending, b, Some(false));
        assert_eq!(present(&mut pending, &[b, a]), None);
    }

    #[test]
    fn missed_upscale_invalidates_only_the_matching_submission() {
        use super::{This, record_pending, submit_pending};

        // Only addresses are compared. No command list or GPU resources are needed.
        let ids = [0u32; 3];
        let [a, b, unrelated]: [This; 3] = ids.each_ref().map(|id| std::ptr::from_ref(id).cast());
        let mut pending = Vec::new();
        let mut submitted = Some("previous");
        record_pending(&mut pending, a as usize, Some("stale"));
        record_pending(&mut pending, b as usize, Some("other"));
        record_pending(&mut pending, a as usize, None);
        submit_pending(&mut pending, &[unrelated], |input| submitted = input);
        assert_eq!(submitted, Some("previous"));
        submit_pending(&mut pending, &[b], |input| submitted = input);
        assert_eq!(submitted, Some("other"));
        submit_pending(&mut pending, &[a], |input| submitted = input);
        assert_eq!(submitted, None);
        assert!(pending.is_empty());

        // A later success on the same list supersedes a miss. Submission order wins.
        record_pending(&mut pending, a as usize, None);
        record_pending(&mut pending, a as usize, Some("recovered"));
        record_pending(&mut pending, b as usize, None);
        let mut events = Vec::new();
        submit_pending(&mut pending, &[b, a, b], |input| events.push(input));
        assert_eq!(events, [None, Some("recovered")]);
        assert!(pending.is_empty());
    }

    #[test]
    fn dlss_status_separates_configured_and_reported_frames() {
        assert_eq!(dlss_status(3, 1, None), "DLSS: taken at the title's next present. 4x requested, cap 2x.");
        let mut seen = 0;
        assert!(dlss_status(1, 3, Some(seen)).contains("waiting for samples"));
        // A reported 1 stays 1 even during F9's five-present grace period.
        for _ in 0..5 {
            seen = recent_presents(seen, true, Some((0, 1, 1)));
        }
        assert_eq!(dlss_status(1, 3, Some(seen)), "DLSS 2x configured, recent average 1.0x.");
        assert_eq!(
            dlss_status(3, 1, Some(seen)),
            "DLSS 2x configured, recent average 1.0x. 4x requested, cap 2x."
        );
        for _ in 0..4 {
            seen = recent_presents(seen, true, Some((0, 2, 1)));
        }
        assert!(dlss_status(1, 3, Some(seen)).ends_with("1.5x."));
        for _ in 0..4 {
            seen = recent_presents(seen, true, Some((0, 2, 1)));
        }
        assert!(dlss_status(1, 3, Some(seen)).ends_with("2.0x."));
    }

    #[test]
    fn reset_present_is_discarded_when_its_count_arrives() {
        let skip = AtomicBool::new(false);
        let mut history = 0;
        for (reset, count, expected) in [(false, 3, 3), (true, 3, 0), (false, 1, 0), (false, 3, 3)] {
            history = recent_presents(history, continuous_interval(&skip, reset), Some((0, count, 3)));
            assert_eq!(history, expected);
        }
    }

    #[test]
    fn dlss_status_discards_stale_and_unavailable_counts() {
        let prior = recent_presents(0, true, Some((0, 4, 3)));
        assert!(dlss_status(3, 3, Some(prior)).ends_with("4.0x."));
        assert_eq!(recent_presents(prior, false, Some((0, 4, 3))), 0);
        for invalid in [None, Some((1, 2, 1)), Some((0, 0, 1)), Some((0, u32::MAX, 1))] {
            assert_eq!(recent_presents(prior, true, invalid), 0);
        }
    }

    #[test]
    fn input_copy_pool_uses_only_idle_slots() {
        let pool: Vec<_> = (0..COPY_SLOTS).map(Arc::new).collect();
        let mut in_flight = pool.clone();
        assert_eq!(copy_slot(&pool[..COPY_SLOTS - 1], |_| true), Some(CopySlot::New));
        assert_eq!(copy_slot(&pool, |_| true), None);

        let last = COPY_SLOTS - 1;
        in_flight.pop();
        assert_eq!(copy_slot(&pool, |&key| key == last), Some(CopySlot::Reuse(last)));
        assert_eq!(copy_slot(&pool, |&key| key == 0), Some(CopySlot::Replace(last)));
    }
}
