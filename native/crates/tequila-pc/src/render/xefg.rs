//! Intel's frame generation (XeSS FG, `libxess_fg.dll` and `libxell.dll` beside the upscaler's library): one picture between two of the engine's on
//! any card with shader model 6.4, up to three on Intel's own.
//!
//! It is a swap chain. Intel's stands in for the window's own ([`super::screen`]), makes the pictures at each present and shows them at even steps by
//! itself, so none of [`super::generate::Pace`] is at work with it. It takes the frame's depth and movements, which are kept as for DLSS
//! ([`super::generate::copied`]), and what the window shows without the interface; the interface it finds by comparing that with the window's buffer.
//! Its latency library (XeLL) has to be at work beside it, and Reflex is not then: two that hold frames back would be in each other's way.
//!
//! From LarpSandwich Native's `render/xess.rs`, which comes from Tequila's `crates/larp-gpu/src/xefg.rs`, a port of MrEikka's jaxe (GPL-3.0). When
//! the latency library waits, and the time a frame took, are Tequila's.
use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::{DXGI_SWAP_CHAIN_DESC1, IDXGIFactory5, IDXGISwapChain3, IDXGISwapChain4};
use windows::core::{GUID, Interface};

use super::generate::{Inputs, single};

type Handle = *mut c_void;
type Say = unsafe extern "C" fn(*const c_char, u32, *mut c_void);

// As `xefg_swapchain.h`, `xefg_swapchain_d3d12.h` and `xell.h` of the XeSS SDK have them.
const DEPTH_INVERTED: u32 = 1;
const PICTURE: u32 = 0;
const DEPTH: u32 = 1;
const MOTION: u32 = 2;
const ONLY_NOW: u32 = 1;
const INTERFACE_IS_THE_DIFFERENCE: u32 = 4;
const WARNINGS: u32 = 2;
const TICK_BEGINS: u32 = 0;
const TICK_ENDS: u32 = 1;
const LISTS_BEGIN: u32 = 2;
const LISTS_END: u32 = 3;
const PRESENT_BEGINS: u32 = 4;
const PRESENT_ENDS: u32 = 5;

#[repr(C)]
struct Start {
    chain: *mut c_void,
    flags: u32,
    most: u32,
    nodes: [u32; 2],
    buffers: *mut c_void,
    buffers_at: u64,
    textures: *mut c_void,
    textures_at: u64,
    pipelines: *mut c_void,
    interface: u32,
}

#[repr(C)]
struct Tagged {
    what: u32,
    valid: u32,
    base: [u32; 2],
    size: [u32; 2],
    resource: *mut c_void,
    state: i32,
}

#[repr(C)]
struct Constants {
    view: [[f32; 4]; 4],
    projection: [[f32; 4]; 4],
    jitter: [f32; 2],
    motion_scale: [f32; 2],
    reset: u32,
    took: f32,
}

#[repr(C)]
#[derive(Default)]
struct Presented {
    pictures: u32,
    result: i32,
    on: u32,
}

#[repr(C)]
#[derive(Default)]
struct Limits {
    descriptors: u32,
    buffers: u64,
    textures: u64,
    constants: u64,
    most: u32,
}

#[repr(C)]
struct Sleep {
    least: u32,
    on: u32,
}

const _: () = assert!(size_of::<Start>() == 72 && size_of::<Tagged>() == 40 && size_of::<Constants>() == 152 && size_of::<Limits>() == 40);

struct Api {
    version: String,
    create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32,
    says: unsafe extern "C" fn(Handle, u32, Say, *mut c_void) -> i32,
    latency: unsafe extern "C" fn(Handle, Handle) -> i32,
    start: unsafe extern "C" fn(Handle, HWND, *const DXGI_SWAP_CHAIN_DESC1, *const c_void, *mut c_void, *mut c_void, *const Start) -> i32,
    chain: unsafe extern "C" fn(Handle, *const GUID, *mut *mut c_void) -> i32,
    limits: unsafe extern "C" fn(Handle, *mut Limits) -> i32,
    many: unsafe extern "C" fn(Handle, u32) -> i32,
    enable: unsafe extern "C" fn(Handle, u32) -> i32,
    tag: unsafe extern "C" fn(Handle, *mut c_void, u32, *const Tagged) -> i32,
    constants: unsafe extern "C" fn(Handle, u32, *const Constants) -> i32,
    number: unsafe extern "C" fn(Handle, u32) -> i32,
    presented: unsafe extern "C" fn(Handle, *mut Presented) -> i32,
    destroy: unsafe extern "C" fn(Handle) -> i32,
    xell_create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32,
    xell_mode: unsafe extern "C" fn(Handle, *const Sleep) -> i32,
    xell_sleep: unsafe extern "C" fn(Handle, u32) -> i32,
    xell_mark: unsafe extern "C" fn(Handle, u32, u32) -> i32,
    xell_destroy: unsafe extern "C" fn(Handle) -> i32,
}

static API: OnceLock<Result<Api, String>> = OnceLock::new();
static FAILED: AtomicBool = AtomicBool::new(false);
/// How many pictures between two the card gets from it: one, until it says otherwise.
static MOST: AtomicU32 = AtomicU32::new(1);

fn api() -> Result<&'static Api, String> {
    let found = API.get_or_init(|| {
        let api = load();
        match &api {
            Ok(api) => tracing::info!("XeSS frame generation: version {} is here", api.version),
            Err(why) => tracing::info!("XeSS frame generation: not here: {why}"),
        }
        api
    });
    found.as_ref().map_err(Clone::clone)
}

/// How many pictures between two it can make here now; none: it is not here, or it failed.
pub(super) fn most() -> u32 {
    if FAILED.load(Relaxed) || api().is_err() { 0 } else { MOST.load(Relaxed) }
}

/// Why the player cannot have it; `None`: they can.
pub(super) fn why_not() -> Option<String> {
    if FAILED.load(Relaxed) {
        return Some("XeSS frame generation failed in this run; the log says how".into());
    }
    api().err()
}

pub(super) fn fails(why: &str) {
    if !FAILED.swap(true, Relaxed) {
        tracing::error!("XeSS frame generation: {why}; it is off for this run");
    }
}

/// (A warning is above nought.)
fn went(code: i32, what: &str) -> Result<(), String> {
    if code >= 0 { Ok(()) } else { Err(format!("{what} ({code})")) }
}

const LATENCY: &str = "libxell.dll";
const GENERATION: &str = "libxess_fg.dll";

fn load() -> Result<Api, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
    // (A folder somebody names may have the upscaler's library alone.)
    let folder = super::xess::folders().find(|folder| [LATENCY, GENERATION].iter().all(|name| folder.join(name).is_file()));
    let folder = folder.ok_or_else(|| format!("{LATENCY} and {GENERATION} are not together in the folder xess beside the program, or in LARP_XESS_PATH"))?;
    let open = |name: &str| {
        let path = folder.join(name);
        let wide: Vec<u16> = path.to_string_lossy().encode_utf16().chain([0]).collect();
        // SAFETY: a path with its end.
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if module.is_null() { Err(format!("{name} does not load")) } else { Ok(module) }
    };
    let (xell, fg) = (open(LATENCY)?, open(GENERATION)?);
    let find = |module, name: &CStr| {
        // SAFETY: a loaded library and a name with its end.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }.map(|f| f as usize).ok_or_else(|| format!("it has no {}", name.to_string_lossy()))
    };
    macro_rules! f {
        ($module:expr, $name:literal) => {
            // SAFETY: the library's function, as its header declares it.
            unsafe { std::mem::transmute::<usize, _>(find($module, $name)?) }
        };
    }
    let version: unsafe extern "C" fn(*mut [u16; 4]) -> i32 = f!(fg, c"xefgSwapChainGetVersion");
    let mut said = [0u16; 4];
    // SAFETY: room for the answer.
    went(unsafe { version(&mut said) }, "it does not say its version")?;
    Ok(Api {
        version: format!("{}.{}.{}", said[0], said[1], said[2]),
        create: f!(fg, c"xefgSwapChainD3D12CreateContext"),
        says: f!(fg, c"xefgSwapChainSetLoggingCallback"),
        latency: f!(fg, c"xefgSwapChainSetLatencyReduction"),
        start: f!(fg, c"xefgSwapChainD3D12InitFromSwapChainDesc"),
        chain: f!(fg, c"xefgSwapChainD3D12GetSwapChainPtr"),
        limits: f!(fg, c"xefgSwapChainGetProperties"),
        many: f!(fg, c"xefgSwapChainSetNumInterpolatedFrames"),
        enable: f!(fg, c"xefgSwapChainSetEnabled"),
        tag: f!(fg, c"xefgSwapChainD3D12TagFrameResource"),
        constants: f!(fg, c"xefgSwapChainTagFrameConstants"),
        number: f!(fg, c"xefgSwapChainSetPresentId"),
        presented: f!(fg, c"xefgSwapChainGetLastPresentStatus"),
        destroy: f!(fg, c"xefgSwapChainDestroy"),
        xell_create: f!(xell, c"xellD3D12CreateContext"),
        xell_mode: f!(xell, c"xellSetSleepMode"),
        xell_sleep: f!(xell, c"xellSleep"),
        xell_mark: f!(xell, c"xellAddMarkerData"),
        xell_destroy: f!(xell, c"xellDestroyContext"),
    })
}

unsafe extern "C" fn says(text: *const c_char, _: u32, _: *mut c_void) {
    static SAID: AtomicU32 = AtomicU32::new(0);
    if !text.is_null() && SAID.fetch_add(1, Relaxed) < 40 {
        // SAFETY: a text with its end, for the call.
        tracing::warn!("XeSS frame generation says: {}", unsafe { CStr::from_ptr(text) }.to_string_lossy().trim());
    }
}

/// Its two contexts. They go when nobody has the swap chain or a buffer of it any more, and the card is through with every present.
struct Contexts {
    api: &'static Api,
    fg: Handle,
    xell: Handle,
}

impl Drop for Contexts {
    fn drop(&mut self) {
        // SAFETY: live contexts, or none; the generator goes before the latency library it knows of.
        unsafe {
            if !self.fg.is_null() {
                let code = (self.api.destroy)(self.fg);
                if code < 0 {
                    // (It still holds the other one, which has to stay then.)
                    return fails(&format!("its context does not go ({code})"));
                }
            }
            if !self.xell.is_null() {
                let code = (self.api.xell_destroy)(self.xell);
                if code < 0 {
                    fails(&format!("the latency library's context does not go ({code})"));
                }
            }
        }
    }
}

/// What it is given of a frame.
pub(super) struct Frame<'a> {
    pub(super) depth: &'a ID3D12Resource,
    pub(super) motion: &'a ID3D12Resource,
    pub(super) render: [u32; 2],
    pub(super) motion_size: [u32; 2],
    pub(super) motion_scale: [f32; 2],
    pub(super) jitter: [f32; 2],
    /// From the world into the camera's view, and from there into the picture.
    pub(super) camera: [[[f32; 4]; 4]; 2],
    pub(super) reset: bool,
}

/// Milliseconds a frame takes, smoothed: off Intel's cards its swap chain sets the steps by that. (From Tequila's `crates/larp-gpu/src/pacing.rs`,
/// GPL-3.0-or-later.)
#[derive(Default)]
struct Took {
    last: Option<Instant>,
    ms: f32,
}

impl Took {
    /// A frame is presented. (After a stop it begins anew; 0: not known.)
    fn one(&mut self, now: Instant) -> f32 {
        const STOP: Duration = Duration::from_millis(250);
        /// One long frame counts as so much longer than usual at the most: the steps of the next ones are not to go by it.
        const SPREAD: f32 = 1.25;
        self.ms = match self.last.replace(now).map(|last| now.saturating_duration_since(last)) {
            Some(took) if took < STOP => {
                let took = (took.as_secs_f32() * 1000.0).max(1.0);
                if self.ms == 0.0 { took } else { self.ms + (took.clamp(self.ms / SPREAD, self.ms * SPREAD) - self.ms) / 8.0 }
            }
            _ => 0.0,
        };
        self.ms
    }
}

/// So many failures in a row, and it is over for this run.
const ENOUGH: u32 = 30;

/// Its swap chain's other side.
pub(super) struct Proxy {
    contexts: Contexts,
    many: u32,
    /// The number of the frame that is presented next, and the last the latency library was given to wait for.
    frame: u32,
    slept: Option<u32>,
    on: bool,
    said: bool,
    failures: u32,
    took: Took,
    /// So many were generated.
    made: u64,
}

// SAFETY: used by one thread at a time, whoever has the screen.
unsafe impl Send for Proxy {}

/// Interprets the status call after `Present`. A negative status return code or a negative
/// `frame_gen_result` while enabled is a failure; otherwise returns the number of generated frames.
fn present_outcome(on: bool, code: i32, said: &Presented) -> Result<u32, String> {
    went(code, "it does not say what came of the present")?;
    if on && said.result < 0 {
        return Err(format!("it generates nothing ({})", said.result));
    }
    Ok(said.pictures.saturating_sub(1))
}

impl Proxy {
    /// Its swap chain for a window that has none, and this.
    pub(super) fn new(device: &ID3D12Device, queue: &ID3D12CommandQueue, window: HWND, desc: &DXGI_SWAP_CHAIN_DESC1, factory: &IDXGIFactory5, many: u32) -> Result<(IDXGISwapChain3, Proxy), String> {
        let made = Self::making(device, queue, window, desc, factory, many);
        made.inspect_err(|why| fails(why))
    }

    fn making(device: &ID3D12Device, queue: &ID3D12CommandQueue, window: HWND, desc: &DXGI_SWAP_CHAIN_DESC1, factory: &IDXGIFactory5, many: u32) -> Result<(IDXGISwapChain3, Proxy), String> {
        let api = api()?;
        let mut contexts = Contexts { api, fg: null_mut(), xell: null_mut() };
        // SAFETY: live objects, and structures as the headers have them. It generates nothing without the latency library at work.
        unsafe {
            went((api.xell_create)(device.as_raw(), &mut contexts.xell), "the latency library does not take this card")?;
            went((api.xell_mode)(contexts.xell, &Sleep { least: 0, on: 1 }), "the latency library does not go on")?;
            went((api.create)(device.as_raw(), &mut contexts.fg), "it does not take this card")?;
            (api.says)(contexts.fg, WARNINGS, says, null_mut());
            went((api.latency)(contexts.fg, contexts.xell), "it does not take its latency library")?;
            let start = Start {
                chain: null_mut(),
                flags: DEPTH_INVERTED,
                // (As many as the card gets; a number above that is refused.)
                most: u32::MAX,
                nodes: [0; 2],
                buffers: null_mut(),
                buffers_at: 0,
                textures: null_mut(),
                textures_at: 0,
                pipelines: null_mut(),
                interface: INTERFACE_IS_THE_DIFFERENCE,
            };
            went((api.start)(contexts.fg, window, desc, null(), queue.as_raw(), factory.as_raw(), &start), "it does not make the window's buffers")?;
            let mut limits = Limits::default();
            went((api.limits)(contexts.fg, &mut limits), "it does not say what it can do")?;
            let most = limits.most.max(1);
            MOST.store(most, Relaxed);
            let many = many.clamp(1, most);
            went((api.many)(contexts.fg, many), "it does not make so many")?;
            // (Last: whoever has the chain has to be done with it before the contexts go.)
            let mut chain = null_mut();
            went((api.chain)(contexts.fg, &IDXGISwapChain4::IID, &mut chain), "it has no buffers for the window")?;
            if chain.is_null() {
                return Err("it has no buffers for the window".into());
            }
            let chain = IDXGISwapChain4::from_raw(chain).cast::<IDXGISwapChain3>().map_err(crate::d3d::err("its buffers for the window"))?;
            tracing::info!("XeSS frame generation: {} presents, {many} between two frames ({most} at the most on this card)", api.version);
            Ok((chain, Proxy { contexts, many, frame: 0, slept: None, on: false, said: false, failures: 0, took: Took::default(), made: 0 }))
        }
    }

    #[cfg(test)]
    pub(super) fn made(&self) -> u64 {
        self.made
    }

    fn enable(&mut self, on: bool) {
        if self.on != on {
            // SAFETY: a live context.
            unsafe { (self.contexts.api.enable)(self.contexts.fg, on.into()) };
            self.on = on;
        }
    }

    /// The latency library's wait, once for each frame, before anything else is said of it: right behind the present before it, so that what the
    /// engine sends from there on is late rather than old.
    fn sleep(&mut self) {
        if self.slept.replace(self.frame) != Some(self.frame) {
            // SAFETY: a live context.
            unsafe { (self.contexts.api.xell_sleep)(self.contexts.xell, self.frame) };
            self.mark(TICK_BEGINS);
        }
    }

    fn mark(&self, what: u32) {
        // SAFETY: a live context.
        unsafe { (self.contexts.api.xell_mark)(self.contexts.xell, self.frame, what) };
    }

    /// Records what it needs of the frame that is presented next. Without `of` that one is shown as it is.
    ///
    /// # Safety
    /// An open list of the queue the window's buffers belong to, whose state is anybody's afterwards; the textures lie at home, and live until it has
    /// run. `shown` is what the window shows without the interface, like its buffers in size and format.
    pub(super) unsafe fn frame(&mut self, list: &ID3D12GraphicsCommandList7, shown: &ID3D12Resource, size: [u32; 2], many: u32, of: Option<Frame>) {
        self.sleep();
        [TICK_ENDS, LISTS_BEGIN].into_iter().for_each(|what| self.mark(what));
        let Some(of) = of else { return self.enable(false) };
        let many = many.clamp(1, MOST.load(Relaxed));
        if many != self.many {
            // Pause before changing the interpolated count so the next tagged frame resets history cleanly.
            self.enable(false);
            // SAFETY: a live context.
            if unsafe { (self.contexts.api.many)(self.contexts.fg, many) } >= 0 {
                self.many = many;
            } else {
                tracing::warn!("XeSS frame generation: it refuses {many} between two frames; keeping {}", self.many);
                if many > self.many {
                    MOST.store(self.many, Relaxed);
                }
            }
        }
        // SAFETY: the caller's.
        match unsafe { self.tag(list, shown, size, &of) } {
            Ok(()) => self.enable(true),
            Err(why) => self.trips(&why),
        }
    }

    fn trips(&mut self, why: &str) {
        self.enable(false);
        self.failures += 1;
        if self.failures == 1 {
            tracing::warn!("XeSS frame generation: {why}");
        }
        if self.failures >= ENOUGH {
            fails(&format!("{why}, {ENOUGH} times in a row"));
        }
    }

    /// # Safety
    /// As [`Self::frame`].
    unsafe fn tag(&mut self, list: &ID3D12GraphicsCommandList7, shown: &ID3D12Resource, size: [u32; 2], of: &Frame) -> Result<(), String> {
        let (api, fg, frame) = (self.contexts.api, self.contexts.fg, self.frame);
        let constants = Constants {
            view: of.camera[0],
            projection: of.camera[1],
            jitter: of.jitter,
            motion_scale: of.motion_scale,
            reset: (of.reset || !self.on).into(),
            took: self.took.ms,
        };
        // SAFETY: a live context, the caller's list, and textures that are at home.
        unsafe {
            for (what, texture, size) in [(DEPTH, of.depth, of.render), (MOTION, of.motion, of.motion_size), (PICTURE, shown, size)] {
                let one = Tagged { what, valid: ONLY_NOW, base: [0; 2], size, resource: texture.as_raw(), state: D3D12_RESOURCE_STATE_COMMON.0 };
                went((api.tag)(fg, list.as_raw(), frame, &one), "it does not take a texture of the frame")?;
            }
            went((api.constants)(fg, frame, &constants), "it does not take the frame's figures")
        }
    }

    /// Around the present of that frame. `present` is the swap chain's own. With what came of it: how many pictures were generated for it.
    pub(super) fn presenting<T>(&mut self, present: impl FnOnce() -> T) -> (T, u32) {
        self.mark(LISTS_END);
        // SAFETY: a live context.
        unsafe { (self.contexts.api.number)(self.contexts.fg, self.frame) };
        self.mark(PRESENT_BEGINS);
        let done = present();
        self.mark(PRESENT_ENDS);
        let mut said = Presented::default();
        // SAFETY: a live context, and room for the answer.
        let code = unsafe { (self.contexts.api.presented)(self.contexts.fg, &mut said) };
        self.frame = self.frame.wrapping_add(1);
        self.took.one(Instant::now());
        let generated = match present_outcome(self.on, code, &said) {
            Err(why) => {
                self.trips(&why);
                0
            }
            Ok(generated) => {
                if said.pictures > 1 {
                    self.failures = 0;
                    if !std::mem::replace(&mut self.said, true) {
                        tracing::info!("XeSS frame generation: it generates, {} pictures at a present", said.pictures);
                    }
                }
                generated
            }
        };
        // (The next frame's.)
        self.sleep();
        self.made += u64::from(generated);
        (done, generated)
    }
}

impl<'a> Frame<'a> {
    /// Of what was kept, if it is of the kind the swap chain is made for.
    pub(super) fn of(kept: &'a Inputs) -> Option<Frame<'a>> {
        const SAME: [[f32; 4]; 4] = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
        let said = &kept.said;
        let fits = said.inverted && !said.vectors_jittered && said.vectors_size == said.render;
        static SAID: AtomicBool = AtomicBool::new(false);
        if !fits && !SAID.swap(true, Relaxed) {
            tracing::warn!("XeSS frame generation: the depth or the movements are of another kind than its swap chain was made for: such frames are shown as they are");
        }
        fits.then(|| Frame {
            depth: &kept.copies.depth,
            motion: &kept.copies.vectors,
            render: said.render,
            motion_size: said.vectors_size,
            motion_scale: said.vectors_scale,
            jitter: said.jitter,
            camera: kept.view.as_ref().map_or([SAME; 2], |v| [single(&v.from_world), single(&v.to_clip)]),
            reset: said.reset,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_warning_is_no_failure() {
        assert!(went(2, "").is_ok() && went(0, "").is_ok() && went(-19, "x") == Err("x (-19)".into()));
    }

    #[test]
    fn a_failed_status_query_trips_and_never_counts_stale_pictures() {
        let ok = Presented { pictures: 2, result: 0, on: 1 };
        let bad = Presented { pictures: 2, result: -19, on: 1 };
        assert_eq!(present_outcome(true, 0, &ok), Ok(1));
        assert_eq!(present_outcome(true, 2, &ok), Ok(1));
        assert!(present_outcome(true, -5, &ok).is_err());
        assert!(present_outcome(true, 0, &bad).is_err());
        assert_eq!(present_outcome(false, 0, &bad), Ok(1));
        assert_eq!(present_outcome(false, 0, &Presented::default()), Ok(0));
    }

    #[test]
    fn a_long_frame_does_not_jolt_what_frames_take_and_a_stop_begins_anew() {
        let (mut took, mut now) = (Took::default(), Instant::now());
        let mut after = |ms| {
            now += Duration::from_millis(ms);
            took.one(now)
        };
        assert_eq!(after(0), 0.0);
        assert!((after(16) - 16.0).abs() < 0.01 && (after(16) - 16.0).abs() < 0.01);
        // (It counts as a quarter longer than usual at the most.)
        assert!((after(48) - 16.5).abs() < 0.01);
        assert_eq!(after(3000), 0.0);
        assert!((after(10) - 10.0).abs() < 0.01);
    }
}
