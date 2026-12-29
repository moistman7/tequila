//! Reads the engine waits for, on a processor that has much to do ("Files" in docs/PC_SYSTEM.md).
//!
//! The threads that read have the rank of any other thread, and the engine's own are many: whoever has unpacked half a texture may be put aside for
//! some milliseconds while a frame waits for it. So the first two of them have a higher rank while they do what is urgent. That is for 60 ms in any
//! 100 at the most, and time spent waiting for the disk does not count. On a processor with 16 threads or fewer the frame's own threads would pay
//! for it: there only the first one is lifted, by one step, and only for a read that has waited too long already.
//!
//! From Tequila's `crates/larp-hle/src/modules/dstorage/shield.rs` (GPL-3.0-or-later), which has it from VODKA v0.9.1.
//! `LARP_DSTORAGE_SHIELD`: 1 on any processor, 0 on none.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_HIGHEST, THREAD_PRIORITY_NORMAL,
};

const LIMIT: Duration = Duration::from_millis(60);
const WINDOW: Duration = Duration::from_millis(100);
/// So many of the threads that read.
pub(super) const READERS: usize = 2;
/// A read that has waited so long is late, and one that is urgent is late sooner.
const LATE: Duration = Duration::from_millis(30);
const LATE_URGENT: Duration = Duration::from_millis(10);

/// What a read is lifted by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lift {
    No,
    /// By one step.
    Step,
    /// As far as it goes, while there is time left for that.
    Most,
}

pub(super) fn late(urgent: bool, waited: Duration) -> bool {
    waited >= LATE || urgent && waited >= LATE_URGENT
}

/// What is known of a read when its turn comes: whether it is of an urgent kind, whether it is a texture's, and how long it has waited.
pub(super) fn lift(on: bool, large: bool, reader: usize, urgent: bool, texture: bool, waited: Duration) -> Lift {
    let late = late(urgent, waited);
    if on && reader < READERS && (urgent || texture || late) {
        Lift::Most
    } else if late && (reader == 0 || large && reader < READERS) {
        Lift::Step
    } else {
        Lift::No
    }
}

/// Whether the first is on: as the player says, else by how many threads the processor has for frames.
pub(super) fn on(asked: Option<&str>, large: bool) -> bool {
    let is = |words: [&str; 4]| asked.is_some_and(|v| words.iter().any(|w| v.trim().eq_ignore_ascii_case(w)));
    if large { !is(["0", "off", "false", "no"]) } else { is(["1", "on", "true", "yes"]) }
}

/// What was used of the time there is.
struct Budget {
    spent: Duration,
    charges: VecDeque<(Instant, Duration)>,
}

impl Budget {
    fn available(&mut self, now: Instant) -> bool {
        while let Some(&(end, cost)) = self.charges.front()
            && now.saturating_duration_since(end) >= WINDOW
        {
            self.charges.pop_front();
            self.spent -= cost;
        }
        self.spent < LIMIT
    }

    fn charge(&mut self, now: Instant, all: Duration, disk: Duration) {
        let cost = all.saturating_sub(disk);
        self.available(now);
        self.spent += cost;
        self.charges.push_back((now, cost));
    }
}

static BUDGET: Mutex<Budget> = Mutex::new(Budget { spent: Duration::ZERO, charges: VecDeque::new() });

fn budget() -> MutexGuard<'static, Budget> {
    BUDGET.lock().unwrap_or_else(|e| e.into_inner())
}

thread_local! {
    /// This thread has a higher rank: since when, if that counts, and how much of it it waited for the disk.
    static ACTIVE: Cell<Option<(Option<Instant>, Duration)>> = const { Cell::new(None) };
}

/// The disk's part of a read.
pub(super) fn disk<T>(read: impl FnOnce() -> T) -> T {
    let Some((since @ Some(_), disk)) = ACTIVE.get() else { return read() };
    let before = Instant::now();
    let result = read();
    // (It may have ended meanwhile: [`end`].)
    if ACTIVE.get().is_some() {
        ACTIVE.set(Some((since, disk + before.elapsed())));
    }
    result
}

fn rank(rank: i32) -> bool {
    // SAFETY: this thread's own.
    unsafe { SetThreadPriority(GetCurrentThread(), rank) != 0 }
}

/// This thread's rank is a higher one until this goes.
pub(super) struct Raised(std::marker::PhantomData<*mut ()>);

static MOST: AtomicU64 = AtomicU64::new(0);
static STEPS: AtomicU64 = AtomicU64::new(0);
static LIMITED: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);

pub(super) fn line() -> String {
    format!(
        "shield_high={} shield_step={} shield_limited={} shield_failed={}",
        MOST.swap(0, Relaxed), STEPS.swap(0, Relaxed), LIMITED.swap(0, Relaxed), FAILED.swap(0, Relaxed)
    )
}

pub(super) fn raise(lift: Lift) -> Option<Raised> {
    if lift == Lift::No {
        return None;
    }
    let available = lift == Lift::Most && budget().available(Instant::now());
    if lift == Lift::Most && !available {
        LIMITED.fetch_add(1, Relaxed);
    }
    let most = available && rank(THREAD_PRIORITY_HIGHEST);
    if !most && !rank(THREAD_PRIORITY_ABOVE_NORMAL) {
        FAILED.fetch_add(1, Relaxed);
        return None;
    }
    (if most { &MOST } else { &STEPS }).fetch_add(1, Relaxed);
    ACTIVE.set(Some((most.then(Instant::now), Duration::ZERO)));
    Some(Raised(std::marker::PhantomData))
}

/// Adjacent urgent pieces can share one ABOVE_NORMAL interval. A disk retry
/// ends it even if the guard is still alive; never mistake that for a live step.
pub(super) fn adjust(raised: &mut Option<Raised>, lift: Lift) {
    if lift == Lift::Step && raised.is_some() && matches!(ACTIVE.get(), Some((None, _))) {
        return;
    }
    drop(raised.take());
    *raised = raise(lift);
}

/// This thread has its own rank again, if it was raised: also before it sleeps for longer.
pub(super) fn end() {
    let Some((since, disk)) = ACTIVE.take() else { return };
    // (The clock is stopped first: with its own rank it may be put aside at once.)
    let all = since.map(|since| since.elapsed());
    rank(THREAD_PRIORITY_NORMAL);
    if let Some(all) = all {
        budget().charge(Instant::now(), all, disk);
    }
}

impl Drop for Raised {
    fn drop(&mut self) {
        end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Threading::GetThreadPriority;

    fn mine() -> i32 {
        // SAFETY: this thread's own.
        unsafe { GetThreadPriority(GetCurrentThread()) }
    }

    #[test]
    fn a_rank_is_given_back() {
        let one = || {
            {
                let _raised = raise(Lift::Most);
                assert_eq!(disk(mine), THREAD_PRIORITY_HIGHEST);
                // (Before a pause.)
                end();
                assert_eq!(mine(), THREAD_PRIORITY_NORMAL);
            }
            {
                let _raised = raise(Lift::Step);
                assert_eq!(mine(), THREAD_PRIORITY_ABOVE_NORMAL);
            }
            assert_eq!(mine(), THREAD_PRIORITY_NORMAL);
            assert!(raise(Lift::No).is_none() && mine() == THREAD_PRIORITY_NORMAL);
            // (Whoever was not raised, one of the engine's threads that reads for itself, keeps the rank it has.)
            assert!(rank(THREAD_PRIORITY_ABOVE_NORMAL));
            end();
            assert_eq!(mine(), THREAD_PRIORITY_ABOVE_NORMAL);
            assert!(rank(THREAD_PRIORITY_NORMAL));
            let gone = std::panic::catch_unwind(|| {
                let _raised = raise(Lift::Step);
                panic!("on purpose");
            });
            assert!(gone.is_err() && mine() == THREAD_PRIORITY_NORMAL);
        };
        std::thread::spawn(one).join().unwrap();
    }

    #[test]
    fn adjacent_steps_survive_handoffs_but_not_retries_or_demotions() {
        std::thread::spawn(|| {
            let mut raised = None;
            adjust(&mut raised, Lift::Step);
            assert_eq!(mine(), THREAD_PRIORITY_ABOVE_NORMAL);
            // A fresh raise resets the disk tally. Mark this interval locally
            // so the test doesn't depend on other readers' global counters.
            let mark = Some((None, Duration::from_micros(1)));
            ACTIVE.set(mark);
            adjust(&mut raised, Lift::Step);
            assert_eq!(ACTIVE.get(), mark);
            assert_eq!(mine(), THREAD_PRIORITY_ABOVE_NORMAL);
            end();
            assert_eq!(mine(), THREAD_PRIORITY_NORMAL);
            adjust(&mut raised, Lift::Step);
            assert_eq!(mine(), THREAD_PRIORITY_ABOVE_NORMAL);
            adjust(&mut raised, Lift::No);
            assert!(raised.is_none() && mine() == THREAD_PRIORITY_NORMAL);
        }).join().unwrap();
    }

    #[test]
    fn the_time_there_is_runs_out_and_comes_back() {
        let mut b = Budget { spent: Duration::ZERO, charges: VecDeque::new() };
        let (at, ms) = (Instant::now(), Duration::from_millis);
        b.charge(at, ms(90), ms(50));
        assert!(b.spent == ms(40) && b.available(at + ms(20)));
        b.charge(at + ms(30), ms(24), ms(3));
        assert!(b.spent == ms(61) && !b.available(at + ms(99)));
        assert!(b.available(at + ms(100)) && b.spent == ms(21));
        assert!(b.available(at + ms(130)) && b.spent == Duration::ZERO);
    }

    #[test]
    fn who_is_lifted() {
        let ms = Duration::from_millis;
        // What is urgent, a texture, or late, by the first two.
        assert_eq!(lift(true, true, 0, true, false, ms(0)), Lift::Most);
        assert_eq!(lift(true, true, 1, false, true, ms(0)), Lift::Most);
        assert_eq!(lift(true, true, 1, false, false, ms(30)), Lift::Most);
        assert_eq!(lift(true, true, 0, false, false, ms(29)), Lift::No);
        assert_eq!(lift(true, true, 2, true, true, ms(500)), Lift::No);
        // Off: only what is late, and on a small processor only by the first.
        assert_eq!(lift(false, false, 0, true, true, ms(9)), Lift::No);
        assert_eq!(lift(false, false, 0, true, false, ms(10)), Lift::Step);
        assert_eq!((lift(false, false, 1, true, false, ms(99)), lift(false, true, 1, true, false, ms(99))), (Lift::No, Lift::Step));
        assert!(on(None, true) && !on(None, false) && on(Some(" 1 "), false) && !on(Some("OFF"), true) && on(Some("?"), true) && !on(Some("?"), false));
    }
}
