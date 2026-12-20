// Adapted from larp-more-better v0.6.3 (GPL-3.0-or-later).
//! `LARP_BUFFER_AHEAD=0|report|1` (default `1` ON; `0`/`off` disables).
//!
//! A buffer's host copy is normally created lazily on its first draw-time
//! fetch (`crate::shadow::find` / `found`), which can stall recording threads.
//! Small taken-buffer write closes call [`written`]. Descriptor writers can
//! also pass a view's address and length to that hook. The low-priority
//! `larp-bufahead` worker rechecks registrations in `crate::shadow::precreate`
//! before allocating. Work is bounded per frame (`LARP_BUFFER_AHEAD_FRAME_MB`,
//! `LARP_BUFFER_AHEAD_FRAME_N`) and by idle budget (`LARP_BUFFER_AHEAD_IDLE_MB`).

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use crate::shadow::Shadow;

/// 0 off (`0`/`off`), 1 report, 2 on (`1`, default ON).
fn mode() -> u8 {
    static M: OnceLock<u8> = OnceLock::new();
    *M.get_or_init(|| {
        let v = std::env::var("LARP_BUFFER_AHEAD").unwrap_or_default();
        let m = match v.trim().to_ascii_lowercase().as_str() {
            "0" | "off" | "false" | "no" => 0,
            "report" => 1,
            "" | "1" | "on" | "true" | "yes" => 2,
            other => {
                tracing::warn!(value = other, "LARP_BUFFER_AHEAD: 0, report, or 1; anything else is off");
                0
            }
        };
        if m != 0 {
            tracing::info!(
                "LARP_BUFFER_AHEAD={}: buffer writes tracked for background host copy creation (frame cap {} MB / {}, idle cap {} MB)",
                if m == 2 { "1" } else { "report" },
                frame_mb(),
                frame_n(),
                idle_mb()
            );
        }
        m
    })
}

#[inline]
pub(crate) fn on() -> bool {
    mode() != 0
}

fn env_u64(var: &str, default: u64) -> u64 {
    std::env::var(var)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}
const DEFAULT_LEAD_MS: u64 = 2;
const DEFAULT_FRAME_MB: u64 = 64;
const DEFAULT_FRAME_N: u64 = 128;
const DEFAULT_IDLE_MB: u64 = 128;

fn lead_ms() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| env_u64("LARP_BUFFER_AHEAD_LEAD_MS", DEFAULT_LEAD_MS))
}
fn frame_mb() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| env_u64("LARP_BUFFER_AHEAD_FRAME_MB", DEFAULT_FRAME_MB))
}
fn frame_n() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| env_u64("LARP_BUFFER_AHEAD_FRAME_N", DEFAULT_FRAME_N))
}
fn idle_mb() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| env_u64("LARP_BUFFER_AHEAD_IDLE_MB", DEFAULT_IDLE_MB))
}

const REHAND_MS: u64 = 2_000;
const MOST_NOTED: usize = 32_768;
const NOTED_SHARDS: usize = 64;
const SHARD_MOST_NOTED: usize = MOST_NOTED / NOTED_SHARDS;
const MOST_QUEUED: usize = 16_384;
const WORKER_BATCH: usize = 64;
const AGE_FRAMES: u64 = 300;
const RECENT_SLOTS: usize = 8_192;
const RECENT_HASH_MASK: u64 = (1u64 << 48) - 1;
const RECENT_SEC_MOD: u64 = 0xffff;

#[derive(Clone, Copy)]
enum C {
    Handed,
    HandedMb,
    QueueDrops,
    NotedCleared,
    Made,
    MadeBytes,
    MadeNs,
    FoundMade,
    FoundNs,
    NoCopy,
    SkipFrame,
    SkipIdle,
    Used,
    NeverAged,
    NeverLetGo,
    SlowFetch,
    SlowFetchNs,
    Covered,
    SlowNotFinished,
    SlowSkipped,
    SlowOtherRange,
    SlowOtherCopy,
    SlowNotHanded,
    OtherCopyAlive,
}
const N: usize = C::OtherCopyAlive as usize + 1;
static CN: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
static LEAD: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
static MADE_LONGEST: AtomicU64 = AtomicU64::new(0);

#[inline]
fn add(c: C, n: u64) {
    CN[c as usize].fetch_add(n, Relaxed);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Queued,
    Made(usize),
    Found(usize),
    NoCopy,
    Skipped,
}

#[derive(Clone, Copy)]
struct Note {
    end: u64,
    first: Instant,
    state: State,
}

#[repr(align(64))]
struct NotedShard(Mutex<BTreeMap<u64, Note>>);

struct NotedTable([NotedShard; NOTED_SHARDS]);

impl NotedTable {
    const fn new() -> Self {
        Self([const { NotedShard(Mutex::new(BTreeMap::new())) }; NOTED_SHARDS])
    }

    #[inline]
    fn shard_ix(address: u64) -> usize {
        ((address >> 4) ^ (address >> 16) ^ (address >> 28)) as usize & (NOTED_SHARDS - 1)
    }

    #[inline]
    fn shard(&self, address: u64) -> &Mutex<BTreeMap<u64, Note>> {
        &self.0[Self::shard_ix(address)].0
    }

    /// Returns `(inserted, shard_cleared)`.
    fn note(&self, address: u64, end: u64, now: Instant, rehand_ms: u128) -> (bool, bool) {
        let mut noted = self.shard(address).lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = noted.get(&address)
            && n.end == end
            && now.saturating_duration_since(n.first).as_millis() < rehand_ms
        {
            return (false, false);
        }
        let mut cleared = false;
        if noted.len() >= SHARD_MOST_NOTED {
            noted.clear();
            cleared = true;
        }
        noted.insert(
            address,
            Note {
                end,
                first: now,
                state: State::Queued,
            },
        );
        (true, cleared)
    }

    fn set_state(&self, address: u64, state: State) {
        if let Some(n) = self.shard(address).lock().unwrap_or_else(|e| e.into_inner()).get_mut(&address) {
            n.state = state;
        }
    }

    fn covering(&self, address: u64) -> Option<(u64, u64, Instant, State)> {
        let mut best: Option<(u64, u64, Instant, State)> = None;
        for shard in &self.0 {
            let candidate = shard
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .range(..=address)
                .rev()
                .take(64)
                .find(|(_, n)| n.end > address)
                .map(|(&start, n)| (start, n.end, n.first, n.state));
            if let Some(c) = candidate
                && best.is_none_or(|b| c.0 > b.0)
            {
                best = Some(c);
            }
        }
        best
    }
}

/// Lock-free direct-mapped same-second duplicate filter in front of [`NOTED`].
/// Every entry holds `(sec16 << 48) | hash48` with `sec16` in `1..=0xffff`,
/// strictly narrower than [`REHAND_MS`] (2,000 ms) so hot descriptor rewrites
/// fast-reject with a single `Relaxed` load and zero mutex traffic.
struct RecentFilter {
    start: OnceLock<Instant>,
    slots: [AtomicU64; RECENT_SLOTS],
}

impl RecentFilter {
    const fn new() -> Self {
        Self {
            start: OnceLock::new(),
            slots: [const { AtomicU64::new(0) }; RECENT_SLOTS],
        }
    }

    #[inline]
    fn packed(&self, address: u64, end: u64, now: Instant) -> (usize, u64) {
        let mut z = address ^ end.rotate_left(29).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        let slot = ((z >> 48) as usize) & (RECENT_SLOTS - 1);
        let tag = z & RECENT_HASH_MASK;
        let origin = *self.start.get_or_init(|| now);
        let sec = now.saturating_duration_since(origin).as_secs();
        let word = (((sec % RECENT_SEC_MOD) + 1) << 48) | tag;
        (slot, word)
    }

    #[inline]
    fn seen(&self, slot: usize, word: u64) -> bool {
        self.slots[slot].load(Relaxed) == word
    }

    #[inline]
    fn remember(&self, slot: usize, word: u64) {
        if self.slots[slot].load(Relaxed) != word {
            self.slots[slot].store(word, Relaxed);
        }
    }
}

static NOTED: NotedTable = NotedTable::new();
static RECENT: RecentFilter = RecentFilter::new();

struct Ahead {
    copy: Weak<Shadow>,
    bytes: u64,
    frame: u64,
}
static AHEAD: Mutex<Option<HashMap<usize, Ahead>>> = Mutex::new(None);
static IDLE_BYTES: AtomicU64 = AtomicU64::new(0);

static QUEUE: Mutex<VecDeque<(u64, u64)>> = Mutex::new(VecDeque::new());
static WAKE: Condvar = Condvar::new();

thread_local! {
    static DRAWING: Cell<bool> = const { Cell::new(false) };
    static CREATED: Cell<bool> = const { Cell::new(false) };
}

#[inline]
pub(crate) fn creating() {
    CREATED.set(true);
}

pub(crate) struct Drawing(bool);

#[inline]
pub(crate) fn drawing() -> Option<Drawing> {
    if !on() {
        return None;
    }
    Some(Drawing(DRAWING.replace(true)))
}

impl Drop for Drawing {
    fn drop(&mut self) {
        DRAWING.set(self.0);
    }
}

#[inline(never)]
pub(crate) fn written(address: u64, len: u64) {
    if !on() || address == 0 || len == 0 {
        return;
    }
    let Some(end) = address.checked_add(len) else {
        return;
    };
    let now = Instant::now();
    let (slot, recent_word) = RECENT.packed(address, end, now);
    if RECENT.seen(slot, recent_word) {
        return;
    }
    let (inserted, cleared) = NOTED.note(address, end, now, u128::from(REHAND_MS));
    if cleared {
        add(C::NotedCleared, 1);
    }
    RECENT.remember(slot, recent_word);
    if !inserted {
        return;
    }
    add(C::Handed, 1);
    add(C::HandedMb, len);
    if mode() != 2 {
        return;
    }
    start_worker();
    let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if q.len() >= MOST_QUEUED {
        add(C::QueueDrops, 1);
        return;
    }
    let was_empty = q.is_empty();
    q.push_back((address, len));
    drop(q);
    if was_empty {
        WAKE.notify_one();
    }
}

fn set_state(address: u64, state: State) {
    NOTED.set_state(address, state);
}

fn start_worker() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let spawned = std::thread::Builder::new().name("larp-bufahead".into()).spawn(worker);
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "LARP_BUFFER_AHEAD: worker failed to start");
        }
    });
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetThreadPriority(thread: *mut std::ffi::c_void, priority: i32) -> i32;
    fn GetCurrentThread() -> *mut std::ffi::c_void;
}

fn remaining(limit_mb: u64, used: u64) -> u64 {
    limit_mb.saturating_mul(1 << 20).saturating_sub(used)
}

fn worker() {
    // THREAD_PRIORITY_BELOW_NORMAL: stay below recording threads.
    // SAFETY: current thread pseudo handle.
    unsafe { SetThreadPriority(GetCurrentThread(), -1) };
    let mut frame = u64::MAX;
    let (mut frame_bytes, mut frame_count) = (0u64, 0u64);
    let mut batch = VecDeque::with_capacity(WORKER_BATCH);
    loop {
        let (address, len) = if let Some(item) = batch.pop_front() {
            item
        } else {
            let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(first) = q.pop_front() {
                    let extra = q.len().min(WORKER_BATCH - 1);
                    batch.extend(q.drain(..extra));
                    break first;
                }
                q = WAKE
                    .wait_timeout(q, Duration::from_millis(500))
                    .map(|r| r.0)
                    .unwrap_or_else(|e| e.into_inner().0);
            }
        };
        let now_frame = crate::frame::current();
        if now_frame != frame {
            (frame, frame_bytes, frame_count) = (now_frame, 0, 0);
            age(now_frame);
        }
        let frame_room = remaining(frame_mb(), frame_bytes);
        let idle_room = remaining(idle_mb(), IDLE_BYTES.load(Relaxed));
        if len > frame_room || frame_count >= frame_n() {
            add(C::SkipFrame, 1);
            set_state(address, State::Skipped);
            continue;
        }
        if len > idle_room {
            add(C::SkipIdle, 1);
            set_state(address, State::Skipped);
            continue;
        }
        let began = Instant::now();
        CREATED.set(false);
        let copy = crate::shadow::precreate(address, len, frame_room.min(idle_room));
        let made = CREATED.get();
        let ns = began.elapsed().as_nanos() as u64;
        let Some(copy) = copy else {
            add(C::NoCopy, 1);
            set_state(address, State::NoCopy);
            continue;
        };
        let id = Arc::as_ptr(&copy) as usize;
        if made {
            let len = copy.span().1.next_multiple_of(1 << 16);
            add(C::Made, 1);
            add(C::MadeBytes, len);
            add(C::MadeNs, ns);
            MADE_LONGEST.fetch_max(ns, Relaxed);
            frame_count += 1;
            frame_bytes = frame_bytes.saturating_add(len);
            let mut ahead = AHEAD.lock().unwrap_or_else(|e| e.into_inner());
            let old = ahead.get_or_insert_with(HashMap::new).insert(
                id,
                Ahead {
                    copy: Arc::downgrade(&copy),
                    bytes: len,
                    frame: now_frame,
                },
            );
            if let Some(old) = old {
                IDLE_BYTES.fetch_sub(old.bytes, Relaxed);
            }
            IDLE_BYTES.fetch_add(len, Relaxed);
            copy.mark_prefetched();
            drop(ahead);
            set_state(address, State::Made(id));
        } else {
            add(C::FoundMade, 1);
            add(C::FoundNs, ns);
            set_state(address, State::Found(id));
        }
    }
}

fn age(frame: u64) {
    let mut g = AHEAD.lock().unwrap_or_else(|e| e.into_inner());
    let Some(map) = g.as_mut() else { return };
    map.retain(|_, a| {
        let gone = a.copy.strong_count() == 0;
        let old = frame.saturating_sub(a.frame) > AGE_FRAMES;
        if gone || old {
            add(if gone { C::NeverLetGo } else { C::NeverAged }, 1);
            IDLE_BYTES.fetch_sub(a.bytes.min(IDLE_BYTES.load(Relaxed)), Relaxed);
            return false;
        }
        true
    });
}

/// A draw or regular lookup consumed a prefetched copy.
#[inline]
pub(crate) fn used(copy: usize) {
    if copy != 0 && IDLE_BYTES.load(Relaxed) != 0 {
        let mut g = AHEAD.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(a) = g.as_mut().and_then(|m| m.remove(&copy)) {
            add(C::Used, 1);
            IDLE_BYTES.fetch_sub(a.bytes, Relaxed);
        }
    }
}

#[inline]
pub(crate) fn fetch_begin() -> Option<Instant> {
    (on() && DRAWING.get()).then(Instant::now)
}

pub(crate) fn fetch_end(began: Option<Instant>, address: u64, len: u64, copy: usize) {
    let Some(began) = began else { return };
    let ns = began.elapsed().as_nanos() as u64;
    used(copy);
    if ns < 1_000_000 {
        return;
    }
    add(C::SlowFetch, 1);
    add(C::SlowFetchNs, ns);
    let noted = NOTED.covering(address);
    let Some((start, end, first, state)) = noted else {
        LEAD[0].fetch_add(1, Relaxed);
        add(C::SlowNotHanded, 1);
        return;
    };
    let lead = began.saturating_duration_since(first).as_secs_f64() * 1e3;
    let bucket = match lead {
        l if l < 1.0 => 1,
        l if l < 5.0 => 2,
        l if l < 20.0 => 3,
        l if l < 100.0 => 4,
        _ => 5,
    };
    LEAD[bucket].fetch_add(1, Relaxed);
    if lead >= lead_ms() as f64 {
        add(C::Covered, 1);
    }
    if mode() != 2 {
        return;
    }
    if (start, end) != (address, address.saturating_add(len)) {
        add(C::SlowOtherRange, 1);
        return;
    }
    match state {
        State::Queued => add(C::SlowNotFinished, 1),
        State::Skipped => add(C::SlowSkipped, 1),
        State::Made(id) | State::Found(id) if id != copy => {
            add(C::SlowOtherCopy, 1);
            let alive = AHEAD
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .and_then(|m| m.get(&id))
                .is_some_and(|a| a.copy.strong_count() > 0);
            if alive {
                add(C::OtherCopyAlive, 1);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn misses_never_create_loose_windows() {
        let data = [0u8; 128];
        let address = data.as_ptr() as u64;
        assert!(crate::shadow::precreate(address, 128, 4 << 20).is_none());
        assert!(crate::shadow::precreate(u64::MAX, 128, 4 << 20).is_none());
    }

    #[test]
    fn limits_saturate_and_charge_full_allocations() {
        assert_eq!(remaining(1, 1 << 20), 0);
        assert_eq!(remaining(1, 2 << 20), 0);
        assert_eq!(remaining(1, (1 << 20) - 15), 15);
        assert_eq!(remaining(u64::MAX, 1), u64::MAX - 1);
    }

    #[test]
    fn nested_draws_restore_the_previous_scope() {
        let outer = drawing();
        assert_eq!(fetch_begin().is_some(), on());
        drop(drawing());
        assert_eq!(fetch_begin().is_some(), on());
        drop(outer);
        assert!(fetch_begin().is_none());
    }

    #[test]
    fn gunfight_defaults_raise_burst_caps_without_raising_idle_budget() {
        assert_eq!(DEFAULT_FRAME_N, 128);
        assert_eq!(DEFAULT_FRAME_MB, 64);
        assert_eq!(DEFAULT_IDLE_MB, 128);
        assert_eq!(DEFAULT_LEAD_MS, 2);
        assert_eq!(MOST_QUEUED, 16_384);
        assert_eq!(SHARD_MOST_NOTED * NOTED_SHARDS, MOST_NOTED);
    }

    #[test]
    fn recent_filter_and_sharded_noted_deduplicate_without_dropping_distinct_ranges() {
        let recent = RecentFilter::new();
        let noted = NotedTable::new();
        let t0 = Instant::now();
        let (slot_a, word_a) = recent.packed(0x10_0000, 0x10_0100, t0);
        let (slot_b, word_b) = recent.packed(0x10_0000, 0x10_0200, t0);
        assert!(!recent.seen(slot_a, word_a));
        assert_eq!(noted.note(0x10_0000, 0x10_0100, t0, u128::from(REHAND_MS)), (true, false));
        recent.remember(slot_a, word_a);
        assert!(recent.seen(slot_a, word_a));
        // Different length at the same start address is not suppressed.
        assert!(!recent.seen(slot_b, word_b));
        assert_eq!(noted.note(0x10_0000, 0x10_0200, t0, u128::from(REHAND_MS)), (true, false));
        // Within REHAND_MS after the 1-second recent bucket rolls over, NOTED still deduplicates.
        let t1 = t0 + Duration::from_millis(1_100);
        let (slot_a1, word_a1) = recent.packed(0x10_0000, 0x10_0100, t1);
        assert!(!recent.seen(slot_a1, word_a1));
        assert_eq!(noted.note(0x10_0000, 0x10_0200, t1, u128::from(REHAND_MS)), (false, false));
        // Past REHAND_MS, the range is handed again.
        let t2 = t0 + Duration::from_millis(REHAND_MS + 100);
        assert_eq!(noted.note(0x10_0000, 0x10_0200, t2, u128::from(REHAND_MS)), (true, false));
        // Sharded covering lookup returns the closest range covering `address`.
        assert_eq!(noted.note(0x20_0000, 0x20_4000, t2, u128::from(REHAND_MS)), (true, false));
        assert_eq!(noted.note(0x20_1000, 0x20_2000, t2, u128::from(REHAND_MS)), (true, false));
        assert_eq!(noted.covering(0x20_1800).map(|(s, e, _, _)| (s, e)), Some((0x20_1000, 0x20_2000)));
        assert_eq!(noted.covering(0x20_3000).map(|(s, e, _, _)| (s, e)), Some((0x20_0000, 0x20_4000)));
        noted.set_state(0x20_1000, State::Made(7));
        assert!(matches!(noted.covering(0x20_1800).map(|(_, _, _, st)| st), Some(State::Made(7))));
    }

    #[test]
    fn sharded_noted_overflow_clears_only_the_full_shard() {
        let noted = NotedTable::new();
        let now = Instant::now();
        let target_shard = NotedTable::shard_ix(0);
        let peer = (1u64..1024)
            .map(|i| i << 4)
            .find(|&addr| NotedTable::shard_ix(addr) != target_shard)
            .expect("peer address in a different shard");
        assert_eq!(noted.note(peer, peer + 16, now, u128::from(REHAND_MS)), (true, false));
        let mut same_shard = (1u64..)
            .map(|i| i << 4)
            .filter(|&addr| NotedTable::shard_ix(addr) == target_shard);
        for _ in 0..SHARD_MOST_NOTED {
            let addr = same_shard.next().unwrap();
            let (inserted, cleared) = noted.note(addr, addr + 16, now, u128::from(REHAND_MS));
            assert!(inserted && !cleared);
        }
        let overflow_addr = same_shard.next().unwrap();
        let (inserted, cleared) = noted.note(overflow_addr, overflow_addr + 16, now, u128::from(REHAND_MS));
        assert!(inserted && cleared);
        assert_eq!(noted.covering(peer + 4).map(|(s, e, _, _)| (s, e)), Some((peer, peer + 16)));
    }

    #[test]
    fn concurrent_recent_and_noted_deduplicate_across_six_threads() {
        let recent = Arc::new(RecentFilter::new());
        let noted = Arc::new(NotedTable::new());
        let inserted = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let now = Instant::now();
        let ranges = 256u64;
        std::thread::scope(|scope| {
            for _ in 0..6 {
                let recent = Arc::clone(&recent);
                let noted = Arc::clone(&noted);
                let inserted = Arc::clone(&inserted);
                scope.spawn(move || {
                    for _round in 0..4u64 {
                        for i in 0..ranges {
                            let addr = 0x40_0000 + i * 0x100;
                            let end = addr + 0x80;
                            let (slot, word) = recent.packed(addr, end, now);
                            if recent.seen(slot, word) {
                                continue;
                            }
                            let (did_insert, cleared) = noted.note(addr, end, now, u128::from(REHAND_MS));
                            assert!(!cleared);
                            recent.remember(slot, word);
                            if did_insert {
                                inserted.fetch_add(1, Relaxed);
                            }
                        }
                    }
                });
            }
        });
        assert_eq!(inserted.load(Relaxed), ranges);
    }
}
