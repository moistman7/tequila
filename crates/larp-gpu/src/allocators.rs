//! The host's command allocators, shared by the lists a thread records one
//! after another in a frame.
//!
//! D3D12's rules: an allocator backs any number of lists, but only one of
//! them may be recording at a time; it may be reset only once the card
//! runs no list recorded from it; a list may be reset onto any allocator of
//! its type once it is closed, its earlier submission still running or
//! not. Its memory grows with what is recorded and is reused, not given
//! back, at its reset.
//!
//! Under Wine, vkd3d-proton retains command buffers across resets. RADV
//! can keep each buffer's peak allocation in VRAM. Over a long session,
//! heavy lists eventually grow every allocator in the pool. Release an
//! idle allocator after 600 resets on Wine or 512 on native Windows,
//! at most once per frame, to bound that high-water mark on both drivers.
//! `LARP_ALLOCATOR_RETIRE` (formerly `LARP_ALLOCATOR_RESETS`) overrides either default, with zero disabling
//! age and spike retirement. A separate per-kind limit bounds the idle
//! stacks across workers. Each worker keeps one idle allocator per kind
//! locally. Surplus returns are available to any worker of that kind.
//!
//! So an allocator is taken by a thread for the frame (`crate::queue`'s
//! presents) it is taken in, and every list that thread opens in that frame
//! records from it while no other list is recording from it (a second list
//! the thread has open at the same time takes a second allocator). Each
//! list opened on it holds a [`Lease`] until its recording is done with:
//! the list is opened again (its submission has finished by then), given
//! back once its flight has landed, or dropped. When the frame has moved on
//! and every lease is back, the allocator is kept for the next
//! thread that needs one. The lists the card may still run hold their
//! leases, and only those: that is what keeps an allocator from being reset
//! under them, whichever thread recorded, submitted or landed them.

use std::cell::RefCell;
use std::sync::atomic::{
    AtomicBool, AtomicU32, AtomicU64, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use windows::Win32::Graphics::Direct3D12::*;

/// The kinds of allocator: direct lists, copy queue lists, and compute queue lists.
pub(crate) const DIRECT: usize = 0;
pub(crate) const COPY: usize = 1;
pub(crate) const COMPUTE: usize = 2;
const KINDS: [D3D12_COMMAND_LIST_TYPE; 3] = [
    D3D12_COMMAND_LIST_TYPE_DIRECT,
    D3D12_COMMAND_LIST_TYPE_COPY,
    D3D12_COMMAND_LIST_TYPE_COMPUTE,
];

/// One allocator and what it is used for.
struct Pooled {
    allocator: ID3D12CommandAllocator,
    kind: usize,
    /// An exclusive native recording. Check busy allocators without
    /// acquiring their lease-state locks.
    recording: AtomicBool,
    /// Its resets since it was made ([`retire_after`]).
    resets: AtomicU32,
    state: Mutex<State>,
}

// SAFETY: D3D12 allocators may be used from any thread; every use of this
// one (a list opened on it, its reset) is claimed under `state` first, so
// two threads never use it at once.
unsafe impl Send for Pooled {}
// SAFETY: as above.
unsafe impl Sync for Pooled {}

#[derive(Default)]
struct State {
    /// Rebound on checkout, including when borrowing another worker's surplus.
    home: Option<Weak<Pool>>,
    /// Leases out: lists recorded from it since its reset whose recording
    /// is not done with.
    leases: u32,
    /// Includes closed lists whose leases have already been returned.
    lists_since_reset: u32,
    /// In a thread's allocators for the frame ([`Taken`]): lists may still
    /// be opened on it.
    taken: bool,
    /// The last frame a list was opened on it, for the counts.
    frame: u64,
}

impl State {
    fn finish(&mut self) -> (Option<Weak<Pool>>, u32) {
        debug_assert!(!self.taken && self.leases == 0);
        (self.home.take(), std::mem::take(&mut self.lists_since_reset))
    }
}

impl Drop for Pooled {
    fn drop(&mut self) {
        COUNTS[ALIVE].fetch_sub(1, Relaxed);
    }
}

/// What a list holds of the allocator it was opened on, until its recording
/// is done with: dropped, it gives the allocator back.
pub(crate) struct Lease {
    pooled: Arc<Pooled>,
    /// The list is recording (opened and not closed yet).
    recording: AtomicBool,
}

impl Lease {
    /// The list was closed: the allocator may take another list.
    pub(crate) fn closed(&self) {
        if self.recording.swap(false, Relaxed) {
            self.pooled.recording.store(false, Release);
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut state = lock(&self.pooled);
        if *self.recording.get_mut() {
            self.pooled.recording.store(false, Release);
        }
        state.leases -= 1;
        if state.leases == 0 && !state.taken {
            let (home, lists) = state.finish();
            drop(state);
            free(self.pooled.clone(), home, lists);
        }
    }
}

fn lock(pooled: &Pooled) -> std::sync::MutexGuard<'_, State> {
    pooled.state.lock().unwrap_or_else(|e| e.into_inner())
}

// GPL-3.0-or-later adaptation from larp-more-better v0.6.1, allocators.rs.
// Keep affine LIFO reuse and the per-kind limits across all workers, with
// Tequila's three queues, lazy reset, recording claim and retirement pacing.
fn affine() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::optimization("LARP_ALLOCATOR_AFFINE"))
}

#[derive(Clone, Copy)]
struct PoolLimits {
    spike_lists: u32,
    idle: usize,
}

fn pool_limits() -> PoolLimits {
    static LIMITS: OnceLock<PoolLimits> = OnceLock::new();
    *LIMITS.get_or_init(|| {
        if crate::optimization("LARP_ALLOCATOR_POOL_OPT") {
            PoolLimits { spike_lists: 512, idle: 96 }
        } else {
            PoolLimits { spike_lists: 64, idle: 24 }
        }
    })
}

struct Idle<T> {
    item: T,
    needs_reset: bool,
}

struct FreeList<'a, T> {
    items: Mutex<Vec<Idle<T>>>,
    idle: &'a AtomicUsize,
}

impl<'a, T> FreeList<'a, T> {
    const fn new(idle: &'a AtomicUsize) -> Self {
        Self { items: Mutex::new(Vec::new()), idle }
    }

    fn put(&self, item: T, cap: usize, lazy: bool, reset: impl FnOnce(&T)) {
        self.put_with_overflow(item, cap, lazy, reset, None);
    }

    fn put_with_overflow(&self, item: T, cap: usize, lazy: bool, reset: impl FnOnce(&T), overflow: Option<&Self>) {
        // Reserve before driver work and publication. Separate worker locks
        // cannot overshoot this kind's shared cap, even on simultaneous returns.
        if self.idle.fetch_update(Relaxed, Relaxed, |n| (n < cap).then_some(n + 1)).is_err() {
            return;
        }
        if !lazy {
            reset(&item);
        }
        let mut items = self.items.lock().unwrap_or_else(|e| e.into_inner());
        let entry = Idle { item, needs_reset: lazy };
        if let Some(shared) = overflow.filter(|_| !items.is_empty()) {
            // Prefer a ready allocator, then the newest. Transfer the other
            // entry with its reservation and reset status, never nesting locks.
            debug_assert!(std::ptr::eq(self.idle, shared.idle));
            let surplus = if lazy && !items[0].needs_reset {
                entry
            } else {
                std::mem::replace(&mut items[0], entry)
            };
            drop(items);
            shared.items.lock().unwrap_or_else(|e| e.into_inner()).push(surplus);
        } else {
            items.push(entry);
        }
    }

    fn take_affine(&self, shared: &Self, mut reset: impl FnMut(&T)) -> Option<T> {
        self.take(&mut reset).or_else(|| shared.take(reset))
    }

    fn take(&self, reset: impl FnOnce(&T)) -> Option<T> {
        let Idle { item, needs_reset } = self.items.lock().unwrap_or_else(|e| e.into_inner()).pop()?;
        self.idle.fetch_sub(1, Relaxed);
        if needs_reset {
            reset(&item);
        }
        Some(item)
    }
}

impl<T> Drop for FreeList<'_, T> {
    fn drop(&mut self) {
        // Last strong reference, including any landing that upgraded a
        // weak home just before thread exit. Nothing can publish after this.
        let items = self.items.get_mut().unwrap_or_else(|e| e.into_inner());
        self.idle.fetch_sub(items.len(), Relaxed);
    }
}

type Pool = FreeList<'static, Arc<Pooled>>;
static IDLE: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static FREE: [Pool; 3] = [
    Pool::new(&IDLE[DIRECT]),
    Pool::new(&IDLE[COPY]),
    Pool::new(&IDLE[COMPUTE]),
];

/// Defer driver work on callers that may be recording. The submit reaper
/// already owns completed leases off the recording path (host/submit_workers.rs).
/// Its name is only a scheduling hint. A caller fallback still defers reset.
fn lazy_reset() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::optimization("LARP_ALLOCATOR_LAZY_RESET"))
        && std::thread::current().name() != Some("larp-submit-reap")
}

/// About fifteen seconds for an allocator reset every frame at 40 FPS.
const RETIRE_AFTER_WINE: u32 = 600;
const RETIRE_AFTER_NATIVE: u32 = 512;

fn retirement_limit(asked: Option<&str>, wine: bool) -> u32 {
    asked.and_then(|s| s.trim().parse().ok()).unwrap_or(if wine { RETIRE_AFTER_WINE } else { RETIRE_AFTER_NATIVE })
}

/// A zero limit disables retirement.
fn retire_after() -> u32 {
    static AFTER: OnceLock<u32> = OnceLock::new();
    *AFTER.get_or_init(|| {
        let asked = std::env::var("LARP_ALLOCATOR_RETIRE").or_else(|_| std::env::var("LARP_ALLOCATOR_RESETS")).ok();
        let after = retirement_limit(asked.as_deref(), crate::host::on_wine());
        if after != 0 {
            tracing::info!(
                "command allocators: each is released after {after} resets, one a frame at most, so the host driver \
                 gives back the command buffers it keeps for it (LARP_ALLOCATOR_RETIRE; 0 keeps them for good)"
            );
        }
        after
    })
}

/// The frame an allocator was last retired in: one a frame at most, so the
/// release of its command buffers is no hitch.
static RETIRED_AT: AtomicU64 = AtomicU64::new(u64::MAX);

fn claim_retirement(last: &AtomicU64, frame: u64) -> bool {
    // A delayed thread with an older frame must not reopen the current one.
    last.fetch_update(Relaxed, Relaxed, |prev| (prev == u64::MAX || prev < frame).then_some(frame)).is_ok()
}

/// Whether `pooled`, with no lease and no thread, is to be released now
/// rather than reset and kept.
fn retires(pooled: &Pooled, spiked: bool) -> bool {
    let after = retire_after();
    if after == 0 {
        return false;
    }
    // Only free() can reach this allocator here. A due allocator that
    // misses this frame's slot stays due without growing the counter.
    let resets = pooled.resets.load(Relaxed);
    if resets < after {
        pooled.resets.store(resets + 1, Relaxed);
        if !spiked {
            return false;
        }
    }
    claim_retirement(&RETIRED_AT, crate::queue::presented())
}

/// Pools an allocator no lease and no thread holds,
/// or lets it go where it is due ([`retires`]).
/// (Nothing else can reach it: no thread takes it, no list is on it.)
fn free(pooled: Arc<Pooled>, home: Option<Weak<Pool>>, lists: u32) {
    let limits = pool_limits();
    if retires(&pooled, lists > limits.spike_lists) {
        // Every list recorded from it has landed (no lease is out), which is
        // all D3D12 asks before an allocator's release. The last reference
        // goes with `pooled` here or with the lease that called.
        COUNTS[RETIRED].fetch_add(1, Relaxed);
        return;
    }
    let shared = &FREE[pooled.kind];
    if let Some(home) = home {
        if let Some(pool) = home.upgrade() {
            pool.put_with_overflow(pooled, limits.idle, lazy_reset(), reset, Some(shared));
        }
    } else if !affine() {
        // A list opened during TLS teardown has no home and dies with it in affine mode.
        shared.put(pooled, limits.idle, lazy_reset(), reset);
    }
}

fn reset(pooled: &Arc<Pooled>) {
    debug_assert!(!pooled.recording.load(Relaxed));
    // SAFETY: every list recorded from it since its reset gave its lease
    // back: none is recording, and none the card may still run.
    if let Err(e) = unsafe { pooled.allocator.Reset() } {
        crate::host::fail(format_args!("a command allocator did not reset ({e})"));
    }
    COUNTS[RESET].fetch_add(1, Relaxed);
}

/// A thread's allocators for the frame, by kind.
struct Taken {
    frame: u64,
    by_kind: [Vec<Arc<Pooled>>; 3],
    homes: [Option<Arc<Pool>>; 3],
}

fn drain_preserving_capacity<T>(items: &mut Vec<T>, mut consume: impl FnMut(T)) {
    for item in items.drain(..) {
        consume(item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_once_outside_the_lock_and_only_on_demand_when_lazy() {
        for lazy in [false, true] {
            let idle = AtomicUsize::new(0);
            let pool = FreeList::new(&idle);
            let mut reset = Vec::new();
            let mut driver = |item: &usize| {
                assert!(pool.items.try_lock().is_ok());
                reset.push(*item);
            };
            for i in 0..50 {
                pool.put(i, 96, lazy, &mut driver);
            }
            assert_eq!(reset.len(), if lazy { 0 } else { 50 });
            for i in (0..50).rev() {
                let item = pool.take(|item| {
                    assert!(pool.items.try_lock().is_ok());
                    reset.push(*item);
                });
                assert_eq!(item, Some(i));
                assert!(reset.contains(&i));
            }
            assert_eq!(reset.len(), 50);
            assert_eq!(pool.take(|_| panic!("empty pool")), None);
        }
    }

    #[test]
    fn affine_stacks_share_capacity_and_release_it_after_the_last_landing() {
        let idle = AtomicUsize::new(0);
        let home = Arc::new(FreeList::new(&idle));
        let other = FreeList::new(&idle);
        let weak = Arc::downgrade(&home);
        home.put(1, 2, true, |_| unreachable!());
        other.put(2, 2, true, |_| unreachable!());
        home.put(3, 2, false, |_| panic!("no reset on overflow"));
        assert_eq!(idle.load(Relaxed), 2);
        assert_eq!(other.take(|_| {}), Some(2));
        assert_eq!(other.take(|_| {}), None);
        let landing = weak.upgrade().unwrap();
        drop(home);
        landing.put(4, 2, true, |_| unreachable!());
        assert_eq!(idle.load(Relaxed), 2);
        drop(landing);
        assert!(weak.upgrade().is_none());
        assert_eq!(idle.load(Relaxed), 0);
    }

    #[test]
    fn affine_burst_prefers_ready_local_and_shares_surplus_without_double_reset() {
        let idle = AtomicUsize::new(0);
        let local = FreeList::new(&idle);
        let shared = FreeList::new(&idle);
        let other = FreeList::new(&idle);
        let mut resets = Vec::new();
        for (item, lazy) in [(1, false), (2, false), (3, true)] {
            local.put_with_overflow(
                item,
                3,
                lazy,
                |item| {
                    assert!(local.items.try_lock().is_ok());
                    assert!(shared.items.try_lock().is_ok());
                    resets.push(*item);
                },
                Some(&shared),
            );
        }
        assert_eq!(idle.load(Relaxed), 3);
        assert_eq!(resets, [1, 2]);
        let mut driver = |item: &usize| resets.push(*item);
        assert_eq!(local.take_affine(&shared, &mut driver), Some(2));
        assert_eq!(local.take(&mut driver), None);
        assert_eq!(other.take_affine(&shared, &mut driver), Some(3));
        assert_eq!(other.take_affine(&shared, &mut driver), Some(1));
        assert_eq!(resets, [1, 2, 3]);
        assert_eq!(idle.load(Relaxed), 0);
    }

    #[test]
    fn concurrent_affine_spills_share_one_reservation_per_idle_allocator() {
        for cap in [24, 96] {
            let idle = AtomicUsize::new(0);
            let shared = FreeList::new(&idle);
            let stacks: [_; 8] = std::array::from_fn(|_| FreeList::new(&idle));
            std::thread::scope(|scope| {
                for stack in &stacks {
                    let shared = &shared;
                    scope.spawn(move || {
                        for i in 0..28 {
                            stack.put_with_overflow(i, cap, true, |_| unreachable!(), Some(shared));
                        }
                    });
                }
            });
            assert_eq!(idle.load(Relaxed), cap);
            let surplus = shared.items.lock().unwrap().len();
            assert!(surplus >= cap - stacks.len());
            drop(stacks);
            assert_eq!(idle.load(Relaxed), surplus);
            drop(shared);
            assert_eq!(idle.load(Relaxed), 0);
        }
    }

    #[test]
    fn simultaneous_retirement_candidates_share_one_slot_each_frame() {
        let last = AtomicU64::new(u64::MAX);
        for frame in 1..=3 {
            let winners = AtomicUsize::new(0);
            std::thread::scope(|scope| {
                for _ in 0..8 {
                    scope.spawn(|| {
                        if claim_retirement(&last, frame) {
                            winners.fetch_add(1, Relaxed);
                        }
                    });
                }
            });
            assert_eq!(winners.load(Relaxed), 1);
            assert!(!claim_retirement(&last, frame - 1));
        }
    }

    #[test]
    fn concurrent_returns_do_not_exceed_the_shared_idle_limit() {
        let idle = AtomicUsize::new(0);
        let stacks: [_; 8] = std::array::from_fn(|_| FreeList::new(&idle));
        std::thread::scope(|scope| {
            for stack in &stacks {
                scope.spawn(move || {
                    for i in 0..32 {
                        stack.put(i, 96, true, |_| unreachable!());
                    }
                });
            }
        });
        assert_eq!(idle.load(Relaxed), 96);
        drop(stacks);
        assert_eq!(idle.load(Relaxed), 0);
    }

    #[test]
    fn retirement_is_bounded_on_both_platforms_and_respects_explicit_limits() {
        assert_eq!(retirement_limit(None, false), 512);
        assert_eq!(retirement_limit(Some("invalid"), false), 512);
        assert_eq!(retirement_limit(Some(" 0 "), false), 0);
        assert_eq!(retirement_limit(None, true), 600);
        assert_eq!(retirement_limit(Some(" 0 "), true), 0);
        assert_eq!(retirement_limit(Some("12"), false), 12);
        assert_eq!(retirement_limit(Some("invalid"), true), 600);
    }

    #[test]
    fn retirement_allows_one_release_per_frame_even_with_late_callers() {
        let last = AtomicU64::new(u64::MAX);
        assert!(claim_retirement(&last, 0));
        assert!(!claim_retirement(&last, 0));
        assert!(claim_retirement(&last, 2));
        assert!(!claim_retirement(&last, 1));
        assert!(!claim_retirement(&last, 2));
        assert!(claim_retirement(&last, 3));
    }

    #[test]
    fn draining_allocators_keeps_the_per_kind_vector_allocation() {
        let mut allocators = Vec::with_capacity(8);
        allocators.extend([1, 2, 3]);
        let allocation = allocators.as_ptr();
        let capacity = allocators.capacity();
        let mut released = Vec::new();

        drain_preserving_capacity(&mut allocators, |allocator| released.push(allocator));

        assert_eq!(released, [1, 2, 3]);
        assert!(allocators.is_empty());
        assert_eq!(allocators.as_ptr(), allocation);
        assert_eq!(allocators.capacity(), capacity);
    }
}

impl Taken {
    /// The frame moved on (or the thread ends): its allocators take no
    /// more lists, and those with no lease out can be pooled.
    fn let_go(&mut self) {
        for kind in &mut self.by_kind {
            drain_preserving_capacity(kind, |pooled| {
                let mut state = lock(&pooled);
                state.taken = false;
                if state.leases == 0 {
                    let (home, lists) = state.finish();
                    drop(state);
                    free(pooled, home, lists);
                }
            });
        }
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        // Avoid resetting idle allocators just to destroy them on exit.
        self.homes = [None, None, None];
        self.let_go();
    }
}

thread_local! {
    static TAKEN: RefCell<Taken> = const {
        RefCell::new(Taken { frame: 0, by_kind: [Vec::new(), Vec::new(), Vec::new()], homes: [None, None, None] })
    };
}

/// Opens a list on an allocator of `kind` of this thread's (`with` resets a
/// list onto it, or makes one on it): the lease it holds, and what `with`
/// gave.
fn open_with<T>(
    kind: usize,
    with: impl FnOnce(&ID3D12CommandAllocator) -> windows::core::Result<T>,
) -> windows::core::Result<(Lease, T)> {
    let frame = crate::queue::presented();
    let pooled = TAKEN
        .try_with(|taken| -> windows::core::Result<Arc<Pooled>> {
            let mut taken = taken.borrow_mut();
            if taken.frame != frame {
                taken.let_go();
                taken.frame = frame;
            }
            let found = taken.by_kind[kind].iter().rev().find(|p| claim(p, frame)).cloned();
            match found {
                Some(p) => Ok(p),
                None => {
                    if affine() {
                        taken.homes[kind].get_or_insert_with(|| Arc::new(Pool::new(&IDLE[kind])));
                    }
                    let p = take(kind, true, taken.homes[kind].as_ref())?;
                    claim(&p, frame);
                    taken.by_kind[kind].push(p.clone());
                    Ok(p)
                }
            }
        })
        .unwrap_or_else(|_| {
            // The thread is ending: one allocator for this list alone.
            let p = take(kind, false, None)?;
            claim(&p, frame);
            Ok(p)
        })?;
    let lease = Lease { pooled, recording: AtomicBool::new(true) };
    COUNTS[LISTS].fetch_add(1, Relaxed);
    let made = with(&lease.pooled.allocator)?;
    Ok((lease, made))
}

/// Claims `pooled` for a list to record on, if none is recording on it.
fn claim(pooled: &Pooled, frame: u64) -> bool {
    if pooled.recording.load(Relaxed) || pooled.recording.swap(true, Acquire) {
        return false;
    }
    let mut state = lock(pooled);
    state.leases += 1;
    state.lists_since_reset = state.lists_since_reset.saturating_add(1);
    if state.frame != frame {
        state.frame = frame;
        COUNTS[USED].fetch_add(1, Relaxed);
    }
    true
}

/// A reset allocator of `kind`, kept or made, taken by a thread (`taken`)
/// or by one list alone.
fn take(kind: usize, taken: bool, home: Option<&Arc<Pool>>) -> windows::core::Result<Arc<Pooled>> {
    let kept = match home {
        Some(pool) => pool.take_affine(&FREE[kind], reset),
        None if !affine() => FREE[kind].take(reset),
        None => None,
    };
    let pooled = match kept {
        Some(p) => p,
        None => {
            let Some(host) = crate::host::host() else {
                return Err(windows::core::Error::empty());
            };
            crate::made::at(if kind == COPY { "copy command allocator" } else { "command allocator" }, 0);
            // SAFETY: plain object creation.
            let allocator: ID3D12CommandAllocator = unsafe { host.device.CreateCommandAllocator(KINDS[kind]) }?;
            COUNTS[ALIVE].fetch_add(1, Relaxed);
            Arc::new(Pooled {
                allocator,
                kind,
                recording: AtomicBool::new(false),
                resets: AtomicU32::new(0),
                state: Mutex::default(),
            })
        }
    };
    let mut state = lock(&pooled);
    state.home = home.map(Arc::downgrade);
    state.taken = taken;
    drop(state);
    Ok(pooled)
}

/// Opens the closed list `list`, of `kind`, for recording on one of this
/// thread's allocators: the lease it holds until its recording is done
/// with. The list's earlier submission need not have finished.
pub(crate) fn open(kind: usize, list: &ID3D12GraphicsCommandList) -> windows::core::Result<Lease> {
    // SAFETY: a closed list of ours, onto an allocator of its type no other
    // list is recording on.
    open_with(kind, |allocator| unsafe { list.Reset(allocator, None) }).map(|(lease, ())| lease)
}

/// A new list of `kind`, open for recording on one of this thread's
/// allocators, and its lease.
pub(crate) fn create(kind: usize, device: &ID3D12Device) -> windows::core::Result<(Lease, ID3D12GraphicsCommandList)> {
    // SAFETY: plain object creation, on an allocator of its type no other
    // list is recording on.
    open_with(kind, |allocator| unsafe { device.CreateCommandList(0, KINDS[kind], allocator, None) })
}

/// A new list of `kind`, closed, on no allocator ([`open`] opens it).
pub(crate) fn closed_list(kind: usize, device: &ID3D12Device) -> windows::core::Result<ID3D12GraphicsCommandList> {
    use windows::core::Interface;
    // SAFETY: plain object creation.
    unsafe { device.cast::<ID3D12Device4>()?.CreateCommandList1(0, KINDS[kind], D3D12_COMMAND_LIST_FLAG_NONE) }
}

const USED: usize = 0;
const RESET: usize = 1;
const LISTS: usize = 2;
const SKIPPED: usize = 3;
const ALIVE: usize = 4;
const RETIRED: usize = 5;
/// Since the last report: allocators a list was opened on in a frame
/// (counted once a frame each), allocator resets, lists opened on them,
/// host lists a submission did not send as they held nothing
/// ([`skipped`]); allocators alive; and, since the start, allocators
/// retired for age or peak usage ([`retires`]).
static COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// A submission did not send a host list: it was given back with nothing
/// recorded since (a title list submitted again with no reset).
pub(crate) fn skipped() {
    COUNTS[SKIPPED].fetch_add(1, Relaxed);
}

/// Since the last report (diagnostics): host lists sent that hold no work
/// by `crate::host::HostList::untouched` (no draw, dispatch, copy, clear,
/// texture state or bottom-of-pipe write; barriers on no texture and state
/// alone do not count).
#[cfg(feature = "diagnostics")]
static UNTOUCHED: AtomicU64 = AtomicU64::new(0);

/// A host list with no work by that measure was sent (diagnostics).
#[cfg(feature = "diagnostics")]
pub(crate) fn sent_untouched() {
    UNTOUCHED.fetch_add(1, Relaxed);
}

/// The report's line, per frame (every build, beside the host objects
/// made).
pub(crate) fn log(frames: f64) {
    let [used, reset, lists, skipped] = [USED, RESET, LISTS, SKIPPED].map(|i| COUNTS[i].swap(0, Relaxed));
    let free = IDLE.iter().map(|count| count.load(Relaxed)).sum::<usize>();
    #[cfg(feature = "diagnostics")]
    let untouched = format!(
        "; host lists sent that hold no work (no draw, dispatch, copy, clear, texture state or bottom-of-pipe write) {:.1}",
        UNTOUCHED.swap(0, Relaxed) as f64 / frames
    );
    #[cfg(not(feature = "diagnostics"))]
    let untouched = "";
    tracing::debug!(
        "command allocators a frame: {:.1} recorded into, {:.1} lists opened on them ({:.1} an allocator), {:.1} reset; \
         {} alive, {free} of them idle, {} retired for age or peak usage since the start; host lists not sent as \
         they held nothing {:.1}{untouched}",
        used as f64 / frames,
        lists as f64 / frames,
        lists as f64 / used.max(1) as f64,
        reset as f64 / frames,
        COUNTS[ALIVE].load(Relaxed),
        COUNTS[RETIRED].load(Relaxed),
        skipped as f64 / frames,
    );
}
