// Adapted from VODKA v0.8.0 / larp-more-better v0.7.0, GPL-3.0-or-later.
//! Reflex (NVIDIA's low latency mode): the driver holds the title's update
//! thread at the start of a game tick until the card can take the frame that
//! tick makes, so the frame's input is read as late as it can be and no
//! frame waits in the queue behind another.
//!
//! The driver needs two things from an application: a call in which it may
//! sleep, just before a frame's simulation reads its input, and markers that
//! say where a frame's simulation, its submission and its present begin and
//! end, each with the frame's number. The title has neither (a console has
//! no such driver), so the layer gives both from what it knows of the
//! title's frame:
//!
//! - The sleep and the simulation's markers stand around the title's
//!   in-game tick (`larp_game::hooks::Hooks::ingame_tick`), on its update
//!   thread: the tick runs the job graph that reads the pads, updates the
//!   game, then waits for the render thread and builds the frame's draws.
//! - The submit thread takes the frame at the origin event
//!   ([`crate::frame`]), but its submission is marked as beginning only when
//!   the blocking wait for the flip before its present has returned
//!   ([`submit_begin`]): the frame pacer's sleep there is the layer's, not
//!   the title's work, and counted as submission it would have the driver's
//!   predictor sleep the next tick for it as well. Where no such wait comes,
//!   the submission is marked as beginning at the present. It ends at its
//!   present; the present's markers stand around the layer's present of it.
//!   Passing the pacer's interval to the driver is opt-in ([`frame_limit`]).
//!   With frame generation that is where the frame is handed over: the driver puts the
//!   number on the swap chain's next present, whichever picture that shows.
//!
//! A frame's number is given at its tick and has to stand on its present,
//! which another thread makes a tick or two later. It goes there with the
//! frame, by the three places where the title hands a frame on:
//!
//! - The update thread flips the frame heaps once in the tick, when the
//!   render thread has finished the frame before and before it is let into
//!   this one ([`frame_built`]): the tick's number waits there for the
//!   render thread. A number still waiting from an earlier flip is of a
//!   frame the render thread never began.
//! - The render thread begins a frame by posting its token item to the
//!   submit thread ([`frame_posted`], `Hooks::post_frame_token`): the
//!   number joins a queue in the items' order, or with no number waiting
//!   (a frame no tick built: the loading screen) a new one does.
//! - The submit thread runs that item as the origin event and takes the
//!   queue's oldest number; the present that follows carries it.
//!
//! A tick that builds no frame (a change of the game's state) marks a
//! simulation whose number no present takes. A present of a frame no tick
//! simulated (the loading screen) has its simulation marked, empty, just
//! before its submission, so no number carries submission and present
//! markers without a simulation before them.
//!
//! The calls are NVAPI's (`nvapi64.dll`): the driver's own on Windows, and
//! under Proton dxvk-nvapi's, which hands them to vkd3d-proton's low latency
//! device (`VK_NV_low_latency2`). dxvk-nvapi numbers the frames anew in the
//! order it first sees each; vkd3d-proton takes the number 0 as none,
//! expects the presents' numbers to rise, and gives each submission the
//! lowest number of a simulation start above the last present's end. Numbers
//! from one counter, first marked at their ticks and presented in the ticks'
//! order, meet all of it; where frames of ticks and frames of none mix (into
//! and out of the loading screen) a present can come out of order, and
//! vkd3d-proton then leaves it without a number.
//!
//! While the processor limits the frame rate there is no queue in front of
//! the card to keep short, and the driver's sleep only delays the next
//! frame. [`CpuBound`] tells such stretches by the card's idle time, and
//! the tick then goes without the sleep. The driver's low latency mode is
//! paused with it ([`Frames::pace`]): left on, the driver makes up for the
//! missing sleep by blocking inside `Present`. The markers go on, and with
//! them the reports [`CpuBound`] reads. Streamline follows a separate
//! policy for unlocked DLSS-G ([`sl_sleep_now`]).
//!
//! The mode is asked for ([`set`]: off, on, or on with boost, which also
//! holds the card at its highest clock whatever the load) by the layer's
//! settings, at the start and from its menu while the title runs. What is
//! asked for is given to the driver by the title's thread that next comes
//! to a tick, an origin event or a present, so these calls are first made
//! where the host device is sure to be there. Under Proton NVAPI is not
//! loaded at all while the mode stays off; on Windows the driver profile
//! has loaded it before the device (`crate::nvprofile`).

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::core::Interface;

/// NVAPI's functions, by their numbers for `nvapi_QueryInterface`.
const INITIALIZE: u32 = 0x0150_E828;
const SET_SLEEP_MODE: u32 = 0xAC1C_A9E0;
const SLEEP: u32 = 0x852C_D1D2;
const SET_LATENCY_MARKER: u32 = 0xD998_4C05;
const GET_LATENCY: u32 = 0x1A58_7F9C;

/// `NV_SET_SLEEP_MODE_PARAMS_V1`.
#[repr(C)]
struct SleepMode {
    version: u32,
    low_latency: u8,
    boost: u8,
    /// The shortest frame the driver's sleep allows, 0 for no limit.
    minimum_interval_us: u32,
    use_markers: u8,
    use_min_queue_time: u8,
    reserved: [u8; 30],
}

/// `NV_LATENCY_MARKER_PARAMS_V1`.
#[repr(C)]
struct Marker {
    version: u32,
    frame: u64,
    kind: u32,
    reserved0: u64,
    reserved: [u8; 56],
}

/// `NV_LATENCY_RESULT_PARAMS_V1::FrameReport`: what the driver saw of one
/// frame, by the number its markers carried.
#[repr(C)]
#[derive(Clone, Copy)]
struct FrameReport {
    frame: u64,
    input_sample: u64,
    /// Each pair a start and an end.
    simulation: [u64; 2],
    submit: [u64; 2],
    present: [u64; 2],
    driver: [u64; 2],
    os_queue: [u64; 2],
    gpu_start: u64,
    gpu_end: u64,
    /// From `gpu_start` to `gpu_end` without the idle stretches between.
    gpu_active_us: u32,
    /// From the `gpu_end` of the frame before to this one's.
    gpu_frame_us: u32,
    reserved: [u8; 120],
}

impl FrameReport {
    const ZERO: Self = Self {
        frame: 0,
        input_sample: 0,
        simulation: [0; 2],
        submit: [0; 2],
        present: [0; 2],
        driver: [0; 2],
        os_queue: [0; 2],
        gpu_start: 0,
        gpu_end: 0,
        gpu_active_us: 0,
        gpu_frame_us: 0,
        reserved: [0; 120],
    };
}

/// `NV_LATENCY_RESULT_PARAMS_V1`: the newest finished frame is the last
/// report, and all are zero until the driver has enough of them.
#[repr(C)]
struct LatencyResults {
    version: u32,
    reports: [FrameReport; REPORTS],
    reserved: [u8; 32],
}

const REPORTS: usize = 64;

const _: () = assert!(size_of::<SleepMode>() == 44 && size_of::<Marker>() == 88);
// The sizes and places a C++ compiler gives NVIDIA's `nvapi.h`.
const _: () = {
    use std::mem::offset_of;
    assert!(size_of::<FrameReport>() == 240);
    assert!(offset_of!(FrameReport, simulation) == 16);
    assert!(offset_of!(FrameReport, submit) == 32);
    assert!(offset_of!(FrameReport, present) == 48);
    assert!(offset_of!(FrameReport, driver) == 64);
    assert!(offset_of!(FrameReport, os_queue) == 80);
    assert!(offset_of!(FrameReport, gpu_start) == 96);
    assert!(offset_of!(FrameReport, gpu_end) == 104);
    assert!(offset_of!(FrameReport, gpu_active_us) == 112);
    assert!(offset_of!(FrameReport, gpu_frame_us) == 116);
    assert!(offset_of!(FrameReport, reserved) == 120);
    assert!(size_of::<LatencyResults>() == 15_400 && align_of::<LatencyResults>() == 8);
    assert!(offset_of!(LatencyResults, reports) == 8);
    assert!(offset_of!(LatencyResults, reserved) == 15_368);
    assert!(version::<LatencyResults>() == 0x1_3C28);
};

/// A structure's version word: its size, and version 1 above it.
pub(crate) const fn version<T>() -> u32 {
    size_of::<T>() as u32 | 1 << 16
}

/// `NV_LATENCY_MARKER_TYPE`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
enum Kind {
    SimulationStart = 0,
    SimulationEnd = 1,
    SubmitStart = 2,
    SubmitEnd = 3,
    PresentStart = 4,
    PresentEnd = 5,
}

impl SleepMode {
    fn new(low_latency: bool, boost: bool, limit: u32) -> Self {
        Self {
            version: version::<Self>(),
            low_latency: u8::from(low_latency),
            boost: u8::from(boost),
            minimum_interval_us: if low_latency { limit } else { 0 },
            use_markers: 1,
            use_min_queue_time: 0,
            reserved: [0; 30],
        }
    }
}

struct Api {
    /// The host device (it lives as long as the process), as NVAPI takes it.
    device: usize,
    set_sleep_mode: unsafe extern "C" fn(*mut c_void, *mut SleepMode) -> i32,
    sleep: unsafe extern "C" fn(*mut c_void) -> i32,
    marker: unsafe extern "C" fn(*mut c_void, *mut Marker) -> i32,
    /// Not there with an old driver: Reflex works without it, and the
    /// automatic policy then keeps the sleep.
    latency: Option<unsafe extern "C" fn(*mut c_void, *mut LatencyResults) -> i32>,
}

impl Api {
    /// Gives the driver its low latency mode: NVAPI's status.
    fn give_mode(&self, low_latency: bool, boost: bool, limit: u32) -> i32 {
        let mut mode = SleepMode::new(low_latency, boost, limit);
        // SAFETY: the host device and a structure of the version it names.
        // The mode is the device's: a swap chain made later takes it.
        unsafe { (self.set_sleep_mode)(self.device as *mut c_void, &mut mode) }
    }
}

/// What the driver's low latency mode is asked to be.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Mode {
    Off = 0,
    On = 1,
    /// On, and the card held at its highest clock.
    Boost = 2,
}

/// NVAPI's calls, or why there are none; looked for when the mode is first
/// asked to be on.
static API: OnceLock<Result<Api, String>> = OnceLock::new();
/// The mode asked for, the one last given to the driver (`NONE` before the
/// first), and whether the driver took it. A pause while the processor limits
/// the frame rate changes none of them: it is in [`Frames`] alone.
static WANTED: AtomicU8 = AtomicU8::new(Mode::On as u8);
static GIVEN: AtomicU8 = AtomicU8::new(NONE);
static ACTIVE: AtomicBool = AtomicBool::new(false);
const NONE: u8 = u8::MAX;

/// The shortest frame the driver's sleep is to allow (microseconds, 0: no
/// limit): the frame pacer's interval ([`frame_limit`]); and the one last
/// given with the mode on.
static INTERVAL_US: AtomicU32 = AtomicU32::new(0);
static GIVEN_LIMIT_US: AtomicU32 = AtomicU32::new(0);

/// The frame pacer's interval (`crate::frame`: the title's, or the
/// `frame_rate` cap) changed. By default (`LARP_REFLEX_FRAME_LIMIT` unset,
/// matching VODKA v0.7.7 `minimum_interval_us = 0`), Reflex does NOT enforce a
/// second frame cap alongside `frame::Clock` (preventing double frame-capping
/// and phase beating against `LARP_FLIP_REBASE`). Explicit
/// `LARP_REFLEX_FRAME_LIMIT=1|on|true|yes` opts into passing `interval` to
/// NVAPI/Streamline. Active frame generation (DLSS-G, FSR FG, XeFG) always
/// suppresses this limit so it cannot cap generated output.
pub(crate) fn frame_limit(interval: Duration) {
    INTERVAL_US.store(limit_us(interval, true), Relaxed);
}

/// `LARP_REFLEX_FRAME_LIMIT`: opt-in (`1|on|true|yes`, default off).
fn limit_switch() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| default_off(std::env::var("LARP_REFLEX_FRAME_LIMIT").ok().as_deref()))
}

fn default_off(asked: Option<&str>) -> bool {
    asked
        .map(str::trim)
        .is_some_and(|v| ["1", "on", "true", "yes"].iter().any(|k| v.eq_ignore_ascii_case(k)))
}

/// The shared opt-in is suppressed during generation because the driver
/// counts generated presents too. An explicit Streamline override can
/// instead select the base interval, the output interval or a fixed limit.
fn limit_now(wanted: u8) -> u32 {
    if wanted == Mode::Off as u8 {
        return 0;
    }
    let interval = INTERVAL_US.load(Relaxed);
    if crate::streamline::active() {
        // Explicit Streamline limits are separate from the shared opt-in.
        // Respect the same hard opt-out as streamline::reflex_options.
        static LIMIT: OnceLock<Limit> = OnceLock::new();
        let policy = *LIMIT.get_or_init(|| {
            if std::env::var("LARP_REFLEX_FRAME_LIMIT").is_ok_and(|v| {
                ["0", "off", "false", "no"].iter().any(|k| v.trim().eq_ignore_ascii_case(k))
            }) {
                return Limit::Off;
            }
            parse_limit(&std::env::var("LARP_SL_REFLEX_LIMIT").unwrap_or_default())
        });
        if policy != Limit::Off {
            let generated = if policy == Limit::Output && dlss_running() { crate::dlssfg::generated_each() } else { 0 };
            return sl_limit_us(policy, true, interval, generated);
        }
    }
    if limit_switch() { output_limit(interval, interval != 0 && fg_now()) } else { 0 }
}

fn output_limit(limit: u32, fg: bool) -> u32 {
    if fg { 0 } else { limit }
}

/// DLSS frame generation through Streamline: given with the options, which
/// then also leave out the marker optimization (`crate::streamline`) and
/// promote Reflex `Off` to `On`.
fn streamline_fg_now() -> bool {
    crate::streamline::active() && crate::dlssfg::dlss_wanted()
}

fn any_fg(streamline_dlss: bool, generated_each: u32, xefg: bool) -> bool {
    streamline_dlss || generated_each != 0 || xefg
}

/// Whether any frame generator (Streamline DLSS-G, FSR FG, or XeFG) is active.
fn fg_now() -> bool {
    any_fg(streamline_fg_now(), crate::dlssfg::generated_each(), crate::xefg::on())
}

/// [`streamline_fg_now`] as last given to Streamline.
static GIVEN_FG: AtomicBool = AtomicBool::new(false);

/// Whether the Streamline frame generation state differs from now while on.
fn fg_stale(wanted: u8) -> bool {
    wanted != Mode::Off as u8 && crate::streamline::active() && GIVEN_FG.load(Relaxed) != crate::dlssfg::dlss_wanted()
}

/// The driver's `minimum_interval_us` for a pacer interval.
fn limit_us(interval: Duration, on: bool) -> u32 {
    if on { u32::try_from(interval.as_micros()).unwrap_or(u32::MAX) } else { 0 }
}

/// Whether the mode has to be given again: what is asked for changed, or,
/// with the mode on, the frame limit did.
fn stale(given: u8, wanted: u8, given_limit: u32, limit: u32) -> bool {
    given != wanted || (wanted != Mode::Off as u8 && given_limit != limit)
}

/// Asks for `mode`, from any thread at any time.
pub fn set(mode: Mode) {
    WANTED.store(mode as u8, Relaxed);
}

/// For the settings menu: how the mode stands now.
pub fn status() -> String {
    let (wanted, paused) = effective_now();
    if paused {
        return if WANTED.load(Relaxed) != Mode::Off as u8 {
            "Paused while XeSS frame generation uses Intel XeLL.".to_owned()
        } else {
            String::new()
        };
    }
    let missing = API.get().and_then(|api| api.as_ref().err());
    status_of(wanted, GIVEN.load(Relaxed), ACTIVE.load(Relaxed), missing.map(String::as_str))
}

fn status_of(wanted: u8, given: u8, active: bool, missing: Option<&str>) -> String {
    if given != wanted {
        return "Given to the driver at the title's next frame.".to_owned();
    }
    match missing {
        Some(why) if wanted != Mode::Off as u8 => format!("Not there: {why}."),
        _ if wanted != Mode::Off as u8 && !active => "The driver refused the mode.".to_owned(),
        _ => String::new(),
    }
}

/// `LARP_REFLEX_WITH_XEFG=1` overrides the automatic pause of NVAPI Reflex while
/// Intel XeSS Frame Generation (which runs its own XeLL pacer and doubles DXGI
/// presents) is active.
fn reflex_with_xefg() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LARP_REFLEX_WITH_XEFG").is_some_and(|v| v == "1"))
}

/// Where the calls go: Streamline's where it is set up
/// (`crate::streamline`: DLSS frame generation needs Reflex to go through
/// it), else NVAPI's.
#[derive(Clone, Copy)]
enum Backend {
    Nvapi(&'static Api),
    Streamline,
}

/// Effective Reflex mode:
/// - While Intel XeSS FG is active (running its own XeLL pacer on a proxy swap
///   chain), pause raw NVAPI Reflex so the two sleepers do not fight over
///   mismatched DXGI present counts (#224).
/// - While NVIDIA DLSS Frame Generation through Streamline is enabled, promote
///   `Off` to `On` because DLSS-G requires Reflex.
fn effective(wanted: u8, reserved: bool, force: bool, dlss: bool) -> (u8, bool) {
    if reserved && !force {
        (Mode::Off as u8, true)
    } else if wanted == Mode::Off as u8 && dlss {
        (Mode::On as u8, false)
    } else {
        (wanted, false)
    }
}

fn effective_now() -> (u8, bool) {
    let wanted = WANTED.load(Relaxed);
    effective(wanted, crate::xefg::reserves_latency(), reflex_with_xefg(),
        wanted == Mode::Off as u8 && crate::streamline::active() && crate::dlssfg::dlss_wanted())
}

fn wanted_now() -> u8 {
    effective_now().0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Limit {
    Off,
    Base,
    Output,
    Fixed(u32),
}

fn parse_limit(value: &str) -> Limit {
    match value.trim() {
        "" | "0" | "off" => Limit::Off,
        "base" => Limit::Base,
        "output" => Limit::Output,
        other => match other.parse::<u32>() {
            Ok(us @ 1_000..=200_000) => Limit::Fixed(us),
            _ => {
                tracing::warn!(value, "Invalid LARP_SL_REFLEX_LIMIT, leaving the Streamline limit off");
                Limit::Off
            }
        },
    }
}

fn sl_limit_us(limit: Limit, on: bool, interval_us: u32, generated_each: u32) -> u32 {
    if !on || interval_us == 0 {
        return 0;
    }
    match limit {
        Limit::Off => 0,
        Limit::Base => interval_us,
        Limit::Output => interval_us.div_ceil(generated_each.saturating_add(1)),
        Limit::Fixed(us) => us,
    }
}

fn dlss_running() -> bool {
    matches!(crate::dlssfg::running(), Some(crate::dlssfg::Generator::Dlss))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlSleep {
    /// Call `slReflexSleep` normally on native RTX 40/50 DLSS-G (and whenever
    /// DLSS-G is off or `LARP_SL_REFLEX_LIMIT` is active), and skip
    /// `slReflexSleep` only while a non-native DLSS-G unlocker (MFG Unlocker or
    /// DLSS INT8 FG proxy) owns presentation. Keeps `slReflexSetOptions` and
    /// every Reflex frame marker in all cases.
    ///
    /// The RTX 4090 native 2x ABBA test measured 17-20 stutters per lap
    /// without sleep and 3.5-4 with sleep. In the RTX 3070 unlocker VIrage
    /// A/B, skipping sleep improved frame pacing.
    Auto,
    Always,
    Off,
}

fn parse_sl_sleep(value: &str) -> SlSleep {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "auto" => SlSleep::Auto,
        "1" | "on" | "true" | "always" => SlSleep::Always,
        "0" | "off" | "false" => SlSleep::Off,
        _ => {
            tracing::warn!(value, "Invalid LARP_SL_REFLEX_SLEEP, using auto");
            SlSleep::Auto
        }
    }
}

const fn should_sl_sleep(
    policy: SlSleep,
    dlss_fg_running: bool,
    dlss_fg_unlocker: bool,
    limit_active: bool,
) -> bool {
    match policy {
        SlSleep::Auto => !(dlss_fg_running && dlss_fg_unlocker) || limit_active,
        SlSleep::Always => true,
        SlSleep::Off => false,
    }
}

fn sl_sleep_policy() -> SlSleep {
    static POLICY: OnceLock<SlSleep> = OnceLock::new();
    *POLICY.get_or_init(|| {
        let policy = parse_sl_sleep(&std::env::var("LARP_SL_REFLEX_SLEEP").unwrap_or_default());
        match policy {
            SlSleep::Auto => {}
            SlSleep::Always => {
                tracing::info!("LARP_SL_REFLEX_SLEEP=1 forces slReflexSleep even while an unlocked DLSS Frame Generation stack is active");
            }
            SlSleep::Off => {
                tracing::info!("LARP_SL_REFLEX_SLEEP=0 disables slReflexSleep through Streamline, keeping frame markers");
            }
        }
        policy
    })
}

// Tequila can enable the built-in Ada gate before any extra frames
// are requested. The native 2x path still needs the regular sleep.
fn unlocked_generation(proxy: bool, ada_gate: bool, generated_each: u32) -> bool {
    proxy || (ada_gate && generated_each > 1)
}

fn unlocker_active() -> bool {
    // The INT8 loader runs before Streamline. Check actual residency too:
    // a requested proxy that failed to load must never change native pacing.
    static INT8_FG: OnceLock<bool> = OnceLock::new();
    let proxy = crate::streamline::mfg_unlocker_resident()
        || crate::framewarp::mfg::external_loaded()
        || *INT8_FG.get_or_init(|| {
            let enabled = match std::env::var("LARP_DLSS_INT8_FG").as_deref().map(str::trim) {
                Ok("1") => true,
                Ok("0") => false,
                _ => std::env::var_os("LARP_MFG_UNLOCKER").is_some_and(|p| !p.is_empty()),
            };
            // SAFETY: a terminated module name. We only test the returned handle.
            enabled && !unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(
                windows::core::w!("dlssg_sm86.dll").as_ptr()
            ) }.is_null()
        });
    unlocked_generation(proxy, crate::framewarp::mfg::gate_patched(), crate::dlssfg::generated_each())
}

fn sl_sleep_now() -> bool {
    let policy = sl_sleep_policy();
    let limited = GIVEN_LIMIT_US.load(Relaxed) != 0;
    let running = policy == SlSleep::Auto && !limited && dlss_running();
    should_sl_sleep(policy, running, running && unlocker_active(), limited)
}

/// `LARP_REFLEX_CPU_SLEEP`: the driver's sleep while the processor limits
/// the frame rate, through NVAPI only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CpuSleep {
    /// None while [`CpuBound`] says so.
    Auto,
    /// Before every tick.
    Always,
    /// None, whatever the limit.
    Never,
}

fn parse_cpu_sleep(value: &str) -> CpuSleep {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "auto" => CpuSleep::Auto,
        "always" => CpuSleep::Always,
        "never" => CpuSleep::Never,
        _ => {
            tracing::warn!(value, "Invalid LARP_REFLEX_CPU_SLEEP, using auto");
            CpuSleep::Auto
        }
    }
}

fn cpu_sleep_policy() -> CpuSleep {
    static POLICY: OnceLock<CpuSleep> = OnceLock::new();
    *POLICY.get_or_init(|| parse_cpu_sleep(&std::env::var("LARP_REFLEX_CPU_SLEEP").unwrap_or_default()))
}

/// Whether a tick sleeps through NVAPI. `held`: frame generation or a limit
/// paces the frames by this sleep, so it stays in every policy.
const fn should_sleep(policy: CpuSleep, cpu_bound: bool, held: bool) -> bool {
    held || match policy {
        CpuSleep::Auto => !cpu_bound,
        CpuSleep::Always => true,
        CpuSleep::Never => false,
    }
}

/// What needs the sleep for its own pacing.
#[derive(Clone, Copy, Default)]
struct Pacing {
    /// A limit was given to the driver.
    limit: bool,
    /// Frames are generated now.
    generating: bool,
    /// The generator is asked for, also before the present that starts it.
    dlss: bool,
    fsr: bool,
    xess: bool,
}

impl Pacing {
    const fn holds(self) -> bool {
        self.limit || self.generating || self.dlss || self.fsr || self.xess
    }
}

fn sleep_held() -> bool {
    Pacing {
        limit: GIVEN_LIMIT_US.load(Relaxed) != 0,
        generating: crate::dlssfg::running().is_some(),
        dlss: streamline_fg_now(),
        // Coordinator: use dlssfg::fsr_wanted() once exported for pre-present FSR requests.
        fsr: crate::dlssfg::generated_each() != 0,
        xess: crate::xefg::reserves_latency(),
    }
    .holds()
}

/// One presented frame's waits, in microseconds.
#[derive(Clone, Copy, Default)]
pub(crate) struct Load {
    /// The submitting thread stood waiting for the card.
    pub(crate) gpu_wait_us: u64,
    /// Inside the swap chain's `Present`, which blocks on a full queue.
    pub(crate) present_us: u64,
    /// The frame cap's waits.
    pub(crate) paced_us: u64,
}

/// The card's busy share by the driver's reports of its last [`WINDOW`]
/// finished frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Reading {
    busy: u64,
    /// The newest report's frame, and how many numbers it is behind the last
    /// one presented: counted again at every frame ([`Reading::at`]).
    newest: u64,
    behind: u64,
}

impl Reading {
    /// This reading with `presented` as the last frame presented, while it
    /// still says something of the card.
    fn at(self, presented: u64) -> Result<Self, Unread> {
        // A number never presented wraps to a large distance.
        let behind = presented.wrapping_sub(self.newest);
        if behind > STALE { Err(Unread::Stale(behind)) } else { Ok(Self { behind, ..self }) }
    }
}

/// Why there is no [`Reading`]. The card counts as busy then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unread {
    /// Not asked yet.
    Not,
    NoFunction,
    /// NVAPI's status.
    Refused(i32),
    /// Too few frames finished since the mode was turned on.
    Few,
    /// The newest report is this many frame numbers behind.
    Stale(u64),
    /// The newest report is still this frame's, as at the reading before.
    Frozen(u64),
    /// Reports out of order, twice for one frame, or of a frame that was not
    /// presented yet.
    Disordered,
    /// A report without the card's times.
    Untimed,
}

/// How far the newest report may be behind the last frame presented. The
/// driver's header wants some 90 frames for its 64 reports, which leaves
/// about this many on their way.
const STALE: u64 = 32;

/// The card's busy share from the driver's reports: how long it ran each
/// frame's work, without the gaps inside the frame, against the time from
/// frame to frame. Work sent in many small pieces all through a frame
/// (`LARP_SEND_AS_PREPARED`) keeps something on the queues nearly all the
/// time, so the queues' fences show a busy card where this does not.
///
/// `since` is the last frame number from before the mode was given, and
/// `presented` the last frame presented.
fn gpu_busy(reports: &[FrameReport; REPORTS], since: u64, presented: u64) -> Result<Reading, Unread> {
    let newest = &reports[REPORTS - WINDOW..];
    if newest.iter().any(|r| r.frame <= since) {
        return Err(Unread::Few);
    }
    // Numbers may be left out (a frame that was never presented), not more.
    if newest.windows(2).any(|pair| pair[0].frame >= pair[1].frame) || newest.iter().any(|r| r.frame > presented) {
        return Err(Unread::Disordered);
    }
    let untimed =
        |r: &FrameReport| r.gpu_start == 0 || r.gpu_end <= r.gpu_start || r.gpu_active_us == 0 || r.gpu_frame_us == 0;
    if newest.iter().any(untimed) {
        return Err(Unread::Untimed);
    }
    let sum = |of: fn(&FrameReport) -> u32| newest.iter().map(|r| u64::from(of(r))).sum::<u64>();
    let busy = sum(|r| r.gpu_active_us) * 100 / sum(|r| r.gpu_frame_us);
    Reading { busy: busy.min(100), newest: newest[WINDOW - 1].frame, behind: 0 }.at(presented)
}

/// Why the sleep stays, or comes back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keeps {
    /// Frame generation or a limit needs it ([`Pacing`]).
    Pacing = 0,
    /// Nothing is known of the card ([`Unread`]).
    Unread = 1,
    GpuBusy = 2,
    GpuWait = 3,
    Present = 4,
    /// The frame cap holds the frames back, whatever the card does.
    Cap = 5,
}

impl Keeps {
    /// Whether the card may be the limit, or is not known not to be.
    const fn card(self) -> bool {
        !matches!(self, Self::Pacing | Self::Cap)
    }
}

/// What a presented frame changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    /// The ticks go without the sleep from here.
    Begins,
    Ends(Keeps),
}

/// Tells the stretches in which the processor limits the frame rate.
///
/// The waits for the card alone cannot: the title waits for its frame fence
/// by reading its memory, and the driver's sleep keeps the queue short, so
/// the submitting thread seldom waits even with the card at its limit. The
/// card's busy share ([`gpu_busy`]) tells the two apart, and the waits only
/// end a stretch early. Going without the sleep takes [`CpuBound::need`]
/// frames in a row; the sleep is back at the first frame that waits, or
/// with the first reading of a busy card.
struct CpuBound {
    presents: [u64; WINDOW],
    at: usize,
    /// Frames in a row that let a stretch begin, and how many it takes.
    calm: u32,
    need: u32,
    /// Frames of the stretch under way, `None` while the tick sleeps.
    without: Option<u32>,
    /// Frames per [`Keeps`] since the last line.
    kept: [u32; 6],
}

const WINDOW: usize = 4;
const CALM_FRAMES: u32 = 16;
/// A stretch the card ends before this many frames doubles what the next
/// one takes, up to [`CALM_MOST`]: a scene at the edge of both limits does
/// not switch back and forth. The frame cap says nothing of the card, so a
/// stretch it ends costs the next one nothing.
const SHORT_STRETCH: u32 = 240;
const CALM_MOST: u32 = 512;
/// The card's busy share in percent, and a wait in microseconds: below the
/// first a stretch may begin, from the second on it ends.
const BUSY_PERCENT: [u64; 2] = [88, 96];
const WAIT_US: [u64; 2] = [500, 2_000];
const PRESENT_US: [u64; 2] = [2_000, 5_000];

impl CpuBound {
    const fn new() -> Self {
        Self { presents: [0; WINDOW], at: 0, calm: 0, need: CALM_FRAMES, without: None, kept: [0; 6] }
    }

    /// The mean `Present` of the last [`WINDOW`] frames.
    fn present_us(&self) -> u64 {
        self.presents.iter().sum::<u64>() / WINDOW as u64
    }

    /// What speaks for the sleep at this frame. The cap comes last: with a
    /// busy card too, the card is the reason.
    fn keeps(&self, load: Load, busy: Option<u64>, held: bool) -> Option<Keeps> {
        let level = usize::from(self.without.is_some());
        if held {
            return Some(Keeps::Pacing);
        }
        let Some(busy) = busy else { return Some(Keeps::Unread) };
        [
            (busy >= BUSY_PERCENT[level], Keeps::GpuBusy),
            (load.gpu_wait_us >= WAIT_US[level], Keeps::GpuWait),
            (self.present_us() >= PRESENT_US[level], Keeps::Present),
            (load.paced_us >= WAIT_US[level], Keeps::Cap),
        ]
        .into_iter()
        .find_map(|(over, why)| over.then_some(why))
    }

    /// A frame was presented, with the card's busy share as last read
    /// (`None`: not known). Whether a stretch began or ended with it.
    fn frame(&mut self, load: Load, busy: Option<u64>, held: bool) -> Option<Change> {
        self.presents[self.at] = load.present_us;
        self.at = (self.at + 1) % WINDOW;
        let keeps = self.keeps(load, busy, held);
        if let Some(why) = keeps {
            self.kept[why as usize] += 1;
        }
        let Some(frames) = self.without else {
            self.calm = if keeps.is_none() { self.calm + 1 } else { 0 };
            if self.calm < self.need {
                return None;
            }
            self.calm = 0;
            self.without = Some(0);
            return Some(Change::Begins);
        };
        let Some(why) = keeps else {
            let frames = frames.saturating_add(1);
            self.without = Some(frames);
            if frames >= SHORT_STRETCH {
                self.need = CALM_FRAMES;
            }
            return None;
        };
        if why.card() && frames < SHORT_STRETCH {
            self.need = (self.need * 2).min(CALM_MOST);
        }
        self.without = None;
        Some(Change::Ends(why))
    }
}

/// What the driver's reports are held against, kept with [`Frames`].
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Stamp {
    /// Counts each time a mode was given to the driver: on, off, or on with
    /// another boost. 0 before the first. Nothing read or concluded in one
    /// generation counts in another.
    generation: u64,
    /// The last frame number given before this generation.
    since: u64,
    /// The highest frame number whose present has begun.
    presented: u64,
}

/// [`CpuBound`] with the driver's reports it goes by, for one generation of
/// the mode ([`Stamp`]).
struct Watch {
    generation: u64,
    bound: CpuBound,
    /// As of the last frame: too old a reading is none, also between two
    /// calls.
    reading: Result<Reading, Unread>,
    /// The newest report's frame at the last usable call.
    seen: u64,
    /// Frames until the reports are read again: one call returns the last
    /// [`REPORTS`], so every [`WINDOW`] frames is enough.
    next: usize,
    /// Reports up to this frame number are from before the generation.
    since: u64,
    /// Since the last line: readings, those that gave a busy share, the sum
    /// of these shares, and the calls' microseconds and the longest.
    readings: u64,
    usable: u64,
    busy_sum: u64,
    read_us: u64,
    read_longest_us: u64,
    /// Kept here: large for the stack of a title's thread.
    results: LatencyResults,
}

static WATCH: Mutex<Watch> = Mutex::new(Watch::new());

impl Watch {
    const fn new() -> Self {
        Self {
            generation: 0,
            bound: CpuBound::new(),
            reading: Err(Unread::Not),
            seen: 0,
            next: 0,
            since: 0,
            readings: 0,
            usable: 0,
            busy_sum: 0,
            read_us: 0,
            read_longest_us: 0,
            results: LatencyResults { version: 0, reports: [FrameReport::ZERO; REPORTS], reserved: [0; 32] },
        }
    }

    /// Starts anew for `generation` (0: for none, with nothing to follow):
    /// nothing measured before, and no report up to `since`, counts in it.
    fn reset(&mut self, generation: u64, since: u64) {
        self.generation = generation;
        self.bound = CpuBound::new();
        self.reading = Err(Unread::Not);
        self.seen = 0;
        self.next = 0;
        self.since = self.since.max(since);
    }

    /// One presented frame: whether a stretch began or ended with it, in
    /// [`Watch::generation`]. `stamp` gives [`Frames`]' stamp as it is when
    /// asked. The mode can change during the driver's call, so it is asked
    /// again after it, and a reading from across a change is dropped.
    fn frame(&mut self, api: &Api, load: Load, held: bool, stamp: impl Fn() -> Stamp) -> Option<Change> {
        let now = stamp();
        if self.generation != now.generation {
            self.reset(now.generation, now.since);
        }
        if self.due() {
            self.read(api, now.presented);
            let after = stamp();
            if self.generation != after.generation {
                self.reset(after.generation, after.since);
                return None;
            }
        }
        self.reading = self.reading.and_then(|r| r.at(now.presented));
        self.bound.frame(load, self.reading.ok().map(|r| r.busy), held)
    }

    /// One more frame. Whether the reports are read at it.
    fn due(&mut self) -> bool {
        let due = self.next == 0;
        self.next = if due { WINDOW - 1 } else { self.next - 1 };
        due
    }

    /// Reads the reports, with `presented` as the last frame presented.
    fn read(&mut self, api: &Api, presented: u64) {
        let Some(latency) = api.latency else {
            self.reading = Err(Unread::NoFunction);
            return;
        };
        // Nothing of an earlier call is taken for this one's.
        self.results.reports.fill(FrameReport::ZERO);
        self.results.version = version::<LatencyResults>();
        let before = Instant::now();
        // SAFETY: the host device and a structure of the version it names.
        let status = unsafe { latency(api.device as *mut c_void, &mut self.results) };
        let us = before.elapsed().as_micros() as u64;
        self.read_us += us;
        self.read_longest_us = self.read_longest_us.max(us);
        self.readings += 1;
        self.reading = if status == 0 {
            gpu_busy(&self.results.reports, self.since, presented)
        } else {
            Err(Unread::Refused(status))
        };
        let Ok(reading) = self.reading else { return };
        // A stretch begins only with reports that go on. One under way may
        // outlast a call without a new report, until the last is too old.
        if reading.newest <= self.seen && self.bound.without.is_none() {
            self.reading = Err(Unread::Frozen(reading.newest));
            return;
        }
        self.seen = self.seen.max(reading.newest);
        self.usable += 1;
        self.busy_sum += reading.busy;
    }
}

/// The generation ([`Stamp`]) whose ticks go without the driver's sleep
/// ([`CpuBound`]), 0 for none. It says nothing in any other generation, so a
/// verdict stored late, after the mode changed, has no effect.
static CPU_BOUND: AtomicU64 = AtomicU64::new(0);

/// Whether `verdict` ([`CPU_BOUND`]) is of `generation`.
const fn cpu_bound_in(verdict: u64, generation: u64) -> bool {
    generation != 0 && verdict == generation
}

/// Whether [`CpuBound`] has a say in the sleep: with the mode on, through
/// NVAPI and in the automatic policy.
const fn follows_cpu_bound(active: bool, streamline: bool, policy: CpuSleep) -> bool {
    active && !streamline && matches!(policy, CpuSleep::Auto)
}

fn follows_cpu_bound_now() -> bool {
    follows_cpu_bound(ACTIVE.load(Relaxed), crate::streamline::active(), cpu_sleep_policy())
}

/// A frame of the title's was presented.
pub(crate) fn frame_load(load: Load) {
    if cpu_sleep_policy() != CpuSleep::Auto {
        return;
    }
    let mut watch = WATCH.lock().unwrap_or_else(PoisonError::into_inner);
    let api = if follows_cpu_bound_now() { API.get().and_then(|api| api.as_ref().ok()) } else { None };
    let Some(api) = api else {
        CPU_BOUND.store(0, Relaxed);
        watch.reset(0, LAST.load(Relaxed));
        return;
    };
    // Lock order: [`WATCH`], then [`Frames`].
    let Some(change) = watch.frame(api, load, sleep_held(), || frames().stamp) else { return };
    CPU_BOUND.store(if change == Change::Begins { watch.generation } else { 0 }, Relaxed);
    // Now, not at the next tick: a busy card has its low latency mode back
    // for the frames already on their way.
    let (_, sleeps) = pace_now(api);
    let reading = watch.reading;
    let present_us = watch.bound.present_us();
    let need = watch.bound.need;
    drop(watch);
    match (change, sleeps) {
        (Change::Begins, false) => tracing::info!(
            ?reading,
            present_us,
            "Reflex: the processor limits the frame rate; low latency mode paused, game ticks go without the driver's sleep"
        ),
        (Change::Ends(why), true) => tracing::info!(
            ?why,
            ?reading,
            present_us,
            gpu_wait_us = load.gpu_wait_us,
            paced_us = load.paced_us,
            next = need,
            "Reflex: low latency mode resumed, the driver's sleep is back before each game tick"
        ),
        _ => tracing::warn!(
            ?change,
            sleeps,
            ?reading,
            present_us,
            "Reflex: the driver refused the low latency mode transition, retrying next tick"
        ),
    }
}

/// The log's line of what the automatic policy went by since the last.
fn auto_line(unslept: u64) {
    if !follows_cpu_bound_now() {
        return;
    }
    let mut watch = WATCH.lock().unwrap_or_else(PoisonError::into_inner);
    let [pacing, unread, busy, wait, present, cap] = std::mem::take(&mut watch.bound.kept);
    let readings = std::mem::take(&mut watch.readings);
    let usable = std::mem::take(&mut watch.usable);
    let gpu_busy = std::mem::take(&mut watch.busy_sum) / usable.max(1);
    let read_us = std::mem::take(&mut watch.read_us) / readings.max(1);
    let longest_us = std::mem::take(&mut watch.read_longest_us);
    tracing::info!(
        last = ?watch.reading,
        next = watch.bound.need,
        "Reflex auto since the last line: the GPU {gpu_busy}% busy by the driver's reports ({usable} of {readings} readings usable, \
         {read_us} us each, the longest {longest_us} us); ticks without a sleep {unslept}; frames that kept the sleep: frame \
         generation or a limit {pacing}, no reading {unread}, a busy GPU {busy}, waits for the GPU {wait}, a blocked present \
         {present}, the frame cap {cap}"
    );
}

/// The calls while the mode is on. A change of what is asked for is given
/// to the driver first.
fn api() -> Option<Backend> {
    let wanted = wanted_now();
    if stale(GIVEN.load(Relaxed), wanted, GIVEN_LIMIT_US.load(Relaxed), limit_now(wanted)) || fg_stale(wanted) {
        give();
    }
    if !ACTIVE.load(Relaxed) {
        return None;
    }
    if crate::streamline::active() {
        return Some(Backend::Streamline);
    }
    API.get()?.as_ref().ok().map(Backend::Nvapi)
}

/// The frame the present being made carries (0: none), for its constants
/// (`crate::dlssfg`, with Streamline).
static PRESENTING: AtomicU64 = AtomicU64::new(0);

pub(crate) fn presenting_frame() -> u64 {
    PRESENTING.load(Relaxed)
}

/// Gives the mode asked for to the driver: one thread at a time. The call
/// that gives it and the change of activation are made under the
/// [`Frames`] lock, which every marker is made under: no marker goes to
/// the driver after it took off, nor before the activation it took on
/// begins. NVAPI is loaded before that lock is taken, and the driver's sleep
/// ([`tick_begin`]) never holds it. Lock order: this one, then [`Frames`].
#[cold]
fn give() {
    static GIVING: Mutex<()> = Mutex::new(());
    let _one = GIVING.lock().unwrap_or_else(PoisonError::into_inner);
    // Re-sample under the lock so a delayed caller cannot undo a newer change.
    let wanted = wanted_now();
    let limit = limit_now(wanted);
    if !stale(GIVEN.load(Relaxed), wanted, GIVEN_LIMIT_US.load(Relaxed), limit) && !fg_stale(wanted) {
        return;
    }
    let on = wanted != Mode::Off as u8;
    if crate::streamline::active() {
        // Through Streamline. Off is given to it too, and then nothing: no
        // sleep and no markers. DLSS-G, which needs them, has the mode
        // promoted to on ([`effective`]), so its markers keep going.
        let mut frames = frames();
        GIVEN_FG.store(streamline_fg_now(), Relaxed);
        let given = crate::streamline::reflex_mode_with_limit(u32::from(wanted), limit);
        if !given {
            tracing::warn!(limit_us = limit, "Reflex: Streamline refused the mode; no sleep and no markers");
        } else if on {
            let unlocker = unlocker_active();
            let sleep = sl_sleep_policy();
            tracing::info!(
                mode = ?[Mode::Off, Mode::On, Mode::Boost][usize::from(wanted.min(2))],
                limit_us = limit,
                ?sleep,
                unlocker,
                sleep_with_dlss_fg = should_sl_sleep(sleep, true, unlocker, limit != 0),
                "Reflex: through Streamline"
            );
        } else {
            tracing::info!(limit_us = limit, "Reflex: off through Streamline; no sleep and no markers");
        }
        set_active(&mut frames, active_after(wanted, given));
        GIVEN_LIMIT_US.store(limit, Relaxed);
        GIVEN.store(wanted, Relaxed);
        return;
    }
    // Off with NVAPI never loaded: nothing to tell the driver.
    let api = if on { Some(API.get_or_init(load)) } else { API.get() };
    let mut frames = frames();
    let active = match api {
        None => false,
        Some(Err(why)) => {
            if on {
                tracing::info!("Reflex: not available: {why}");
            }
            false
        }
        Some(Ok(api)) => {
            let boost = wanted == Mode::Boost as u8;
            let status = api.give_mode(on, boost, limit);
            if status != 0 {
                tracing::warn!(status, "Reflex: NvAPI_D3D_SetSleepMode refused the low latency mode (status -3: the driver has none)");
                false
            } else if on {
                tracing::info!(
                    boost,
                    limit_us = limit,
                    sleep = ?cpu_sleep_policy(),
                    "Reflex: low latency mode on"
                );
                true
            } else {
                tracing::info!("Reflex: low latency mode off");
                false
            }
        }
    };
    set_active(&mut frames, active_after(wanted, active));
    GIVEN_LIMIT_US.store(limit, Relaxed);
    GIVEN.store(wanted, Relaxed);
}

/// Whether the mode as given leaves anything to do: the driver's sleep and
/// the markers only while the mode is on and the backend took it. Off is
/// off through Streamline too: `reflex = off` must not leave
/// `slReflexSleep` called before every tick. Adapted from
/// recompdev/tequila v0.3.0 (49973e7, GPL-3.0).
fn active_after(wanted: u8, given: bool) -> bool {
    given && wanted != Mode::Off as u8
}

/// Records whether the driver has the mode on, under the [`Frames`] lock
/// [`give`] holds across its call to the driver; a change either way starts
/// a new activation and forgets every frame on its way ([`Frames::change`]).
/// Any mode given, also another boost, starts a new generation ([`Stamp`]),
/// and with it [`WATCH`] and [`CPU_BOUND`] anew. [`ACTIVE`] changes only
/// under that lock.
fn set_active(frames: &mut Frames, active: bool) {
    if frames.active != active {
        PRESENTING.store(0, Relaxed);
        GPU_WAIT_US.store(0, Relaxed);
        DXGI_US.store(0, Relaxed);
        PACED_US.store(0, Relaxed);
    }
    frames.change(active);
    frames.given(LAST.load(Relaxed));
    ACTIVE.store(active, Relaxed);
}

/// NVAPI's one export, which takes a function's number and returns the
/// function or null.
pub(crate) type Query = unsafe extern "C" fn(u32) -> *mut c_void;

/// NVAPI (`nvapi64.dll`), loaded and initialised: its export, for this
/// module's calls and the driver profile's (`crate::nvprofile`). `Err`
/// where the library or its driver is not there.
pub(crate) fn interface() -> Result<Query, String> {
    static QUERY: OnceLock<Result<Query, String>> = OnceLock::new();
    QUERY
        .get_or_init(|| {
            use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
            let name: Vec<u16> = "nvapi64.dll\0".encode_utf16().collect();
            // SAFETY: a terminated name.
            let module = unsafe { LoadLibraryW(name.as_ptr()) };
            if module.is_null() {
                return Err("no nvapi64.dll: the card's driver is not NVIDIA's".into());
            }
            // SAFETY: a loaded module and a terminated name.
            let query = unsafe { GetProcAddress(module, c"nvapi_QueryInterface".as_ptr().cast()) }
                .ok_or("nvapi64.dll has no nvapi_QueryInterface")?;
            // SAFETY: the export is of that signature.
            let query: Query = unsafe { std::mem::transmute(query) };
            // SAFETY: as above.
            let initialize = unsafe { query(INITIALIZE) };
            if initialize.is_null() {
                return Err("NVAPI has no NvAPI_Initialize".into());
            }
            // SAFETY: NVAPI's initialisation, which takes nothing.
            let status = unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> i32>(initialize)() };
            if status != 0 {
                return Err(format!("NvAPI_Initialize: status {status}"));
            }
            Ok(query)
        })
        .clone()
}

fn load() -> Result<Api, String> {
    let host = crate::host::host().ok_or("no host device")?;
    if !larp_shader::emit::host_nvidia() {
        return Err("Reflex requires an NVIDIA adapter".to_owned());
    }
    let query = interface()?;
    let find = |id: u32, name: &str| {
        // SAFETY: NVAPI's export ([`Query`]).
        let f = unsafe { query(id) };
        if f.is_null() { Err(format!("NVAPI has no {name}")) } else { Ok(f) }
    };
    // SAFETY: as below.
    let latency = find(GET_LATENCY, "NvAPI_D3D_GetLatency").ok().map(|f| unsafe {
        std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *mut LatencyResults) -> i32>(f)
    });
    // SAFETY: each is NVAPI's function of that number, with its signature
    // from NVAPI's header.
    let (set_sleep_mode, sleep, marker) = unsafe {
        (
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *mut SleepMode) -> i32>(find(
                SET_SLEEP_MODE,
                "NvAPI_D3D_SetSleepMode",
            )?),
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void) -> i32>(find(SLEEP, "NvAPI_D3D_Sleep")?),
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *mut Marker) -> i32>(find(
                SET_LATENCY_MARKER,
                "NvAPI_D3D_SetLatencyMarker",
            )?),
        )
    };
    Ok(Api { device: host.device.as_raw() as usize, set_sleep_mode, sleep, marker, latency })
}

/// The counter the frames' numbers come from (the first is 1).
static LAST: AtomicU64 = AtomicU64::new(0);

fn number() -> u64 {
    LAST.fetch_add(1, Relaxed) + 1
}

/// A frame's number, and whether a tick gave it.
type Frame = (u64, bool);

/// A frame on its way from its tick to its present, by the three places
/// where the title hands a frame on (the module's notes), for one
/// activation of the mode: a change of [`ACTIVE`] either way starts a new
/// activation and forgets all of it ([`Frames::change`]). Every write here
/// and every marker is made under its lock and only in the activation it
/// was begun in, so a thread that was overtaken by an off and an on (a
/// post, a heap flip, a tick's sleep) neither carries a number from the
/// earlier activation into the new one nor marks an end whose start the
/// driver did not see in the same activation.
#[derive(Default)]
struct Frames {
    /// Whether the driver has the mode on, as [`ACTIVE`] (which is read
    /// without the lock), and the activation's number.
    active: bool,
    activation: u64,
    /// For the automatic policy's readings; outlives an activation.
    stamp: Stamp,
    /// The driver's low latency mode is off for now, with the mode still on
    /// for everything else ([`Frames::pace`]).
    paused: bool,
    /// The frame of the tick being run (only the update thread ticks), and
    /// the last one whose heaps flipped.
    tick: Option<u64>,
    flipped: u64,
    /// The frame the update thread has built and the render thread has not
    /// begun, 0 for none.
    built: u64,
    /// Frames whose token item the render thread has posted and the submit
    /// thread has not run, oldest first, and the frame the submit thread is in.
    posted: VecDeque<Frame>,
    current: Option<(Frame, bool)>,
    /// Only a present begun in this activation may end here.
    presenting: Option<(u64, Instant)>,
}

impl Frames {
    /// The mode turned on or off: a new activation, with nothing in it.
    fn change(&mut self, active: bool) {
        if self.active != active {
            let activation = self.activation.wrapping_add(1);
            *self = Frames { active, activation, stamp: self.stamp, ..Frames::default() };
        }
    }

    /// A mode was given to the driver, with `last` the last number given
    /// to a frame. Frames on their way stay ([`Frames::change`] forgets
    /// them), but their reports do not count.
    fn given(&mut self, last: u64) {
        self.stamp.generation += 1;
        self.stamp.since = last;
        self.paused = false;
    }

    /// Whether ticks sleep through NVAPI now ([`should_sleep`]), with the
    /// driver's low latency mode paused while they do not and back, with
    /// `boost`, when they do. No mode is given by that: the activation, its
    /// frames and the generation stay, so the readings and the verdict that
    /// led here go on. `verdict` is [`CPU_BOUND`]'s, read under this lock so
    /// that a thread with an older one cannot undo a newer.
    ///
    /// A call the driver refused is made again at the next tick. Until then
    /// the sleep goes by the mode the driver really has.
    fn pace(&mut self, api: &Api, boost: bool, policy: CpuSleep, verdict: u64, held: bool) -> bool {
        // Recheck the limit under the same lock as give(). A cap can
        // have been enabled since the caller sampled frame generation.
        let limit = GIVEN_LIMIT_US.load(Relaxed);
        let sleeps = should_sleep(policy, cpu_bound_in(verdict, self.stamp.generation), held || limit != 0);
        if self.active && sleeps == self.paused {
            if api.give_mode(sleeps, sleeps && boost, limit) == 0 {
                self.paused = !sleeps;
            } else {
                REFUSED.fetch_add(1, Relaxed);
            }
        }
        !self.paused
    }

    /// The activation a tick about to sleep belongs to, `None` with the
    /// mode off.
    fn tick_activation(&self) -> Option<u64> {
        self.active.then_some(self.activation)
    }

    /// A tick of `activation` has slept and begins `frame`: its
    /// simulation's start, unless the mode changed during the sleep.
    fn tick_begun(&mut self, activation: u64, frame: u64, mark: &mut impl FnMut(u64, Kind)) -> bool {
        if !self.active || self.activation != activation {
            return false;
        }
        self.tick = Some(frame);
        mark(frame, Kind::SimulationStart);
        true
    }

    /// The tick has returned: its simulation's end, if its start was in
    /// this activation.
    fn tick_ended(&mut self, mark: &mut impl FnMut(u64, Kind)) {
        if let Some(frame) = self.tick.take() {
            mark(frame, Kind::SimulationEnd);
        }
    }

    /// The update thread flipped the heaps ([`frame_built`]).
    fn built(&mut self) {
        if let Some(frame) = self.tick
            && std::mem::replace(&mut self.flipped, frame) != frame
            && std::mem::replace(&mut self.built, frame) != 0
        {
            NOT_BEGUN.fetch_add(1, Relaxed);
        }
    }

    /// The render thread posted a frame's token item ([`frame_posted`]).
    fn posted(&mut self, token: u64, number: impl FnOnce() -> u64) {
        let built = std::mem::take(&mut self.built);
        if token != 0 {
            NOT_BEGUN.fetch_add(u64::from(built != 0), Relaxed);
            return;
        }
        if !self.active {
            return;
        }
        let frame = if built != 0 { (built, true) } else { (number(), false) };
        self.posted.push_back(frame);
        while self.posted.len() > POSTED {
            self.posted.pop_front();
            NOT_RUN.fetch_add(1, Relaxed);
        }
    }

    /// The origin event: the submit thread is in the oldest posted frame,
    /// or with none posted one of its own. Nothing is marked yet.
    fn origin(&mut self, number: impl FnOnce() -> u64) {
        if !self.active {
            return;
        }
        let frame = self.posted.pop_front().unwrap_or_else(|| (number(), false));
        self.current = Some((frame, false));
    }

    /// The submission of the frame the submit thread is in begins (once).
    /// Outside a frame (a wait after a present, before the next origin
    /// event), nothing: no number is made that no present would end.
    fn submit_start(&mut self, mark: &mut impl FnMut(u64, Kind)) {
        if let Some((frame, started)) = &mut self.current
            && !*started
        {
            *started = true;
            begin(*frame, mark);
        }
    }

    /// The present: the frame it ends, with its submission begun first if
    /// nothing began it, or with no frame at all one of the present's own.
    fn present(&mut self, number: impl FnOnce() -> u64, mark: &mut impl FnMut(u64, Kind)) -> Frame {
        let (frame, started) = self.current.take().unwrap_or_else(|| ((number(), false), false));
        if !started {
            begin(frame, mark);
        }
        mark(frame.0, Kind::SubmitEnd);
        mark(frame.0, Kind::PresentStart);
        self.stamp.presented = self.stamp.presented.max(frame.0);
        self.presenting = Some((frame.0, Instant::now()));
        frame
    }

    fn present_end(&mut self, frame: u64, mark: &mut impl FnMut(u64, Kind)) -> Option<u64> {
        let (opened, started) = self.presenting?;
        if opened != frame {
            return None;
        }
        let elapsed = started.elapsed().as_micros() as u64;
        self.presenting = None;
        mark(frame, Kind::PresentEnd);
        Some(elapsed)
    }
}

/// A frame's submission begins. One no tick simulated first has its
/// simulation, empty, so that its number never carries submission and
/// present markers without a simulation's before them.
fn begin((frame, ticked): Frame, mark: &mut impl FnMut(u64, Kind)) {
    if !ticked {
        mark(frame, Kind::SimulationStart);
        mark(frame, Kind::SimulationEnd);
    }
    mark(frame, Kind::SubmitStart);
}

/// The render thread ends a frame only when the submit thread has made the
/// present before last (one present is in flight), so more posted frames
/// than this are of items that did not come to the origin event.
const POSTED: usize = 4;

fn frames() -> std::sync::MutexGuard<'static, Frames> {
    static FRAMES: OnceLock<Mutex<Frames>> = OnceLock::new();
    FRAMES.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner)
}

/// Since the last line: sleeps, their microseconds and the longest; presents
/// that carried a tick's number and those that carried their own; built
/// frames the render thread did not begin and posted ones the submit thread
/// did not; calls NVAPI refused.
static SLEEPS: AtomicU64 = AtomicU64::new(0);
static SLEPT_US: AtomicU64 = AtomicU64::new(0);
static LONGEST_US: AtomicU64 = AtomicU64::new(0);
static OF_A_TICK: AtomicU64 = AtomicU64::new(0);
static OF_THEIR_OWN: AtomicU64 = AtomicU64::new(0);
static NOT_BEGUN: AtomicU64 = AtomicU64::new(0);
static NOT_RUN: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
/// Ticks since the last line that went without the sleep ([`should_sleep`],
/// [`sl_sleep_now`]).
static UNSLEPT: AtomicU64 = AtomicU64::new(0);

fn mark(api: Backend, frame: u64, kind: Kind) {
    let given = match api {
        Backend::Streamline => crate::streamline::marker(kind as u32, frame),
        Backend::Nvapi(api) => {
            let mut marker = Marker { version: version::<Marker>(), frame, kind: kind as u32, reserved0: 0, reserved: [0; 56] };
            // SAFETY: the host device and a structure of the version it names.
            unsafe { (api.marker)(api.device as *mut c_void, &mut marker) == 0 }
        }
    };
    if !given {
        REFUSED.fetch_add(1, Relaxed);
    }
}

/// [`Frames::pace`] as things stand: the activation, `None` with the mode
/// off, and whether its ticks sleep.
fn pace_now(api: &Api) -> (Option<u64>, bool) {
    let policy = cpu_sleep_policy();
    let held = policy != CpuSleep::Always && sleep_held();
    let mut frames = frames();
    // [`give`] changes it under this lock.
    let boost = GIVEN.load(Relaxed) == Mode::Boost as u8;
    let sleeps = frames.pace(api, boost, policy, CPU_BOUND.load(Relaxed), held);
    (frames.tick_activation(), sleeps)
}

/// The title's update thread is about to run a game tick: the driver's
/// sleep, then the simulation of a new frame begins.
pub fn tick_begin() {
    let Some(api) = api() else { return };
    let (activation, sleeps) = match api {
        Backend::Streamline => {
            // Release the marker lock before querying the generator and loader.
            let activation = frames().tick_activation();
            (activation, sl_sleep_now())
        }
        Backend::Nvapi(api) => pace_now(api),
    };
    let Some(activation) = activation else { return };
    // Numbered first: Streamline's sleep is for the frame about to begin.
    let frame = number();
    if !sleeps {
        UNSLEPT.fetch_add(1, Relaxed);
    } else {
        let _zone = larp_tracy::zone!("Reflex: the driver's sleep before the game tick");
        let before = Instant::now();
        let slept_ok = match api {
            Backend::Streamline => crate::streamline::reflex_sleep(frame),
            // SAFETY: the host device.
            Backend::Nvapi(api) => unsafe { (api.sleep)(api.device as *mut c_void) == 0 },
        };
        if !slept_ok {
            REFUSED.fetch_add(1, Relaxed);
        }
        let slept = before.elapsed().as_micros() as u64;
        crate::host::note_hitch_us(crate::host::HITCH_REFLEX, slept);
        SLEEPS.fetch_add(1, Relaxed);
        SLEPT_US.fetch_add(slept, Relaxed);
        LONGEST_US.fetch_max(slept, Relaxed);
    }
    frames().tick_begun(activation, frame, &mut |frame, kind| mark(api, frame, kind));
}

/// The game tick [`tick_begin`] opened has returned.
pub fn tick_end() {
    // A tick begun with the mode on and ended after a change has nothing
    // left: the change forgot it.
    let Some(api) = api() else { return };
    frames().tick_ended(&mut |frame, kind| mark(api, frame, kind));
}

/// The update thread flips the frame heaps: the tick it is in has a frame
/// for the render thread. Outside a tick (the title's start and end) and at
/// a tick's second flip, nothing.
pub fn frame_built() {
    if ACTIVE.load(Relaxed) {
        frames().built();
    }
}

/// The render thread posts a frame's token item, with the token the frame's
/// record has: 0 for a new frame, whose item the submit thread runs as the
/// origin event. A record that has its token is shown again with no origin
/// event; its present takes a number of its own.
pub fn frame_posted(token: u64) {
    // With the mode off nothing is built or posted (a change forgets both).
    if ACTIVE.load(Relaxed) {
        frames().posted(token, number);
    }
}

/// The title's submit thread begins a frame at the origin event: the oldest
/// posted one, or with none posted one of its own. Its submission is marked
/// later ([`submit_begin`], [`present_begin`]).
pub(crate) fn frame_origin() {
    if api().is_none() {
        return;
    }
    frames().origin(number);
}

/// The blocking wait before the present (the flip) has returned: the
/// submission of the frame begun at the origin event begins here, after the
/// frame pacer's sleep, which is not the title's to count.
pub(crate) fn submit_begin() {
    let Some(api) = api() else { return };
    frames().submit_start(&mut |frame, kind| mark(api, frame, kind));
}

/// The title presents: the frame its submission ends and its present
/// begins with, for [`present_end`]; 0 without the mode.
pub(crate) fn present_begin() -> u64 {
    let Some(api) = api() else { return 0 };
    let mut frames = frames();
    if !frames.active {
        return 0;
    }
    let (frame, ticked) = frames.present(number, &mut |frame, kind| mark(api, frame, kind));
    if ticked { &OF_A_TICK } else { &OF_THEIR_OWN }.fetch_add(1, Relaxed);
    PRESENTING.store(frame, Relaxed);
    frame
}

// Until the host meter supplies DXGI-only timings, count the whole host
// present conservatively. A long preparation also keeps the driver awake.
static PACED_US: AtomicU64 = AtomicU64::new(0);
static GPU_WAIT_US: AtomicU64 = AtomicU64::new(0);
static DXGI_US: AtomicU64 = AtomicU64::new(0);

/// Collect waits independently of the optional hitch diagnostics.
// Coordinator: forward HITCH_GPU_WAIT and HITCH_PRESENT from host::note_hitch_us here before its logging gate.
pub(crate) fn note_wait(slot: usize, us: u64) {
    if us != 0 && ACTIVE.load(Relaxed) && !crate::streamline::active() {
        match slot {
            crate::host::HITCH_GPU_WAIT => &GPU_WAIT_US,
            crate::host::HITCH_PRESENT => &DXGI_US,
            crate::host::HITCH_FRAME_WAIT => &PACED_US,
            _ => return,
        }.fetch_add(us, Relaxed);
    }
}

/// The present opened by present_begin has been made.
pub(crate) fn present_end(frame: u64) {
    PRESENTING.store(0, Relaxed);
    if frame == 0 {
        return;
    }
    let Some(api) = api() else { return };
    let present_us = frames().present_end(frame, &mut |frame, kind| mark(api, frame, kind));
    if let (Backend::Nvapi(_), Some(present_us)) = (api, present_us) {
        let dxgi = DXGI_US.swap(0, Relaxed);
        frame_load(Load {
            gpu_wait_us: GPU_WAIT_US.swap(0, Relaxed),
            present_us: if dxgi == 0 { present_us } else { dxgi },
            paced_us: PACED_US.swap(0, Relaxed),
        });
    }
}

/// The log's line of what was counted since the last, while the mode is on.
pub(crate) fn line() {
    if !ACTIVE.load(Relaxed) {
        return;
    }
    let sleeps = SLEEPS.swap(0, Relaxed);
    let avg_ms = SLEPT_US.swap(0, Relaxed) as f64 / 1e3 / sleeps.max(1) as f64;
    let longest_ms = LONGEST_US.swap(0, Relaxed) as f64 / 1e3;
    let ticked = OF_A_TICK.swap(0, Relaxed);
    let own = OF_THEIR_OWN.swap(0, Relaxed);
    let not_begun = NOT_BEGUN.swap(0, Relaxed);
    let not_run = NOT_RUN.swap(0, Relaxed);
    let refused = REFUSED.swap(0, Relaxed);
    let unslept = UNSLEPT.swap(0, Relaxed);
    let limit_us = GIVEN_LIMIT_US.load(Relaxed);
    if (sleeps > 0 && (avg_ms >= 3.0 || longest_ms >= 10.0)) || not_begun > 0 || not_run > 0 || refused > 0 {
        tracing::info!(
            limit_us,
            "Reflex since the last line: {sleeps} sleeps before a game tick, {avg_ms:.1} ms on average, the longest {longest_ms:.1} ms; \
             presents with a tick's frame number {ticked} and with one of their own {own}; built frames the render thread did not begin {not_begun} \
             and posted ones the submit thread did not {not_run}; calls refused {refused}; ticks without a sleep {unslept}"
        );
    } else {
        tracing::debug!(
            limit_us,
            "Reflex since the last line: {sleeps} sleeps before a game tick, {avg_ms:.1} ms on average, the longest {longest_ms:.1} ms; \
             presents with a tick's frame number {ticked} and with one of their own {own}; built frames the render thread did not begin {not_begun} \
             and posted ones the submit thread did not {not_run}; calls refused {refused}; ticks without a sleep {unslept}"
        );
    }
    auto_line(unslept);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_limit_accepts_named_modes_and_bounded_microseconds() {
        for value in ["", "0", "off", "999", "200001", "-1000", "4294967296", "other"] {
            assert_eq!(parse_limit(value), Limit::Off, "{value}");
        }
        assert_eq!(parse_limit("base"), Limit::Base);
        assert_eq!(parse_limit("output"), Limit::Output);
        for us in [1_000, 16_667, 200_000] {
            assert_eq!(parse_limit(&us.to_string()), Limit::Fixed(us));
        }
    }

    #[test]
    fn sl_limit_us_tracks_the_base_or_rounds_up_each_output_interval() {
        for limit in [Limit::Off, Limit::Base, Limit::Output, Limit::Fixed(12_000)] {
            assert_eq!(sl_limit_us(limit, false, 33_333, 1), 0);
            assert_eq!(sl_limit_us(limit, true, 0, 1), 0);
        }
        assert_eq!(sl_limit_us(Limit::Off, true, 33_333, 1), 0);
        assert_eq!(sl_limit_us(Limit::Base, true, 33_333, 1), 33_333);
        assert_eq!(sl_limit_us(Limit::Fixed(12_000), true, 33_333, 1), 12_000);
        assert_eq!(sl_limit_us(Limit::Output, true, 33_333, 0), 33_333);
        assert_eq!(sl_limit_us(Limit::Output, true, 33_333, 1), 16_667);
        assert_eq!(sl_limit_us(Limit::Output, true, 33_333, 3), 8_334);
        assert_eq!(sl_limit_us(Limit::Output, true, 33_333, u32::MAX), 1);
    }

    #[test]
    fn parse_sl_sleep_handles_auto_always_off_and_invalid() {
        for value in ["", "auto", " AUTO ", "invalid", "2"] {
            assert_eq!(parse_sl_sleep(value), SlSleep::Auto, "{value}");
        }
        for value in ["1", "on", "ON", "true", "always", " True "] {
            assert_eq!(parse_sl_sleep(value), SlSleep::Always, "{value}");
        }
        for value in ["0", "off", "OFF", "false", " False "] {
            assert_eq!(parse_sl_sleep(value), SlSleep::Off, "{value}");
        }
    }

    #[test]
    fn built_in_ada_gate_keeps_native_2x_pacing() {
        assert!(!unlocked_generation(false, true, 1));
        assert!(unlocked_generation(false, true, 2));
        assert!(unlocked_generation(false, true, 3));
        assert!(unlocked_generation(true, false, 1));
        assert!(!unlocked_generation(false, false, 3));
    }

    #[test]
    fn should_sl_sleep_skips_only_while_unlocked_dlss_fg_runs_in_auto_mode() {
        // Native DLSS-G (unlocker = false): sleep runs in Auto mode.
        assert!(should_sl_sleep(SlSleep::Auto, false, false, false));
        assert!(should_sl_sleep(SlSleep::Auto, true, false, false));
        // Unlocker active + DLSS-G running: sleep skipped unless limit is active.
        assert!(should_sl_sleep(SlSleep::Auto, false, true, false));
        assert!(!should_sl_sleep(SlSleep::Auto, true, true, false));
        assert!(should_sl_sleep(SlSleep::Auto, true, true, true));
        // Explicit overrides.
        assert!(should_sl_sleep(SlSleep::Always, false, false, false));
        assert!(should_sl_sleep(SlSleep::Always, true, true, false));
        assert!(!should_sl_sleep(SlSleep::Off, false, false, false));
        assert!(!should_sl_sleep(SlSleep::Off, true, false, true));
    }

    #[test]
    fn cpu_sleep_policy_never_takes_the_sleep_from_generation_or_a_limit() {
        for (value, policy) in
            [("", CpuSleep::Auto), (" AUTO ", CpuSleep::Auto), ("0", CpuSleep::Auto), ("Always", CpuSleep::Always), ("never", CpuSleep::Never)]
        {
            assert_eq!(parse_cpu_sleep(value), policy, "{value}");
        }
        for policy in [CpuSleep::Auto, CpuSleep::Always, CpuSleep::Never] {
            assert!(should_sleep(policy, true, true) && should_sleep(policy, false, true));
        }
        assert!(should_sleep(CpuSleep::Auto, false, false) && !should_sleep(CpuSleep::Auto, true, false));
        assert!(should_sleep(CpuSleep::Always, true, false) && !should_sleep(CpuSleep::Never, false, false));
    }

    #[test]
    fn only_nvapi_in_the_automatic_policy_follows_the_cpu_limit() {
        assert!(follows_cpu_bound(true, false, CpuSleep::Auto));
        for policy in [CpuSleep::Auto, CpuSleep::Always, CpuSleep::Never] {
            // Streamline needs its sleep on every frame.
            assert!(!follows_cpu_bound(true, true, policy));
            assert!(!follows_cpu_bound(false, false, policy));
        }
        assert!(!follows_cpu_bound(true, false, CpuSleep::Always));
        assert!(!follows_cpu_bound(true, false, CpuSleep::Never));
    }

    #[test]
    fn a_generator_asked_for_holds_the_sleep_before_its_first_present() {
        let none = Pacing::default();
        assert!(!none.holds());
        for pacing in [
            Pacing { fsr: true, ..none },
            Pacing { dlss: true, ..none },
            Pacing { xess: true, ..none },
            Pacing { generating: true, ..none },
            Pacing { limit: true, ..none },
        ] {
            assert!(pacing.holds());
            assert!(should_sleep(CpuSleep::Auto, true, pacing.holds()));
            assert!(should_sleep(CpuSleep::Never, true, pacing.holds()));
        }
    }

    /// A frame that waits for nothing.
    const FREE: Load = Load { gpu_wait_us: 0, present_us: 400, paced_us: 0 };

    /// The frames until `state` changes with the card `busy`, at most `most`.
    fn until(state: &mut CpuBound, load: Load, busy: u64, most: u32) -> Option<(u32, Change)> {
        (1..=most).find_map(|n| state.frame(load, Some(busy), false).map(|to| (n, to)))
    }

    /// A state that went without the sleep just now.
    fn begun() -> CpuBound {
        let mut s = CpuBound::new();
        assert_eq!(until(&mut s, FREE, 50, 40), Some((CALM_FRAMES, Change::Begins)));
        s
    }

    /// Full reports up to frame `newest`, each `active` of 25,000 us, as a
    /// frame sent in pieces: the card's first and last work are far apart.
    fn reports(newest: u64, active: u32) -> [FrameReport; REPORTS] {
        std::array::from_fn(|i| {
            let frame = newest + 1 + i as u64 - REPORTS as u64;
            let gpu_end = 1_000_000 + frame * 25_000;
            FrameReport {
                frame,
                gpu_start: gpu_end - 24_500,
                gpu_end,
                gpu_active_us: active,
                gpu_frame_us: 25_000,
                ..FrameReport::ZERO
            }
        })
    }

    #[test]
    fn latency_results_match_the_header_byte_for_byte() {
        assert_eq!(size_of::<LatencyResults>(), 8 + 64 * 240 + 32);
        assert_eq!(version::<LatencyResults>(), 1 << 16 | 15_400);
        // The busy fields of the newest report, by their place in memory.
        let mut results = LatencyResults { version: 0, reports: [FrameReport::ZERO; REPORTS], reserved: [0; 32] };
        results.reports[63].gpu_active_us = 0x1234_5678;
        results.reports[63].gpu_frame_us = 0x0BAD_CAFE;
        // SAFETY: inside the structure, at fields of this type.
        let word = |at: usize| unsafe { (&raw const results).cast::<u8>().add(at).cast::<u32>().read() };
        assert_eq!(word(8 + 63 * 240 + 112), 0x1234_5678);
        assert_eq!(word(8 + 63 * 240 + 116), 0x0BAD_CAFE);
    }

    #[test]
    fn busy_share_is_active_time_whatever_the_span_of_a_split_frame() {
        // 98 % of the frame lies between the first and the last piece.
        assert_eq!(gpu_busy(&reports(200, 8_750), 0, 203), Ok(Reading { busy: 35, newest: 200, behind: 3 }));
        assert_eq!(gpu_busy(&reports(200, 24_250), 0, 200), Ok(Reading { busy: 97, newest: 200, behind: 0 }));
        // Overlapping frames never give more than a whole card.
        assert_eq!(gpu_busy(&reports(200, 40_000), 0, 200).map(|r| r.busy), Ok(100));
        // Only the newest reports count, each by its length.
        let mut mixed = reports(200, 25_000);
        for (r, frame) in mixed[REPORTS - WINDOW..].iter_mut().zip([10_000, 10_000, 10_000, 70_000]) {
            (r.gpu_active_us, r.gpu_frame_us) = (5_000, frame);
        }
        assert_eq!(gpu_busy(&mixed, 0, 200).map(|r| r.busy), Ok(20));
    }

    #[test]
    fn reports_that_say_nothing_sure_give_no_busy_share() {
        let good = reports(200, 5_000);
        assert_eq!(gpu_busy(&[FrameReport::ZERO; REPORTS], 0, 200), Err(Unread::Few));
        assert!(gpu_busy(&good, 0, 200 + STALE).is_ok());
        assert_eq!(gpu_busy(&good, 0, 201 + STALE), Err(Unread::Stale(STALE + 1)));
        // Frames from before the mode was turned on again.
        assert_eq!(gpu_busy(&good, 197, 201), Err(Unread::Few));
        assert!(gpu_busy(&good, 196, 201).is_ok());
        let spoils: [fn(&mut FrameReport); 5] = [
            // An end alone is no time on the card.
            |r| r.gpu_start = 0,
            |r| r.gpu_active_us = 0,
            |r| r.gpu_frame_us = 0,
            |r| r.gpu_end = r.gpu_start,
            |r| (r.gpu_active_us, r.gpu_start, r.gpu_end) = (0, 0, 0),
        ];
        for spoil in spoils {
            for at in REPORTS - WINDOW..REPORTS {
                let mut bad = good;
                spoil(&mut bad[at]);
                assert_eq!(gpu_busy(&bad, 0, 200), Err(Unread::Untimed));
            }
        }
    }

    #[test]
    fn an_unknown_card_keeps_or_returns_the_sleep() {
        let mut s = CpuBound::new();
        assert!((0..2000).all(|_| s.frame(FREE, None, false).is_none()));
        assert_eq!(s.kept[Keeps::Unread as usize], 2000);
        assert_eq!(begun().frame(FREE, None, false), Some(Change::Ends(Keeps::Unread)));
    }

    #[test]
    fn reports_are_read_at_every_fourth_frame_and_at_once_after_a_reset() {
        let mut w = Watch::new();
        let due: Vec<bool> = (0..9).map(|_| w.due()).collect();
        assert_eq!(due, [true, false, false, false, true, false, false, false, true]);
        w.reading = Ok(Reading { busy: 10, newest: 70, behind: 1 });
        w.reset(3, 77);
        assert!(w.due());
        assert_eq!((w.generation, w.reading, w.since), (3, Err(Unread::Not), 77));
    }

    #[test]
    fn reports_out_of_order_twice_or_of_the_future_give_no_busy_share() {
        let good = reports(200, 5_000);
        let window = |frames: [u64; WINDOW], presented| {
            let mut reports = good;
            for (r, frame) in reports[REPORTS - WINDOW..].iter_mut().zip(frames) {
                r.frame = frame;
            }
            gpu_busy(&reports, 0, presented)
        };
        // A frame that was never presented leaves its number out.
        assert!(window([195, 197, 198, 200], 201).is_ok());
        for frames in [[200, 199, 198, 197], [197, 199, 198, 200], [197, 198, 198, 200], [200; 4], [201, 198, 199, 200]] {
            assert_eq!(window(frames, 201), Err(Unread::Disordered), "{frames:?}");
        }
        // Reports of frames not presented yet, the newest or all of them.
        assert_eq!(window([197, 198, 199, 200], 199), Err(Unread::Disordered));
        assert_eq!(window([197, 198, 199, u64::MAX], 200), Err(Unread::Disordered));
        assert_eq!(gpu_busy(&good, 0, 100), Err(Unread::Disordered));
    }

    thread_local! {
        /// What [`told`] answers: the newest report's frame, and each
        /// frame's active microseconds of 25,000.
        static TELLS: std::cell::Cell<(u64, u32)> = const { std::cell::Cell::new((0, 0)) };
        /// The modes [`told`] was given, low latency and boost, and the
        /// status it answers them with.
        static MODES: std::cell::RefCell<Vec<(u8, u8)>> = const { std::cell::RefCell::new(Vec::new()) };
        static MODE_STATUS: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
    }

    /// A driver whose reports are [`TELLS`].
    fn told() -> Api {
        unsafe extern "C" fn mode(_: *mut c_void, mode: *mut SleepMode) -> i32 {
            // SAFETY: the caller's structure.
            let mode = unsafe { &*mode };
            assert_eq!((mode.version, mode.use_markers, mode.minimum_interval_us), (0x1_002C, 1, 0));
            MODES.with_borrow_mut(|modes| modes.push((mode.low_latency, mode.boost)));
            MODE_STATUS.get()
        }
        unsafe extern "C" fn sleep(_: *mut c_void) -> i32 {
            0
        }
        unsafe extern "C" fn marker(_: *mut c_void, _: *mut Marker) -> i32 {
            0
        }
        unsafe extern "C" fn latency(_: *mut c_void, results: *mut LatencyResults) -> i32 {
            let (newest, active) = TELLS.get();
            // SAFETY: the caller's structure.
            unsafe { (*results).reports = reports(newest, active) };
            0
        }
        Api { device: 0, set_sleep_mode: mode, sleep, marker, latency: Some(latency) }
    }

    /// Presents frame `n` of `stamp`'s generation, with a driver whose
    /// newest report is `newest`, at a fifth of the card's time.
    fn present(w: &mut Watch, stamp: Stamp, n: u64, newest: u64) -> Option<Change> {
        TELLS.set((newest, 5_000));
        w.frame(&told(), FREE, false, || Stamp { presented: n, ..stamp })
    }

    /// A watch in a stretch without the sleep, at its frame 216.
    fn without_sleep(stamp: Stamp) -> Watch {
        let mut w = Watch::new();
        let begins: Vec<u64> = (201..=216).filter(|&n| present(&mut w, stamp, n, n - 1).is_some()).collect();
        assert_eq!(begins, [216]);
        assert!(w.bound.without.is_some());
        w
    }

    const FIRST: Stamp = Stamp { generation: 1, since: 0, presented: 0 };

    #[test]
    fn a_mode_given_again_between_two_presents_starts_the_watch_anew() {
        // Off and on, or another boost: both only show in the generation.
        let mut w = without_sleep(FIRST);
        let again = Stamp { generation: 3, since: 217, presented: 0 };
        // The driver's reports still end with a frame from before.
        assert_eq!(present(&mut w, again, 218, 217), None);
        assert_eq!((w.generation, w.since, w.reading), (3, 217, Err(Unread::Few)));
        assert!(w.bound.without.is_none() && w.bound.calm == 0);
        // Only a whole window of frames from after counts.
        for n in 219..=222 {
            assert_eq!(present(&mut w, again, n, n - 1), None);
        }
        assert_eq!((w.reading, w.bound.calm), (Ok(Reading { busy: 20, newest: 221, behind: 1 }), 1));
        // A mode given with the same numbers is a generation of its own.
        assert_eq!(present(&mut w, Stamp { generation: 4, ..again }, 223, 222), None);
        assert_eq!((w.generation, w.bound.calm), (4, 1));
    }

    #[test]
    fn a_reading_under_way_while_the_mode_changes_is_dropped() {
        let mut w = without_sleep(FIRST);
        TELLS.set((216, 5_000));
        // The first frame at which the reports are read again.
        assert_eq!(w.next, 0);
        let asked = std::cell::Cell::new(0);
        let change = w.frame(&told(), FREE, false, || {
            asked.set(asked.get() + 1);
            if asked.get() == 1 {
                Stamp { presented: 217, ..FIRST }
            } else {
                Stamp { generation: 3, since: 218, presented: 217 }
            }
        });
        assert_eq!((change, asked.get()), (None, 2));
        assert_eq!((w.generation, w.since, w.reading), (3, 218, Err(Unread::Not)));
        assert!(w.bound.without.is_none() && w.bound.calm == 0 && w.due());
    }

    #[test]
    fn a_verdict_stored_after_the_mode_changed_has_no_effect() {
        // Before the first mode is given nothing is CPU-bound.
        assert!(!cpu_bound_in(0, 0));
        assert!(cpu_bound_in(1, 1) && !cpu_bound_in(0, 1));
        let mut f = Frames::default();
        f.change(true);
        f.given(0);
        let verdict = f.stamp.generation;
        assert!(cpu_bound_in(verdict, f.stamp.generation));
        // Another boost: the frames on their way stay, the verdict does not.
        f.posted.push_back((7, true));
        f.change(true);
        f.given(9);
        assert_eq!((f.posted.len(), f.stamp.since), (1, 9));
        assert!(!cpu_bound_in(verdict, f.stamp.generation));
        // Off and on again: no earlier generation comes back.
        for (active, last) in [(false, 12), (true, 14)] {
            f.change(active);
            f.given(last);
            assert!(!cpu_bound_in(verdict, f.stamp.generation));
        }
        assert_eq!((f.stamp.generation, f.stamp.since), (4, 14));
    }

    /// [`Watch`], [`Frames`] and the verdict between them, as [`frame_load`]
    /// and [`tick_begin`] drive them on [`told`]'s driver.
    struct Paced {
        w: Watch,
        f: Frames,
        verdict: u64,
        boost: bool,
        last: u64,
    }

    impl Paced {
        /// With the mode just given, and nothing presented yet.
        fn on(boost: bool) -> Self {
            MODES.take();
            MODE_STATUS.set(0);
            let mut f = Frames::default();
            f.change(true);
            f.given(200);
            Self { w: Watch::new(), f, verdict: 0, boost, last: 200 }
        }

        /// In a stretch the processor limits, with a frame on its way.
        fn paused(boost: bool) -> Self {
            let mut s = Self::on(boost);
            s.f.posted.push_back((201, true));
            assert!((0..100).any(|_| s.frame(FREE, 5_000) == Some(Change::Begins)));
            assert_eq!(MODES.take(), [(0, 0)]);
            s
        }

        fn pace(&mut self, policy: CpuSleep, held: bool) -> bool {
            self.f.pace(&told(), self.boost, policy, self.verdict, held)
        }

        /// Presents the next frame with the one before it reported.
        fn frame(&mut self, load: Load, active: u32) -> Option<Change> {
            TELLS.set((self.last, active));
            self.last += 1;
            self.f.stamp.presented = self.last;
            let change = self.w.frame(&told(), load, false, || self.f.stamp);
            if let Some(change) = change {
                self.verdict = if change == Change::Begins { self.w.generation } else { 0 };
                self.pace(CpuSleep::Auto, false);
            }
            change
        }
    }

    #[test]
    fn a_cpu_bound_stretch_pauses_the_driver_and_nothing_else() {
        let mut s = Paced::on(true);
        s.f.posted.push_back((201, true));
        let (activation, stamp) = (s.f.activation, s.f.stamp);
        assert!((0..100).any(|_| s.frame(FREE, 5_000) == Some(Change::Begins)));
        assert!(!s.pace(CpuSleep::Auto, false));
        // Every frame after still counts in the same watch and is read.
        let usable = s.w.usable;
        for n in 1..=SHORT_STRETCH {
            assert_eq!(s.frame(FREE, 5_000), None);
            assert!(!s.pace(CpuSleep::Auto, false));
            assert_eq!(s.w.bound.without, Some(n));
        }
        assert!(s.w.usable >= usable + u64::from(SHORT_STRETCH) / WINDOW as u64);
        // Given once, not at every tick.
        assert_eq!(MODES.take(), [(0, 0)]);
        assert_eq!((s.f.activation, s.f.stamp.generation, s.f.stamp.since), (activation, stamp.generation, stamp.since));
        assert_eq!((s.w.generation, s.w.since), (stamp.generation, stamp.since));
        // The frame on its way is still marked through to its present.
        assert_eq!(s.f.tick_activation(), Some(activation));
        let mut marks = Vec::new();
        let mut mark = |frame, kind| marks.push((frame, kind));
        s.f.origin(|| unreachable!());
        s.f.submit_start(&mut mark);
        let (frame, _) = s.f.present(|| unreachable!(), &mut mark);
        s.f.present_end(frame, &mut mark);
        let kinds = [Kind::SubmitStart, Kind::SubmitEnd, Kind::PresentStart, Kind::PresentEnd];
        assert_eq!(marks, kinds.map(|kind| (201, kind)));
    }

    #[test]
    fn whatever_ends_a_stretch_gives_the_driver_its_mode_back_at_that_frame() {
        let ends = |load: Load, active: u32, boost: bool| {
            let mut s = Paced::paused(boost);
            let generation = s.f.stamp.generation;
            let why = (0..2 * WINDOW).find_map(|_| s.frame(load, active));
            assert_eq!(MODES.take(), [(1, u8::from(boost))]);
            assert!(s.pace(CpuSleep::Auto, false) && !s.f.paused);
            assert_eq!((s.f.stamp.generation, s.w.generation), (generation, generation));
            why
        };
        for boost in [false, true] {
            assert_eq!(ends(FREE, 24_000, boost), Some(Change::Ends(Keeps::GpuBusy)));
            assert_eq!(ends(Load { gpu_wait_us: 2_000, ..FREE }, 5_000, boost), Some(Change::Ends(Keeps::GpuWait)));
            assert_eq!(ends(Load { present_us: 20_000, ..FREE }, 5_000, boost), Some(Change::Ends(Keeps::Present)));
            assert_eq!(ends(Load { paced_us: 2_000, ..FREE }, 5_000, boost), Some(Change::Ends(Keeps::Cap)));
            // The driver fills its reports no longer while paused.
            assert_eq!(ends(FREE, 0, boost), Some(Change::Ends(Keeps::Unread)));
        }
        // Generation asked for since: the tick does not wait for a present.
        let mut s = Paced::paused(true);
        assert!(s.pace(CpuSleep::Auto, true));
        assert_eq!(MODES.take(), [(1, 1)]);
    }

    #[test]
    fn never_pauses_at_the_first_tick_and_always_not_at_all() {
        let mut s = Paced::on(true);
        assert!(!s.pace(CpuSleep::Never, false));
        assert!(!s.pace(CpuSleep::Never, false));
        assert!(s.pace(CpuSleep::Never, true));
        assert_eq!(MODES.take(), [(0, 0), (1, 1)]);
        s.verdict = s.f.stamp.generation;
        assert!(s.pace(CpuSleep::Always, false));
        assert!(MODES.take().is_empty());
        // With the mode off the driver is left alone.
        s.f.change(false);
        s.pace(CpuSleep::Never, false);
        assert!(MODES.take().is_empty());
    }

    #[test]
    fn a_mode_given_while_paused_ends_the_pause_with_its_verdict() {
        let mut s = Paced::paused(false);
        // [`give`] has just given the driver another boost, as a whole mode.
        s.boost = true;
        s.f.change(true);
        s.f.given(s.last);
        assert!(s.pace(CpuSleep::Auto, false));
        assert!(MODES.take().is_empty());
    }

    #[test]
    fn the_sleep_goes_by_the_mode_the_driver_took() {
        let mut s = Paced::on(false);
        s.verdict = s.f.stamp.generation;
        MODE_STATUS.set(-1);
        assert!(s.pace(CpuSleep::Auto, false));
        MODE_STATUS.set(0);
        assert!(!s.pace(CpuSleep::Auto, false));
        s.verdict = 0;
        MODE_STATUS.set(-1);
        assert!(!s.pace(CpuSleep::Auto, false));
        MODE_STATUS.set(0);
        assert!(s.pace(CpuSleep::Auto, false));
        assert_eq!(MODES.take(), [(0, 0), (0, 0), (1, 0), (1, 0)]);
    }

    #[test]
    fn the_menu_shows_nothing_of_a_pause() {
        let (off, on, boost) = (Mode::Off as u8, Mode::On as u8, Mode::Boost as u8);
        for wanted in [on, boost] {
            let mut s = Paced::paused(wanted == boost);
            // What the line goes by: the mode given and its activation.
            assert!(s.f.paused && s.f.active);
            assert_eq!(status_of(wanted, wanted, s.f.active, None), "");
            assert!(s.pace(CpuSleep::Auto, true));
            assert_eq!(status_of(wanted, wanted, s.f.active, None), "");
        }
        // The lines it does show are as before.
        assert_eq!(status_of(boost, on, true, None), "Given to the driver at the title's next frame.");
        assert_eq!(status_of(on, on, false, None), "The driver refused the mode.");
        assert_eq!(status_of(on, on, false, Some("no host device")), "Not there: no host device.");
        assert_eq!(status_of(off, off, false, Some("no host device")), "");
    }

    #[test]
    fn a_cached_reading_ages_at_every_frame_between_two_calls() {
        let mut w = without_sleep(FIRST);
        // The driver answers with the same frame from here on. The stretch
        // outlasts that only up to the limit, also between two calls.
        let newest = w.seen;
        let ends: Vec<_> = (217..=300).filter_map(|n| present(&mut w, FIRST, n, newest).map(|to| (n, to))).collect();
        assert_eq!(ends, [(newest + STALE + 1, Change::Ends(Keeps::Unread))]);
        // One call, then frame numbers that run ahead before the next.
        let mut w = Watch::new();
        present(&mut w, FIRST, 201, 200);
        assert_eq!((w.reading.map(|r| r.behind), w.bound.calm), (Ok(1), 1));
        present(&mut w, FIRST, 201 + STALE, 200);
        assert_eq!((w.next, w.reading, w.bound.calm), (2, Err(Unread::Stale(STALE + 1)), 0));
    }

    #[test]
    fn reports_that_do_not_go_on_never_begin_a_stretch() {
        let mut w = Watch::new();
        for n in 201..=400 {
            assert_eq!(present(&mut w, FIRST, n, 200), None, "{n}");
            assert!(w.bound.calm <= WINDOW as u32, "{n}");
        }
        // Nor do reports that go back.
        let mut w = Watch::new();
        for n in 201..=300 {
            assert_eq!(present(&mut w, FIRST, n, 400 - n), None, "{n}");
        }
        // The first call counts, the second finds the same frame.
        let mut w = Watch::new();
        for n in 201..=205 {
            present(&mut w, FIRST, n, 200);
        }
        assert_eq!((w.reading, w.bound.calm), (Err(Unread::Frozen(200)), 0));
        // With new reports it begins after the usual count.
        let begins: Vec<u64> = (206..=230).filter(|&n| present(&mut w, FIRST, n, n - 1).is_some()).collect();
        assert_eq!(begins, [208 + u64::from(CALM_FRAMES)]);
    }

    #[test]
    fn a_driver_without_reports_or_that_refuses_them_gives_no_reading() {
        unsafe extern "C" fn mode(_: *mut c_void, _: *mut SleepMode) -> i32 {
            0
        }
        unsafe extern "C" fn sleep(_: *mut c_void) -> i32 {
            0
        }
        unsafe extern "C" fn marker(_: *mut c_void, _: *mut Marker) -> i32 {
            0
        }
        unsafe extern "C" fn refuses(_: *mut c_void, results: *mut LatencyResults) -> i32 {
            // SAFETY: the caller's structure. Filled, and still refused.
            unsafe { (*results).reports = reports(200, 5_000) };
            -9
        }
        unsafe extern "C" fn empty(_: *mut c_void, results: *mut LatencyResults) -> i32 {
            // SAFETY: the caller's structure.
            i32::from(unsafe { (*results).version } != 0x1_3C28)
        }
        let mut api = Api { device: 0, set_sleep_mode: mode, sleep, marker, latency: None };
        let mut w = Watch::new();
        w.read(&api, 200);
        assert_eq!((w.reading, w.readings), (Err(Unread::NoFunction), 0));
        api.latency = Some(refuses);
        w.read(&api, 200);
        assert_eq!(w.reading, Err(Unread::Refused(-9)));
        // What the refused call left is not taken for the next one's.
        api.latency = Some(empty);
        w.read(&api, 200);
        assert_eq!(w.reading, Err(Unread::Few));
        assert_eq!((w.readings, w.usable), (2, 0));
    }

    #[test]
    fn cpu_bound_frames_drop_the_sleep_and_a_busy_card_returns_it() {
        let mut s = begun();
        // Between the two thresholds it stays as it is.
        assert_eq!(until(&mut s, FREE, 92, 1000), None);
        assert_eq!(until(&mut s, FREE, 96, 1000), Some((1, Change::Ends(Keeps::GpuBusy))));
        assert_eq!(until(&mut s, FREE, 92, 1000), None);
        // A GPU-bound frame under the driver's sleep: nothing waits for it.
        assert_eq!(until(&mut CpuBound::new(), FREE, 97, 2000), None);
    }

    #[test]
    fn one_waiting_frame_returns_the_sleep_at_once_and_restarts_the_count() {
        for (waited, why) in [
            (Load { gpu_wait_us: 2_000, ..FREE }, Keeps::GpuWait),
            (Load { paced_us: 2_000, ..FREE }, Keeps::Cap),
        ] {
            let mut s = begun();
            assert_eq!(s.frame(waited, Some(50), false), Some(Change::Ends(why)));
            // A wait every few frames never lets it go again.
            for _ in 0..200 {
                assert_eq!(until(&mut s, FREE, 50, CALM_FRAMES - 1), None);
                assert_eq!(s.frame(waited, Some(50), false), None);
            }
        }
    }

    #[test]
    fn the_frame_cap_ends_a_stretch_without_a_longer_wait_for_the_next() {
        // The menu at its cap, as a run logged it.
        let capped = Load { paced_us: 2_270, ..FREE };
        let mut s = CpuBound::new();
        for _ in 0..20 {
            assert_eq!(until(&mut s, FREE, 25, 40), Some((CALM_FRAMES, Change::Begins)));
            assert_eq!(s.frame(capped, Some(25), false), Some(Change::Ends(Keeps::Cap)));
            assert_eq!(s.need, CALM_FRAMES);
        }
        // At the cap with a busy card, the card is the reason.
        let mut s = begun();
        assert_eq!(s.frame(capped, Some(97), false), Some(Change::Ends(Keeps::GpuBusy)));
        assert_eq!(s.need, 2 * CALM_FRAMES);
        // A wait for the card costs the next stretch too.
        let mut s = begun();
        assert!(s.frame(Load { gpu_wait_us: 2_000, ..FREE }, Some(25), false).is_some());
        assert_eq!(s.need, 2 * CALM_FRAMES);
    }

    #[test]
    fn presents_held_by_the_screen_keep_the_sleep() {
        let blocked = Load { present_us: 6_000, ..FREE };
        assert_eq!(until(&mut CpuBound::new(), blocked, 50, 1000), None);
        assert_eq!(until(&mut begun(), blocked, 50, 10).map(|r| r.1), Some(Change::Ends(Keeps::Present)));
    }

    #[test]
    fn generation_or_a_limit_returns_the_sleep_without_a_penalty() {
        let mut s = CpuBound::new();
        assert!((0..1000).all(|_| s.frame(FREE, Some(40), true).is_none()));
        assert_eq!(until(&mut s, FREE, 40, 40), Some((CALM_FRAMES, Change::Begins)));
        assert_eq!(s.frame(FREE, Some(40), true), Some(Change::Ends(Keeps::Pacing)));
        assert_eq!(s.need, CALM_FRAMES);
    }

    #[test]
    fn a_scene_at_the_edge_of_both_limits_switches_ever_less() {
        // Idle under the sleep, busy without it: the worst case.
        let mut s = CpuBound::new();
        let mut switches = 0;
        for _ in 0..10_000 {
            let busy = if s.without.is_some() { 97 } else { 70 };
            switches += u32::from(s.frame(FREE, Some(busy), false).is_some());
        }
        assert_eq!(s.need, CALM_MOST);
        assert!(switches < 60, "{switches}");
        // A long stretch clears it.
        assert!(until(&mut s, FREE, 50, 2 * CALM_MOST).is_some() || s.without.is_some());
        until(&mut s, FREE, 50, SHORT_STRETCH + 1);
        assert_eq!(s.need, CALM_FRAMES);
    }

    /// Whether the update thread sleeps and the markers go after the mode
    /// is given: what [`give`] records for the backend's answer.
    fn runs(wanted: u8, reserved: bool, force: bool, dlss: bool, given: bool) -> bool {
        active_after(effective(wanted, reserved, force, dlss).0, given)
    }

    #[test]
    fn effective_off_stops_reflex_and_frame_generation_keeps_it() {
        let (off, on, boost) = (Mode::Off as u8, Mode::On as u8, Mode::Boost as u8);
        // Off from the start, before the first tick: no sleep, no markers.
        assert!(!runs(off, false, false, false, true));
        // Toggled at run time: on, off, boost, off.
        assert!(runs(on, false, false, false, true));
        assert!(!runs(off, false, false, false, true));
        assert!(runs(boost, false, false, false, true));
        assert!(!runs(off, false, false, false, true));
        // DLSS frame generation takes over with the mode off: promoted to
        // on, so its markers go; when it stops, off stops them again.
        assert!(runs(off, false, false, true, true));
        assert!(!runs(off, false, false, false, true));
        // XeSS frame generation reserves latency for XeLL: paused whatever
        // was asked, unless forced; back when it returns the reservation.
        for wanted in [off, on, boost] {
            assert!(!runs(wanted, true, false, false, true));
            assert!(!runs(wanted, true, false, true, true));
            assert_eq!(runs(wanted, true, true, false, true), wanted != off);
        }
        assert!(runs(on, false, false, false, true));
        // Refused by the backend: nothing in any case.
        for (wanted, dlss) in [(off, true), (on, false), (boost, true)] {
            assert!(!runs(wanted, false, false, dlss, false));
        }
    }


    #[test]
    fn deactivation_discards_frames_and_stale_callbacks() {
        let mut f = Frames::default();
        f.change(true);
        let old = f.tick_activation().unwrap();
        let mut marks = Vec::new();
        let mut mark = |frame, kind| marks.push((frame, kind));
        f.tick_begun(old, 1, &mut mark);
        f.built();
        f.posted(0, || unreachable!());
        f.origin(|| unreachable!());
        f.present(|| unreachable!(), &mut mark);
        f.posted(0, || 2);
        f.change(false);
        assert!(f.tick_activation().is_none());
        f.change(true);
        assert!(f.posted.is_empty());
        assert!(!f.tick_begun(old, 3, &mut mark));
        f.tick_ended(&mut mark);
        assert!(f.present_end(1, &mut mark).is_none());
        assert_eq!(marks, [(1, Kind::SimulationStart), (1, Kind::SubmitStart), (1, Kind::SubmitEnd), (1, Kind::PresentStart)]);
    }

    /// Every number's markers, in the order given.
    fn script(steps: &[&str]) -> Vec<(u64, Kind)> {
        let mut s = Frames::default();
        s.change(true);
        let mut next = 100;
        let mut out = Vec::new();
        let mut new = || {
            next += 1;
            next
        };
        for step in steps {
            let mut mark = |frame, kind| out.push((frame, kind));
            match *step {
                "tick" => {
                    let f = new();
                    out.push((f, Kind::SimulationStart));
                    out.push((f, Kind::SimulationEnd));
                    s.posted.push_back((f, true));
                }
                "own" => s.posted.push_back((new(), false)),
                "origin" => s.origin(&mut new),
                "flip" => s.submit_start(&mut mark),
                "present" => {
                    let (f, _) = s.present(&mut new, &mut mark);
                    s.present_end(f, &mut mark);
                }
                other => panic!("{other}"),
            }
        }
        out
    }

    /// Each number that reaches a present has its six markers once, in
    /// order; one that does not has only a simulation.
    fn balanced(marks: &[(u64, Kind)]) {
        use Kind::*;
        let mut frames: Vec<u64> = marks.iter().map(|m| m.0).collect();
        frames.dedup();
        frames.sort_unstable();
        frames.dedup();
        for f in frames {
            let kinds: Vec<Kind> = marks.iter().filter(|m| m.0 == f).map(|m| m.1).collect();
            let full = [SimulationStart, SimulationEnd, SubmitStart, SubmitEnd, PresentStart, PresentEnd];
            assert!(
                kinds == full || kinds == [SimulationStart, SimulationEnd],
                "frame {f}: {kinds:?}"
            );
        }
    }

    #[test]
    fn the_submission_begins_after_the_flip_wait_not_at_the_origin() {
        use Kind::*;
        let marks = script(&["tick", "origin", "flip", "present"]);
        assert_eq!(
            marks,
            [
                (101, SimulationStart),
                (101, SimulationEnd),
                (101, SubmitStart),
                (101, SubmitEnd),
                (101, PresentStart),
                (101, PresentEnd)
            ]
        );
        // Nothing is marked at the origin event itself.
        assert_eq!(script(&["tick", "origin"]).len(), 2);
        // The flip's sleep falls between the origin and the flip's return,
        // outside the submission.
        let at_origin = script(&["tick", "origin"]);
        let at_flip = script(&["tick", "origin", "flip"]);
        assert_eq!(at_flip[at_origin.len()..], [(101, SubmitStart)]);
    }

    #[test]
    fn a_second_flip_wait_or_one_outside_a_frame_marks_nothing() {
        let marks = script(&["tick", "origin", "flip", "flip", "present", "flip", "flip"]);
        assert_eq!(marks.iter().filter(|m| m.1 == Kind::SubmitStart).count(), 1);
        balanced(&marks);
        // A flip wait before any origin event makes no number.
        assert!(script(&["flip"]).is_empty());
    }

    #[test]
    fn without_a_flip_wait_the_submission_begins_at_the_present() {
        let marks = script(&["tick", "origin", "present", "tick", "origin", "present"]);
        balanced(&marks);
        assert_eq!(marks.len(), 12);
    }

    #[test]
    fn frames_no_tick_simulated_carry_a_whole_sequence() {
        // The loading screen (posted with no tick), an origin with nothing
        // posted, a present with no origin, and ticks around them.
        for steps in [
            &["own", "origin", "flip", "present"][..],
            &["origin", "flip", "present"],
            &["origin", "present"],
            &["present"],
            &["tick", "origin", "flip", "present", "own", "origin", "flip", "present", "tick", "origin", "present"],
            &["tick", "tick", "origin", "flip", "present", "present"],
        ] {
            let marks = script(steps);
            balanced(&marks);
            let presents = steps.iter().filter(|s| **s == "present").count();
            assert_eq!(marks.iter().filter(|m| m.1 == Kind::PresentStart).count(), presents, "{steps:?}");
            for &(f, kind) in &marks {
                if matches!(kind, Kind::SubmitStart | Kind::PresentStart) {
                    let sim = marks.iter().position(|&m| m == (f, Kind::SimulationStart));
                    let at = marks.iter().position(|&m| m == (f, kind));
                    assert!(sim < at, "{steps:?}: frame {f} {kind:?} before its simulation");
                }
            }
        }
    }

    #[test]
    fn a_tick_that_builds_no_frame_has_only_its_simulation() {
        let marks = script(&["tick", "tick", "origin", "flip", "present"]);
        balanced(&marks);
        // The first tick's number reached the present: posted frames are
        // taken oldest first.
        assert!(marks.contains(&(101, Kind::PresentStart)));
        assert!(!marks.contains(&(102, Kind::SubmitStart)));
    }

    #[test]
    fn reflex_off_under_streamline_neither_sleeps_nor_marks() {
        let (off, on, boost) = (Mode::Off as u8, Mode::On as u8, Mode::Boost as u8);
        // Streamline (or NVAPI) took the mode: only on and boost leave
        // anything to do.
        assert!(!active_after(off, true));
        assert!(active_after(on, true));
        assert!(active_after(boost, true));
        // Refused: nothing, whatever was asked.
        for wanted in [off, on, boost] {
            assert!(!active_after(wanted, false));
        }
    }

    #[test]
    fn the_mode_is_given_again_for_a_new_limit_only_while_on() {
        let (off, on) = (Mode::Off as u8, Mode::On as u8);
        assert!(stale(NONE, off, 0, 0));
        assert!(stale(off, on, 0, 0));
        assert!(!stale(on, on, 16_667, 16_667));
        assert!(stale(on, on, 16_667, 8_333));
        assert!(!stale(off, off, 16_667, 8_333));
    }

    #[test]
    fn the_frame_limit_is_off_by_default_and_opt_in() {
        assert_eq!(limit_us(Duration::from_micros(16_667), true), 16_667);
        assert_eq!(limit_us(Duration::from_micros(25_000), true), 25_000);
        assert_eq!(limit_us(Duration::from_micros(16_667), false), 0);
        assert_eq!(limit_us(Duration::from_secs(1 << 40), true), u32::MAX);
        for asked in [None, Some(""), Some("0"), Some("off"), Some("FALSE"), Some(" no ")] {
            assert!(!default_off(asked));
        }
        for asked in ["1", "on", "TRUE", " yes "] {
            assert!(default_off(Some(asked)));
        }
    }

    #[test]
    fn any_frame_generator_suppresses_reflex_frame_limit() {
        assert!(!any_fg(false, 0, false));
        assert!(any_fg(true, 0, false));
        assert!(any_fg(false, 1, false)); // FSR FG 2x
        assert!(any_fg(false, 2, false)); // 3x FG
        assert!(any_fg(false, 0, true)); // XeFG
        let on = Mode::On as u8;
        for limit in [16_667, 25_000, 33_333] {
            let generated = output_limit(limit, any_fg(false, 1, false));
            assert_eq!(generated, 0);
            assert!(stale(on, on, limit, generated));
            assert_eq!(output_limit(limit, any_fg(false, 0, false)), limit);
            assert!(stale(on, on, generated, limit));
        }
    }

    #[test]
    fn fallback_applies_latest_request_and_keeps_streamline_promotion() {
        for mode in [Mode::Off, Mode::On, Mode::Boost] {
            let wanted = mode as u8;
            assert_eq!(effective(wanted, true, false, false), (Mode::Off as u8, true));
            assert_eq!(effective(wanted, true, true, false), (wanted, false));
            for force in [false, true] {
                assert_eq!(effective(wanted, false, force, false), (wanted, false));
                assert_eq!(effective(wanted, false, force, true), (wanted.max(Mode::On as u8), false));
            }
        }
    }
}
