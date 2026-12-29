//! V-Sync at half, a third or a quarter of the screen's rate (`docs/PC_RENDER.md`, "Pace"). A limit of 30 frames a second on a screen of 60 is two
//! refreshes for each frame. A clock of its own drifts against the screen's, and then one frame stays for one refresh and another for three. So where
//! the limit is a whole number of refreshes, two to four, the present itself waits for so many, and the clock of the engine's frames
//! ([`super::pace`]) runs a thousandth faster than that, so as to be never the one that is waited for. After the present the queue of pictures is let
//! run empty but for one, or each frame would be shown two late.
//!
//! Not with generated pictures or Frame Warp, whose presents have a time of their own. `LARP_VSYNC_HOLD=0`: a present waits for one refresh. From
//! Tequila's `crates/larp-gpu/src/host/vblanks.rs`, which has it from larp-more-better v0.6.3 (GPL-3.0-or-later).
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Dxgi::{DXGI_FRAME_STATISTICS, IDXGISwapChain3};

/// Refreshes in so many seconds, a fraction (60000/1001 is NTSC's 59.94).
pub(super) type Rate = (u32, u32);

const SECOND: u128 = 1_000_000_000;
const MOST: u32 = 4;
/// So many pictures may wait for the screen, and with more than so many the count means something else.
const AHEAD: u32 = 1;
const ODD: u32 = 16;

/// For how many refreshes a frame of this length stays: one, unless it is within half a hundredth of two to four of them.
fn refreshes(rate: Rate, frame: Duration) -> u32 {
    if rate.1 == 0 || rate.0 <= rate.1 {
        return 1;
    }
    let (frame, one) = (u128::from(rate.0) * frame.as_nanos(), u128::from(rate.1) * SECOND);
    let n = (frame + one / 2) / one;
    let fits = (2..=u128::from(MOST)).contains(&n) && frame.abs_diff(n * one) * 200 <= n * one;
    if fits { n as u32 } else { 1 }
}

/// How long the engine's frames are meanwhile: somewhat shorter.
fn shorter(rate: Rate, n: u32) -> Duration {
    Duration::from_nanos((u128::from(n) * u128::from(rate.1) * SECOND * 999 / (u128::from(rate.0.max(1)) * 1000)) as u64)
}

/// Nanoseconds a frame is to be long by the limit alone.
static FRAME: AtomicU64 = AtomicU64::new(0);
/// Publish the interval that matched the display together with its shorter clock tick.
/// Otherwise the first 30 Hz film frame can inherit a 60 Hz tick from the last present.
static HELD: AtomicU64 = AtomicU64::new(0);

fn alignment(frame: Duration, tick: Duration) -> u64 {
    // At most four refreshes, each shorter than a second, plus 0.5% tolerance. Both fit in 32 bits.
    (frame.as_nanos() as u64) << 32 | tick.as_nanos() as u64
}

fn aligned(frame: Duration, held: u64, check: bool) -> Duration {
    if held == 0 || check && frame.as_nanos() != u128::from(held >> 32) {
        frame
    } else {
        frame.min(Duration::from_nanos(held & u64::from(u32::MAX)))
    }
}

/// The engine's frames are to be so long by its own wish and the player's limit: how long they are.
pub(super) fn paced(frame: Duration) -> Duration {
    FRAME.store(frame.as_nanos() as u64, Relaxed);
    aligned(frame, HELD.load(Relaxed), super::pace::opt2())
}

/// How long a frame is to be by the limit, in microseconds (0: nobody has said).
pub(super) fn frame_us() -> u32 {
    u32::try_from(FRAME.load(Relaxed) / 1000).unwrap_or(u32::MAX)
}

/// How many refreshes the next present waits for. `alone`: V-Sync is on, and nothing but the limit says when the present is.
pub(super) fn held(window: usize, alone: bool) -> u32 {
    static ON: OnceLock<bool> = OnceLock::new();
    static SAID: AtomicU32 = AtomicU32::new(1);
    let on = || *ON.get_or_init(|| !std::env::var("LARP_VSYNC_HOLD").is_ok_and(|v| matches!(v.trim(), "0" | "off")));
    let frame = Duration::from_nanos(FRAME.load(Relaxed));
    let rate = if alone && on() { rate_of(window) } else { None };
    let n = rate.map_or(1, |rate| refreshes(rate, frame));
    HELD.store(rate.filter(|_| n > 1).map_or(0, |rate| alignment(frame, shorter(rate, n))), Relaxed);
    if SAID.swap(n, Relaxed) != n {
        tracing::info!("pace: with V-Sync each frame of {frame:?} stays for {n} refreshes (the screen has {rate:?} a second)");
    }
    n
}

/// After a present that waits for `n` refreshes: until no more than one picture waits for the screen. (Where nobody knows, it goes on at once.)
fn drain(n: u32, mut waiting: impl FnMut() -> Option<u32>, mut refresh: impl FnMut() -> bool) -> u32 {
    let mut waited = 0;
    while (2..=MOST).contains(&n) && waited < n && waiting().is_some_and(|n| (AHEAD + 1..=ODD).contains(&n)) && refresh() {
        waited += 1;
    }
    waited
}

/// [`drain`] for a window's pictures.
pub(super) fn drain_window(swap: &IDXGISwapChain3, n: u32) {
    let mut screen = None;
    let waiting = || {
        let mut said = DXGI_FRAME_STATISTICS::default();
        // SAFETY: plain questions of a live object, and room for the answer.
        unsafe {
            let sent = swap.GetLastPresentCount().ok()?;
            swap.GetFrameStatistics(&mut said).ok()?;
            Some(sent.wrapping_sub(said.PresentCount))
        }
    };
    let refresh = || {
        // SAFETY: as above; a wait on a live object.
        unsafe { screen.get_or_insert_with(|| swap.GetContainingOutput().ok()).as_ref().is_some_and(|screen| screen.WaitForVBlank().is_ok()) }
    };
    drain(n, waiting, refresh);
}

type Mode = Option<([u16; 32], u32)>;
/// When Windows was asked last, for which window, and what it said.
type Seen = (Instant, usize, Mode, Option<Rate>);
static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
/// So long an answer holds.
const HOLDS: Duration = Duration::from_secs(5);

/// The exact rate of the screen a window is on. Windows is asked again when the screen or its mode is another one.
fn rate_of(window: usize) -> Option<Rate> {
    let later: fn(usize) -> bool = if super::pace::opt2() { ask_beside } else { |_| false };
    rate_in(&SEEN, window, Instant::now(), HOLDS, later, asked).1
}

/// The auto cap used to call EnumDisplaySettingsW under the frame clock's lock once a second.
/// Share the present's background check, keeping the cap's whole-Hz rate and one-second interval.
pub(super) fn cap_refresh(window: usize) -> Option<Duration> {
    let (_, hz) = rate_in(&SEEN, window, Instant::now(), Duration::from_secs(1), ask_beside, asked).0?;
    Some(Duration::from_secs(1) / hz)
}

/// [`rate_of`]. What it knew of the same window goes on until `later` has asked (it says whether it will); else it asks right here with `ask`.
fn rate_in(
    seen: &Mutex<Option<Seen>>,
    window: usize,
    now: Instant,
    age: Duration,
    later: impl FnOnce(usize) -> bool,
    ask: impl FnOnce(usize, Option<Seen>) -> (Mode, Option<Rate>),
) -> (Mode, Option<Rate>) {
    let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((when, of, mode, rate)) = seen.as_mut().filter(|seen| seen.1 == window) {
        if now.saturating_duration_since(*when) < age {
            return (*mode, *rate);
        }
        if later(*of) {
            *when = now;
            return (*mode, *rate);
        }
    }
    let (mode, rate) = ask(window, *seen);
    *seen = Some((Instant::now(), window, mode, rate));
    (mode, rate)
}

fn asked(window: usize, seen: Option<Seen>) -> (Mode, Option<Rate>) {
    let mode = super::refresh::mode_of(window);
    let rate = match seen {
        Some((_, _, before, rate)) if before == mode => rate,
        _ => mode.and_then(|(screen, hertz)| exact(&screen).or(Some((hertz, 1)))),
    };
    (mode, rate)
}

/// Windows may take milliseconds to say it, and more where a screen comes or goes: the present that finds the answer old is not kept waiting for a new
/// one. Whether the thread that asks has the question.
fn ask_beside(window: usize) -> bool {
    static ASKS: OnceLock<Option<SyncSender<usize>>> = OnceLock::new();
    let asks = ASKS.get_or_init(|| {
        let (asks, asked_for) = sync_channel::<usize>(1);
        let work = move || {
            for window in asked_for {
                let before = *SEEN.lock().unwrap_or_else(PoisonError::into_inner);
                let (mode, rate) = asked(window, before);
                answered(&SEEN, window, mode, rate);
            }
        };
        std::thread::Builder::new().name("pc-vblanks".into()).spawn(work).ok()?;
        Some(asks)
    });
    // (Full: it is still at the last question, which was the same.)
    asks.as_ref().is_some_and(|asks| !matches!(asks.try_send(window), Err(TrySendError::Disconnected(_))))
}

/// The answer to a question of before; the title may have another window by now, of which it says nothing.
fn answered(seen: &Mutex<Option<Seen>>, window: usize, mode: Mode, rate: Option<Rate>) {
    if let Some(seen) = seen.lock().unwrap_or_else(PoisonError::into_inner).as_mut().filter(|seen| seen.1 == window) {
        (seen.2, seen.3) = (mode, rate);
    }
}

/// The rate of the screen of this name, as Windows has it for its paths. (A mode's own number is a whole one: 59 for 59.94.)
pub(super) fn exact(screen: &[u16; 32]) -> Option<Rate> {
    use windows_sys::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
        DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
    };
    // SAFETY: plain questions, with as much room as Windows says it needs; structures of numbers alone, for which noughts are values.
    unsafe {
        let (mut paths, mut modes) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) != 0 {
            return None;
        }
        let mut path = vec![std::mem::zeroed::<DISPLAYCONFIG_PATH_INFO>(); paths as usize];
        let mut mode = vec![std::mem::zeroed::<DISPLAYCONFIG_MODE_INFO>(); modes as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, path.as_mut_ptr(), &mut modes, mode.as_mut_ptr(), std::ptr::null_mut()) != 0 {
            return None;
        }
        path.truncate(paths as usize);
        path.iter().find_map(|path| {
            let mut name: DISPLAYCONFIG_SOURCE_DEVICE_NAME = std::mem::zeroed();
            name.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            };
            let rate = path.targetInfo.refreshRate;
            let its = DisplayConfigGetDeviceInfo((&raw mut name.header).cast()) == 0 && same(&name.viewGdiDeviceName, screen);
            (its && rate.Numerator != 0 && rate.Denominator != 0).then_some((rate.Numerator, rate.Denominator))
        })
    }
}

fn same(a: &[u16; 32], b: &[u16; 32]) -> bool {
    let name = |of: &[u16; 32]| String::from_utf16_lossy(of.split(|&c| c == 0).next().unwrap_or_default());
    name(a).eq_ignore_ascii_case(&name(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fps(n: u64) -> Duration {
        Duration::from_micros((1_000_000 + n / 2) / n)
    }

    /// The cases of Tequila's own tests.
    #[test]
    fn a_limit_that_divides_the_rate_stays_for_so_many() {
        for (rate, limit, n) in [((60, 1), 30, 2), ((60_000, 1001), 30, 2), ((120, 1), 60, 2), ((120, 1), 40, 3), ((120, 1), 30, 4), ((120_000, 1001), 40, 3)] {
            assert_eq!(refreshes(rate, fps(limit)), n, "{limit} on {rate:?}");
        }
        for (rate, limit) in [((60, 1), 60), ((60, 1), 45), ((144, 1), 60), ((240, 1), 30), ((60, 1), 120), ((0, 1), 30), ((60, 0), 30)] {
            assert_eq!(refreshes(rate, fps(limit)), 1, "{limit} on {rate:?}");
        }
        assert_eq!(refreshes((60, 1), Duration::ZERO), 1);
    }

    #[test]
    fn the_engines_clock_is_the_faster_one() {
        assert_eq!(shorter((60, 1), 2), Duration::from_nanos(33_300_000));
        assert_eq!(shorter((120, 1), 3), Duration::from_nanos(24_975_000));
        let ntsc = shorter((60_000, 1001), 2);
        assert!(ntsc < Duration::from_nanos(33_366_667) && ntsc > Duration::from_millis(33));
    }

    #[test]
    fn a_new_film_rate_does_not_inherit_the_previous_refresh_count() {
        let play = alignment(fps(60), shorter((120, 1), 2));
        let film = alignment(fps(30), shorter((120, 1), 4));
        assert_eq!(aligned(fps(30), play, false), shorter((120, 1), 2));
        assert_eq!(aligned(fps(30), play, true), fps(30));
        assert_eq!(aligned(fps(30), film, true), shorter((120, 1), 4));
        assert_eq!(aligned(fps(60), film, true), fps(60));
        assert_eq!(aligned(fps(60), play, true), shorter((120, 1), 2));
        assert_eq!(aligned(fps(60), 0, true), fps(60));
    }

    #[test]
    fn the_queue_runs_empty_but_for_one() {
        let run = |n: u32, mut queue: u32| {
            let queue = std::cell::RefCell::new(&mut queue);
            drain(n, || Some(**queue.borrow()), || {
                **queue.borrow_mut() -= 1;
                true
            })
        };
        assert_eq!([run(2, 3), run(2, 2), run(2, 1), run(2, 0), run(3, 9), run(1, 3), run(2, 17)], [2, 1, 0, 0, 3, 0, 0]);
        assert_eq!(drain(2, || None, || true), 0, "nobody knows");
        assert_eq!(drain(2, || Some(3), || false), 0, "the screen is gone");
    }

    #[test]
    fn the_auto_cap_keeps_the_mode_rate_while_windows_is_asked_again() {
        let start = Instant::now();
        let old = (Some(([7; 32], 59)), Some((60_000, 1001)));
        let seen = Mutex::new(Some((start, 1, old.0, old.1)));
        let now = start + Duration::from_secs(1);
        let mut asks = 0;
        let mut read = |age| rate_in(&seen, 1, now, age, |_| { asks += 1; true }, |_, _| panic!("asked under the frame clock"));
        assert_eq!(read(HOLDS), old);
        assert_eq!(read(Duration::from_secs(1)), old);
        answered(&seen, 1, Some(([8; 32], 144)), Some((144, 1)));
        assert_eq!(read(Duration::from_secs(1)).0, Some(([8; 32], 144)));
        assert_eq!(asks, 1);
    }

    #[test]
    fn a_present_does_not_wait_for_what_windows_says_again() {
        fn rate_in(seen: &Mutex<Option<Seen>>, window: usize, now: Instant, later: impl FnOnce(usize) -> bool, ask: impl FnOnce(usize, Option<Seen>) -> (Mode, Option<Rate>)) -> Option<Rate> {
            super::rate_in(seen, window, now, HOLDS, later, ask).1
        }
        let mode = |hertz| Some(([7; 32], hertz));
        let (seen, start) = (Mutex::new(None), Instant::now());
        let never = |_, _| -> (Mode, Option<Rate>) { panic!("asked in the present") };
        // The first time, and for another window, it has to.
        assert_eq!(rate_in(&seen, 1, start, |_| panic!("nothing is known yet"), |_, _| (mode(60), Some((60, 1)))), Some((60, 1)));
        assert_eq!(rate_in(&seen, 1, start, |_| panic!("the answer is new"), never), Some((60, 1)));
        // Then once every so often, beside it.
        let (old, mut times) = (Instant::now() + HOLDS, 0);
        for _ in 0..3 {
            let later = |window| {
                times += 1;
                window == 1
            };
            assert_eq!(rate_in(&seen, 1, old, later, never), Some((60, 1)));
        }
        assert_eq!(times, 1);
        answered(&seen, 1, mode(120), Some((120, 1)));
        assert_eq!(rate_in(&seen, 1, old, |_| false, never), Some((120, 1)));
        assert_eq!(rate_in(&seen, 2, old, |_| panic!("of another window"), |_, _| (mode(75), Some((75, 1)))), Some((75, 1)));
        // An answer that comes too late says nothing of the new one.
        answered(&seen, 1, mode(60), Some((60, 1)));
        assert_eq!(rate_in(&seen, 2, Instant::now(), |_| false, never), Some((75, 1)));
        // `LARP_PC_PACE_OPT2=0`, or no thread to ask: right here.
        assert_eq!(rate_in(&seen, 2, Instant::now() + HOLDS, |_| false, |_, before| (mode(60), before.unwrap().3)), Some((75, 1)));
    }

    #[test]
    fn the_rate_of_this_screen_is_its_modes() {
        // (Without a screen there is nothing to compare.)
        if let Some((screen, hertz)) = super::super::refresh::mode_of(0)
            && let Some((n, d)) = exact(&screen)
        {
            assert!((f64::from(n) / f64::from(d) - f64::from(hertz)).abs() < 1.01, "{n}/{d} against {hertz}");
        }
    }
}
