// Adapted from VODKA v0.8.0 / larp-more-better v0.7.0, GPL-3.0-or-later
//! Host buffers cut from heaps of ours, for the buffers a frame makes and
//! lets go.
//!
//! A committed buffer is an allocation of the graphics kernel's on
//! Microsoft's runtime (`crate::made`): made and freed every frame by the
//! hundred, they keep the card at paging work. A placed buffer is a piece of
//! a heap that stays: making one maps nothing, and letting it go gives its
//! piece back for the next. vkd3d-proton cuts its buffers so by itself.
//!
//! A piece is whole multiples of 64 KiB, the alignment D3D12 places a
//! buffer on; it is given back when the host destroys the buffer, by a
//! private-data object of the buffer's that the host releases then (as
//! `crate::host`'s `Gone`). The layer lets a buffer go only once the
//! submissions that name it have finished (`crate::host::retire`, a list's
//! reset), so a piece is never taken again while the card may use it.
//!
//! What a piece holds when it is taken again is what the buffer before it
//! held: a committed buffer starts zeroed, a placed one does not. So only
//! buffers whose taker writes every byte it reads later are cut here: upload
//! memory the CPU fills, read-back buffers a copy fills, ray tracing's
//! structures, scratch, decoded inputs, instance arrays and compacted sizes
//! (zeroed by their maker), and a list's indirect arguments. Host copies of
//! title memory, which are read where nothing was written, stay committed
//! (the fed graphics heap's is placed over a heap of its own, new and
//! zeroed: `Host::uav_buffer_in_heap`).
//!
//! A piece may also be taken with no buffer in it ([`Tiles`]): the memory
//! that tiles of a reserved buffer are mapped to, ray tracing's structure
//! memory and positions' pool, and streamed geometry (`crate::sparse`).
//! Their takers write every byte before it is read. Fixed chunks live apart
//! from transient buffers in [`Kind::CardTilesFixed`] and [`Kind::CardGeometryTiles`].
//!
//! **Heaps go back.** A piece is taken from the fullest heap that has room
//! for it, so that pieces gather in few heaps and the others empty. A heap
//! with every piece free is released, but for one spare of each kind kept
//! empty for the next buffers (uploads keep a bounded burst reserve): made and let go every frame, they would
//! otherwise make and release a heap at the boundary. When memory use
//! reaches the target through 12 GiB, or pressure rises on any card,
//! the sweep can release each idle card spare. Past the budget it
//! shortens the wait. Large cards shed surplus spares after twelve idle seconds.
//! A heap's number stays
//! its own while it lives (pieces name it); a released
//! one's number is taken by the next heap made. Releasing is safe once every
//! piece is free: a buffer's piece is given back when the host destroys the
//! buffer, and a [`Tiles`] only once no tile is mapped to it and no
//! submission may use it.
//!
//! **Locks.** Each kind in `POOLS` protects its own heaps and free pieces.
//! The driver call that makes a heap is made outside the pool lock; the heap is
//! installed under the lock afterwards, its number looked for again there
//! ([`take`]). A heap is released after the lock is let go ([`put_back`]).

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// A heap's size, and the largest buffer cut from one (larger ones are
/// committed, as before).
const HEAP: u64 = 128 << 20;
const MOST: u64 = 32 << 20;
/// What a buffer is placed on (`D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT`).
const STEP: u64 = 64 << 10;
/// Let buffers made every frame keep reusing the spare under pressure.
const SPARE_IDLE_MS: u64 = 5_000;
/// A speculative card heap can finish after another heap has emptied.
const SURPLUS_IDLE_MS: u64 = 12_000;
/// VGLALALA's vodka-rdna 9cd83d07: one sweep interval past the budget.
const OVER_BUDGET_IDLE_MS: u64 = 1_000;

/// A heap's size for [`Kind::CardTilesFixed`]. Port of the standalone
/// fixed-heap sizing of LarpCity PR #5692 (commit `15e0c686`), without the
/// PR's chunk moves. Its chunks are the ray tracing structures' single
/// tiles (`crate::rt` `BLOCK_CHUNK`, 64 KiB) and the positions' pool's
/// 1 MiB (`crate::rt` `POOL_CHUNK`), let go in no order and never moved, so
/// a heap goes back only once its last chunk does. Among the frame's
/// buffers in the card's [`HEAP`]s they kept those from emptying; in heaps
/// of 16 MiB of their own a 6 GB card still kept 13 of them with 125-145 MB
/// free after the world loaded. In 4 MiB heaps: 39 heaps holding 15-38 MB
/// free, about 90 MB back to the texture streamer, fps unchanged (#5692).
pub(crate) const FIXED_TILE_HEAP: u64 = 4 << 20;

/// Use the effective budget, falling back to dedicated memory when the
/// system reports no figures. Latched with the chunk size in pieces.
pub(crate) fn geometry_tight() -> bool {
    if crate::cardmem::figures().is_some() {
        crate::cardmem::tight_budget()
    } else {
        heap_size() <= SMALL_CARD_HEAP
    }
}

fn geometry_heap_size(chunk: u64, tight: bool) -> u64 {
    chunk * if tight { 4 } else { 8 }
}

/// Where a buffer's memory is and how it is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Kind {
    /// The card's memory; shaders may write it.
    Card = 0,
    /// Upload memory, mapped for writing.
    Upload = 1,
    /// Read-back memory.
    ReadBack = 2,
    /// System memory the CPU maps (write-back) and shaders read and write
    /// (`Host::shared_buffer`'s).
    Shared = 3,
    /// The card's memory for [`Tiles`] of chunks that never move: ray
    /// tracing's structures and positions' pool (`crate::sparse`), in heaps
    /// of [`FIXED_TILE_HEAP`] apart from the buffers a frame makes (LarpCity
    /// #5692). Chosen by [`tiles`] only; callers ask for [`Kind::Card`].
    CardTilesFixed = 4,
    /// Streamed geometry chunks must not pin the frame's buffer heaps.
    CardGeometryTiles = 5,
}

/// How many [`Kind`]s there are.
const KINDS: usize = 6;
const CARD_KINDS: [Kind; 3] = [Kind::Card, Kind::CardTilesFixed, Kind::CardGeometryTiles];

/// A heap's size on a card with under [`SMALL_CARD`] of its own memory. A
/// heap goes back only when every piece of it is free, and the buffers a
/// frame makes come and go a few megabytes at a time. Use the smallest
/// heap that still fits [`MOST`] to let a heap empty sooner.
/// (LarpCity PR #5691.)
const SMALL_CARD_HEAP: u64 = 32 << 20;
const MEDIUM_CARD_HEAP: u64 = 64 << 20;
const SMALL_CARD: u64 = 10 << 30;

/// The heap size for a card of `dedicated` bytes of its own memory (0:
/// unknown).
/// (LarpCity PR #5691.)
fn heap_size_for(dedicated: u64) -> u64 {
    if dedicated != 0 && dedicated < SMALL_CARD {
        SMALL_CARD_HEAP
    } else if crate::texheap::compact_budget(dedicated) {
        MEDIUM_CARD_HEAP
    } else {
        HEAP
    }
}

/// The heaps' size for the run, by the adapter's memory at the first heap.
/// (LarpCity PR #5691.)
fn heap_size() -> u64 {
    static SIZE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    if let Some(&size) = SIZE.get() {
        return size;
    }
    // Before the host is made the default, not kept: each heap keeps its own size.
    let Some(host) = crate::host::host() else { return HEAP };
    *SIZE.get_or_init(|| heap_size_for(host.adapter_memory()))
}

// Isolate the buffer part of iguessrob's LarpCity #4574, following Fr4nzz's
// #5100. Preserve MOST even with a 32 MiB heap so the same buffers stay
// placed in both runs. Smaller heaps could not fit the largest piece.
fn card_heap_override(raw: &str) -> Option<u64> {
    match raw.trim() {
        "32" => Some(32 << 20),
        "64" => Some(64 << 20),
        "128" => Some(128 << 20),
        _ => None,
    }
}

fn selected_heap_size(kind: Kind, automatic: impl FnOnce() -> u64, card: Option<u64>) -> u64 {
    selected_heap_size_with(kind, automatic, card, crate::pieces::geometry_sizing)
}

fn selected_heap_size_with(
    kind: Kind,
    automatic: impl FnOnce() -> u64,
    card: Option<u64>,
    geometry: impl FnOnce() -> (u64, bool),
) -> u64 {
    match kind {
        Kind::CardTilesFixed => FIXED_TILE_HEAP,
        Kind::CardGeometryTiles => {
            let (chunk, tight) = geometry();
            geometry_heap_size(chunk, tight)
        }
        Kind::Card => card.unwrap_or_else(automatic),
        // Preserve system memory heap sizing and the upload refill window.
        Kind::Upload | Kind::ReadBack | Kind::Shared => if automatic() == SMALL_CARD_HEAP { 64 << 20 } else { HEAP },
    }
}

fn heap_size_of(kind: Kind) -> u64 {
    static CARD: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    let card = if kind == Kind::Card {
        *CARD.get_or_init(|| {
            let raw = std::env::var("LARP_CARD_HEAP_MB").ok()?;
            let size = card_heap_override(&raw);
            if let Some(bytes) = size {
                tracing::info!("card buffer heap override: {} MiB", bytes >> 20);
            } else {
                tracing::warn!("LARP_CARD_HEAP_MB expects 32, 64 or 128, using automatic sizing");
            }
            size
        })
    } else {
        None
    };
    selected_heap_size(kind, heap_size, card)
}

impl Kind {
    /// Where its heaps lie, for `crate::hostmem`.
    fn place(self) -> crate::hostmem::Place {
        if self.on_card() { crate::hostmem::Place::Card } else { crate::hostmem::Place::Pc }
    }

    /// Whether its heaps are in the card's own memory.
    fn on_card(self) -> bool {
        matches!(self, Kind::Card | Kind::CardTilesFixed | Kind::CardGeometryTiles)
    }
}

struct Heap<H = ID3D12Heap> {
    heap: H,
    /// Its size ([`heap_size_of`] its kind).
    size: u64,
    /// Free pieces: offset to length, none touching another.
    free: BTreeMap<u64, u64>,
    /// Their bytes.
    free_bytes: u64,
    /// Number of whole MOST-sized allocations still possible, accounting
    /// for holes. Keep prefill checks out of the individual free lists.
    large_slots: u64,
    /// When a DEFAULT or upload heap became completely free, cleared on reuse.
    empty_since: Option<u64>,
}

impl<H> Heap<H> {
    fn first_fit(&self, len: u64) -> Option<(u64, u64)> {
        if self.free_bytes < len || (len == MOST && self.large_slots == 0) {
            return None;
        }
        self.free.iter().find(|&(_, &n)| n >= len).map(|(&at, &n)| (at, n))
    }

    fn cut(&mut self, at: u64, n: u64, len: u64) {
        self.free.remove(&at);
        if n > len {
            self.free.insert(at + len, n - len);
        }
        self.large_slots -= n / MOST - (n - len) / MOST;
        self.free_bytes -= len;
        self.empty_since = None;
    }

    fn give_back(&mut self, at: u64, mut len: u64) {
        self.free_bytes += len;
        // Remove the right neighbour once, then extend the left one in place.
        if let Some(right) = self.free.remove(&(at + len)) {
            self.large_slots -= right / MOST;
            len += right;
        }
        if let Some((&left, width)) = self.free.range_mut(..at).next_back()
            && left + *width == at
        {
            self.large_slots -= *width / MOST;
            *width += len;
            self.large_slots += *width / MOST;
        } else {
            self.large_slots += len / MOST;
            self.free.insert(at, len);
        }
    }

    fn empty(&self) -> bool {
        self.free_bytes == self.size
    }
}

// Prefer the fullest heap that fits, retaining the first on ties. Once
// a candidate fits, skip free-list scans that cannot improve on it.
fn fullest_fit<H>(heaps: &[Option<Heap<H>>], len: u64) -> Option<(usize, u64, u64)> {
    let mut best = None;
    let mut least_free = u64::MAX;
    for (i, heap) in heaps.iter().enumerate() {
        let Some(h) = heap else { continue };
        if best.is_some() && h.free_bytes >= least_free {
            continue;
        }
        if let Some((at, n)) = h.first_fit(len) {
            best = Some((i, at, n));
            least_free = h.free_bytes;
            if least_free == len {
                break;
            }
        }
    }
    best
}

#[derive(Default)]
struct Pool {
    /// By number; `None`: released, the number free for the next heap made.
    heaps: Vec<Option<Heap>>,
    growth: Growth,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
enum Growth {
    #[default]
    Ready,
    RetryAfter(u64),
    Unsupported,
}

impl Growth {
    fn allowed(self, now: u64) -> bool {
        match self {
            Self::Ready => true,
            Self::RetryAfter(deadline) => now >= deadline,
            Self::Unsupported => false,
        }
    }

    fn failed(self, error: Option<HRESULT>, now: u64) -> Self {
        if self != Self::Unsupported && error == Some(HRESULT(crate::object::E_OUTOFMEMORY)) {
            Self::RetryAfter(now.saturating_add(1_000))
        } else {
            Self::Unsupported
        }
    }
}

// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Pool {}

// Adapted from larp-more-better v0.7.0, GPL-3.0-or-later (PR #219).
// Isolate independently contended locks and counters, never individual pieces.
#[repr(align(64))]
pub(crate) struct CacheLine<T>(pub(crate) T);

static POOLS: [CacheLine<Mutex<Pool>>; KINDS] =
    [const { CacheLine(Mutex::new(Pool { heaps: Vec::new(), growth: Growth::Ready })) }; KINDS];

static PLACED: CacheLine<AtomicU64> = CacheLine(AtomicU64::new(0));
static GIVEN: CacheLine<AtomicU64> = CacheLine(AtomicU64::new(0));
static RELEASED: CacheLine<AtomicU64> = CacheLine(AtomicU64::new(0));

fn pool(kind: Kind) -> std::sync::MutexGuard<'static, Pool> {
    POOLS[kind as usize].0.lock().unwrap_or_else(|e| e.into_inner())
}

fn free_mb<H>(heaps: &[Option<Heap<H>>]) -> u64 {
    heaps.iter().flatten().map(|h| h.free_bytes).sum::<u64>() >> 20
}

/// Free pieces including empty spares, in CARD_KINDS order. Omit a busy
/// kind from the summary instead of waiting for allocations on the frame thread.
pub(crate) fn card_free_mb() -> [Option<u64>; 3] {
    CARD_KINDS.map(|kind| POOLS[kind as usize].0.try_lock().ok().map(|p| free_mb(&p.heaps)))
}

// Adapted from iPixzl/larp's upload burst handling. Keep VODKA's
// independent heap kinds, variable sizes and card pressure policy.
static GROWTH: [CacheLine<Mutex<()>>; KINDS] = [const { CacheLine(Mutex::new(())) }; KINDS];
// Foreground uploads and the speculative worker share one bounded gate.
// It is independent of the texture arena, which itself needs upload heaps.
static UPLOAD_GROWTH: crate::refill::Refill = crate::refill::Refill::new();
const UPLOAD_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
/// The upload spares kept on a system without RAM pressure; fewer is
/// pressure.
const UPLOAD_LIMIT: usize = 2;
/// The upload spares kept where RAM and both video memory groups have room
/// ([`ample`]). An ADS zoom (or a Vice City fly-in) streams a burst of finer
/// mips whose uploads outran two spares, so heaps were made and released
/// around every zoom (Tequila 0.3.0 feedback).
const UPLOAD_AMPLE: usize = 4;
/// The RAM headroom (commit and physical) [`ample`] needs.
const UPLOAD_AMPLE_RAM: u64 = 8 << 30;
const UPLOAD_IDLE_MS: u64 = 10_000;
// Publish the entire reserve policy at once to growth and return paths.
static UPLOAD_SPARES: AtomicUsize = AtomicUsize::new(UPLOAD_LIMIT);
static LOW_RAM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn low_ram() -> bool {
    LOW_RAM.load(Ordering::Relaxed)
}

// Adapted from JamesCicada's #1675. The arena and upload reserve share
// one sample and stay lean until both commit and physical RAM recover.
fn ram_pressure(previous: bool, headroom: Option<(u64, u64)>) -> bool {
    let Some((commit, physical)) = headroom else { return previous };
    commit.min(physical) < if previous { 3 << 30 } else { 2 << 30 }
}

/// Whether entering RAM pressure (`was` to `now`) with physical RAM the
/// short side asks the driver cache to trim its mappings: commit pressure
/// alone is not relieved by unmapping pages.
fn retrims_on_pressure(was: bool, now: bool, headroom: Option<(u64, u64)>) -> bool {
    now && !was && headroom.is_some_and(|(commit, physical)| physical <= commit)
}

/// Room for [`UPLOAD_AMPLE`] spares: RAM headroom of [`UPLOAD_AMPLE_RAM`]
/// both ways, at most half the shared video memory budget in use (where the
/// upload heaps live), and the card under seven eighths of its own.
fn ample(headroom: Option<(u64, u64)>, video: Option<[u64; 4]>) -> bool {
    headroom.is_some_and(|(commit, physical)| commit.min(physical) >= UPLOAD_AMPLE_RAM)
        && video.is_some_and(|[own_budget, own_used, budget, used]| {
            budget > 0 && used <= budget / 2 && own_budget > 0 && own_used <= own_budget / 8 * 7
        })
}

fn upload_spares(ram: bool, headroom: Option<(u64, u64)>, video: Option<[u64; 4]>, previous: usize) -> usize {
    if video.is_some_and(|[_, _, budget, used]| budget > 0 && used > budget / 4 * 3) {
        return 0; // Preserve the shared video memory budget guard.
    }
    if !ram {
        return if ample(headroom, video) { UPLOAD_AMPLE } else { UPLOAD_LIMIT };
    }
    // Match the pipeline workers' critical floor. A failed sample must
    // not relax an existing critical limit.
    headroom.map_or(previous.min(1), |(commit, physical)| usize::from(commit.min(physical) >= 1 << 30))
}

fn upload_growth_allowed() -> bool {
    UPLOAD_SPARES.load(Ordering::Relaxed) >= UPLOAD_LIMIT
}

fn needs_room(pool: &Pool) -> bool {
    if pool.growth != Growth::Ready || !upload_growth_allowed() {
        return false;
    }
    let mut chunks = 0u64;
    for h in pool.heaps.iter().flatten() {
        chunks += h.large_slots;
        if chunks >= 2 {
            return false;
        }
    }
    true
}

fn should_prefill_upload(one: bool, kind: Kind, pool: &Pool) -> bool {
    one && kind == Kind::Upload && needs_room(pool)
}

fn request_growth(device: &ID3D12Device) {
    use std::sync::{OnceLock, mpsc};
    static WORKER: OnceLock<Option<mpsc::SyncSender<()>>> = OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel(1);
        let device = device.clone();
        let work = move || {
            while rx.recv().is_ok() {
                let Some(_growth) = UPLOAD_GROWTH.begin(UPLOAD_WAIT) else { continue };
                let needed = needs_room(&pool(Kind::Upload));
                if needed {
                    let _ = grow(&device, Kind::Upload, 0);
                }
            }
        };
        std::thread::Builder::new().name("larp-upload-heaps".into()).spawn(work).ok().map(|_| tx)
    });
    if let Some(tx) = worker {
        let _ = tx.try_send(());
    }
}

/// `LARP_CARD_HEAP_PREFILL` (default on; `0`/`off` makes card heaps only
/// on a miss, as before): a card heap is made ahead on a thread of its own
/// when the card pool's room runs low ([`card_needs_room`]) and the card
/// has room to spare ([`card_prefill_room`]), so a translator or submitter
/// that crosses into new cells while driving (streamed, texture and
/// geometry pools grow) finds room instead of waiting on a 128 MiB
/// `CreateHeap`.
fn card_prefill_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse_card_prefill(std::env::var("LARP_CARD_HEAP_PREFILL").ok().as_deref());
        tracing::info!(
            on,
            headroom_mb = CARD_PREFILL_HEADROOM >> 20,
            "placed buffer heaps: card heaps made ahead in the background while the card has room \
             (LARP_CARD_HEAP_PREFILL)"
        );
        on
    })
}

fn parse_card_prefill(raw: Option<&str>) -> bool {
    raw.is_none_or(|raw| !matches!(raw.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// What the card must keep below its target past a heap made ahead.
const CARD_PREFILL_HEADROOM: u64 = 2 << 30;
/// The least time between two card heaps asked for ahead.
const CARD_PREFILL_EVERY_MS: u64 = 1_000;

/// Whether the card has room for a heap of `heap` bytes made ahead: figures
/// with a budget, not a card that shares its alias pool for want of
/// memory (`tight`), and more than [`CARD_PREFILL_HEADROOM`] left under the
/// target with the heap made. With no figures, no.
fn card_prefill_room(figures: Option<crate::cardmem::Figures>, heap: u64, tight: bool) -> bool {
    figures.is_some_and(|f| {
        !tight && f.budget != 0 && f.target().saturating_sub(f.used) > CARD_PREFILL_HEADROOM.saturating_add(heap)
    })
}

/// Whether the card pool's room has run low: it can grow, and its heaps'
/// free bytes are under one heap of `heap` bytes, or none of them has a
/// free piece for the largest buffer placed ([`MOST`]).
fn card_needs_room<H>(growth: Growth, heaps: &[Option<Heap<H>>], heap: u64) -> bool {
    if growth != Growth::Ready {
        return false;
    }
    let (mut free, mut fits) = (0, false);
    for h in heaps.iter().flatten() {
        free += h.free_bytes;
        fits |= h.large_slots != 0;
        if free >= heap && fits {
            return false;
        }
    }
    true
}

/// When a card heap was last asked for ahead ([`CARD_PREFILL_EVERY_MS`]).
static CARD_PREFILL_ASKED: AtomicU64 = AtomicU64::new(0);
/// Card heaps made ahead.
static CARD_PREFILLED: AtomicU64 = AtomicU64::new(0);

/// Whether a take of the card pool asks for a heap ahead (under the pool
/// lock: the cheap checks first).
fn should_prefill_card(one: bool, kind: Kind, pool: &Pool) -> bool {
    one && kind == Kind::Card
        && card_prefill_on()
        && crate::host::now_ms().saturating_sub(CARD_PREFILL_ASKED.load(Ordering::Relaxed)) >= CARD_PREFILL_EVERY_MS
        && card_needs_room(pool.growth, &pool.heaps, heap_size_of(Kind::Card))
}

/// Asks the card heaps' thread for a heap ahead. It looks again, with the
/// card's figures sampled then, under the card pool's growth lock, so a
/// miss meanwhile waits for its heap instead of making one of its own.
fn request_card_growth(device: &ID3D12Device) {
    use std::sync::{OnceLock, mpsc};
    static WORKER: OnceLock<Option<mpsc::SyncSender<()>>> = OnceLock::new();
    let now = crate::host::now_ms();
    let last = CARD_PREFILL_ASKED.load(Ordering::Relaxed);
    if now.saturating_sub(last) < CARD_PREFILL_EVERY_MS
        || CARD_PREFILL_ASKED.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err()
    {
        return;
    }
    let worker = WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel(1);
        let device = device.clone();
        let work = move || {
            while rx.recv().is_ok() {
                let _growth = GROWTH[Kind::Card as usize].0.lock().unwrap_or_else(|e| e.into_inner());
                let heap = heap_size_of(Kind::Card);
                if !card_prefill_room(crate::cardmem::fresh_figures(), heap, crate::cardmem::tight_budget()) {
                    continue;
                }
                let needed = {
                    let pool = pool(Kind::Card);
                    card_needs_room(pool.growth, &pool.heaps, heap)
                };
                if needed && grow(&device, Kind::Card, 0).is_some() {
                    let made = CARD_PREFILLED.fetch_add(1, Ordering::Relaxed) + 1;
                    if made == 1 {
                        tracing::info!(
                            heap_mb = heap >> 20,
                            "placed buffer heaps: a card heap was made ahead of a miss (the first; LARP_CARD_HEAP_PREFILL)"
                        );
                    }
                }
            }
        };
        std::thread::Builder::new().name("larp-card-heaps".into()).spawn(work).ok().map(|_| tx)
    });
    if let Some(tx) = worker {
        let _ = tx.try_send(());
    }
}

fn trim_upload(empty: usize, since: Option<u64>, now: u64, limit: usize, newest: bool) -> bool {
    match limit {
        0 => true,
        1 => !newest || since.is_none_or(|t| now.saturating_sub(t) >= UPLOAD_IDLE_MS),
        _ => empty > 1 && !newest && since.is_some_and(|t| now.saturating_sub(t) >= UPLOAD_IDLE_MS),
    }
}

/// Trim one cold spare per tick. Under moderate RAM pressure only the
/// newest warm spare survives, and under critical pressure none do.
/// Freeing a heap can enter the driver, so release after unlocking the table.
pub(crate) fn second() {
    if tracing::enabled!(tracing::Level::DEBUG) {
        let [placed_card_free_mb, placed_fixed_tiles_free_mb, placed_geometry_tiles_free_mb] = card_free_mb();
        tracing::debug!(
            placed_card_free_mb,
            placed_fixed_tiles_free_mb,
            placed_geometry_tiles_free_mb,
            "free space in placed buffer heaps (MiB)"
        );
    }
    let headroom = crate::pipeline::avail_memory_headroom();
    let was = low_ram();
    let ram = ram_pressure(was, headroom);
    LOW_RAM.store(ram, Ordering::Relaxed);
    if retrims_on_pressure(was, ram, headroom) {
        crate::drivercache::physical_pressure_rose();
    }
    if ram {
        crate::pager::reclaim_kept();
    }
    let video = crate::host::host().and_then(|h| h.video_memory());
    let limit = upload_spares(ram, headroom, video, UPLOAD_SPARES.load(Ordering::Relaxed));
    UPLOAD_SPARES.store(limit, Ordering::Relaxed);
    // A full reaper can retry next second without making the presenting
    // thread free scratch arenas or up to 128 MiB of read buffers.
    if let Some(tx) = reaper() {
        let _ = tx.try_send(ReleaseWork::TrimIdle);
    } else {
        crate::detile_gpu::trim_idle();
    }
    let pressure = limit < UPLOAD_LIMIT;
    if !pressure && !crate::perf_flags::upload_heap_retain() {
        return;
    }
    let now = crate::host::now_ms();
    let mut retired = Vec::new();
    {
        let mut pool = pool(Kind::Upload);
        let empties = pool.heaps.iter().enumerate().filter_map(|(i, h)| {
            h.as_ref().filter(|h| h.empty()).map(|h| (i, h.empty_since))
        });
        let empty = empties.clone().count();
        let newest = empties.max_by_key(|&(_, since)| since).map(|(i, _)| i);
        for (i, slot) in pool.heaps.iter_mut().enumerate() {
            if slot.as_ref().is_some_and(|h| h.empty() && trim_upload(empty, h.empty_since, now, limit, newest == Some(i))) {
                if let Some(heap) = slot.take() {
                    retired.push((Kind::Upload, heap));
                }
                if !pressure {
                    break;
                }
            }
        }
    }
    if !retired.is_empty() {
        retire_heaps(retired);
    }
}

// Charge the entire batch, including the one in the driver, until destruction
// finishes. A queue slot alone can hold several 128 MiB heaps.
const MAX_DEFERRED_BYTES: u64 = 256 << 20;

struct DeferredBytes<'a> {
    pending: &'a AtomicU64,
    bytes: u64,
}

fn reserve_release(
    pending: &AtomicU64,
    bytes: u64,
    upload_limit: usize,
    card: Option<crate::cardmem::Figures>,
) -> Option<DeferredBytes<'_>> {
    if upload_limit < UPLOAD_LIMIT || card.is_some_and(|f| f.budget != 0 && f.used >= f.target()) {
        return None;
    }
    pending.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
        used.checked_add(bytes).filter(|&total| total <= MAX_DEFERRED_BYTES)
    }).ok()?;
    Some(DeferredBytes { pending, bytes })
}

impl Drop for DeferredBytes<'_> {
    fn drop(&mut self) {
        self.pending.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

struct ReleaseBatch {
    heaps: Vec<(Kind, Heap)>,
    reservation: Option<DeferredBytes<'static>>,
}

impl Drop for ReleaseBatch {
    fn drop(&mut self) {
        for (kind, heap) in self.heaps.drain(..) {
            release(kind, Some(heap));
        }
        // The reservation drops after every driver release, including on
        // worker startup failure, queue overflow or disconnection.
    }
}

/// WDDM destruction can block a translator for tens of milliseconds. Defer
/// only while there is headroom. Every fallback drops the batch off-lock.
fn retire_heaps(heaps: Vec<(Kind, Heap)>) {
    static PENDING: AtomicU64 = AtomicU64::new(0);
    let bytes = heaps.iter().map(|(_, heap)| heap.size).sum();
    let reservation = reserve_release(&PENDING, bytes, UPLOAD_SPARES.load(Ordering::Relaxed), crate::cardmem::figures());
    let batch = ReleaseBatch { heaps, reservation };
    if batch.reservation.is_none() {
        return;
    }
    if let Some(tx) = reaper() {
        let _ = tx.try_send(ReleaseWork::Heaps(batch));
    }
}

enum ReleaseWork {
    Heaps(ReleaseBatch),
    TrimIdle,
    TrimCard,
}

static REAPER: std::sync::OnceLock<Option<std::sync::mpsc::SyncSender<ReleaseWork>>> = std::sync::OnceLock::new();

fn reaper() -> Option<&'static std::sync::mpsc::SyncSender<ReleaseWork>> {
    use std::sync::mpsc;
    const REAPER_QUEUE: usize = 8;
    REAPER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel(REAPER_QUEUE);
        std::thread::Builder::new().name("larp-heap-release".into()).spawn(move || {
            // SAFETY: lowers only this background reaper thread's priority so
            // WDDM teardown never preempts title or list-translator threads.
            unsafe {
                use windows::Win32::System::Threading::{
                    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
                };
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            for work in rx {
                match work {
                    ReleaseWork::Heaps(batch) => drop(batch),
                    ReleaseWork::TrimIdle => {
                        crate::detile_gpu::trim_idle();
                        crate::mips::trim_idle_read_pool();
                    }
                    ReleaseWork::TrimCard => {
                        let spare = take_spare(Kind::Card, crate::host::now_ms(), SURPLUS_IDLE_MS, 1);
                        release(Kind::Card, spare);
                    }
                }
            }
        }).ok().map(|_| tx)
    }).as_ref()
}

/// A piece of `len` bytes of a heap of `kind`: the heap, its number and the
/// offset. Taken from the fullest heap with a free piece that long (module
/// comment, "Heaps go back"), first fit within it; a heap is made when none
/// has room.
///
/// `POOLS` protects the table only: the heap is made outside the pool lock, so
/// that a creation (a driver call of 128 MiB) never holds up the buffers the
/// host gives back ([`put_back`]) or another take that finds room. The made
/// heap is then installed under the lock, in a free number looked for again
/// (one may have been released meanwhile), with its first piece cut from it.
/// A heap is in `POOLS` only once installed, so nothing cuts from it or
/// releases it before. Only misses serialize, and only within the same kind.
#[track_caller]
fn take(device: &ID3D12Device, kind: Kind, len: u64) -> Option<(ID3D12Heap, usize, u64)> {
    let one = crate::perf_flags::heap_grow_one();
    // Some(None) is a refusal, not a request for more space.
    let available = || {
        let mut pool = pool(kind);
        if let Some((i, at, n)) = fullest_fit(&pool.heaps, len)
            && let Some(h) = pool.heaps[i].as_mut()
        {
            h.cut(at, n, len);
            let result = (h.heap.clone(), i, at);
            // Trigger background upload refill for any allocation size so small
            // command-list scratch chunks cannot drain the pool to zero and hit
            // a synchronous 128 MiB CreateHeap stall on a translator thread.
            let ahead = should_prefill_upload(one, kind, &pool) || should_prefill_card(one, kind, &pool);
            return Some(Some((result, ahead)));
        }
        (pool.growth != Growth::Ready && !pool.growth.allowed(crate::host::now_ms())).then_some(None)
    };
    let make = || {
        let made = grow(device, kind, len)?;
        // A miss on the card pool made its heap here: the next one is made
        // ahead if the room runs low again (the thread looks).
        let ahead = one
            && (kind == Kind::Upload && heap_size_of(kind) - len < 2 * MOST
                || kind == Kind::Card && card_prefill_on());
        Some((made, ahead))
    };
    let (piece, ahead) = take_or_grow(kind, one, available, make)?;
    if ahead {
        match kind {
            Kind::Upload if upload_growth_allowed() => request_growth(device),
            Kind::Card => request_card_growth(device),
            _ => {}
        }
    }
    Some(piece)
}

fn take_or_grow<T>(
    kind: Kind,
    one: bool,
    available: impl Fn() -> Option<Option<T>>,
    make: impl FnOnce() -> Option<T>,
) -> Option<T> {
    if !one {
        available().unwrap_or_else(make)
    } else if kind == Kind::Upload {
        UPLOAD_GROWTH.get_or_grow(UPLOAD_WAIT, available, make)
    } else {
        available().unwrap_or_else(|| {
            let _growth = GROWTH[kind as usize].0.lock().unwrap_or_else(|e| e.into_inner());
            available().unwrap_or_else(make)
        })
    }
}

// DRED can report released heaps alongside live ones. Pool slots are reused,
// so give each named heap a generation shared across all kinds and devices.
fn heap_name(kind: Kind, size: u64) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let generation = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("placed buffer heap {kind:?} gen={generation} bytes={size}")
}

// A zero reservation installs a whole spare. Failure to make a speculative
// heap must never blacklist normal allocations.
fn grow(device: &ID3D12Device, kind: Kind, len: u64) -> Option<(ID3D12Heap, usize, u64)> {
    let size = heap_size_of(kind);
    let free_bytes = size.checked_sub(len)?;
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: size,
        Properties: match kind {
            Kind::Card | Kind::CardTilesFixed | Kind::CardGeometryTiles => {
                D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() }
            }
            Kind::Upload => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() },
            Kind::ReadBack => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
            Kind::Shared => D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            },
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    let made = unsafe { device.CreateHeap(&desc, &mut heap) };
    let error = made.as_ref().err().map(|e| e.code());
    let Some(heap) = made.ok().and(heap) else {
        if len == 0 {
            return None;
        }
        let mut pool = pool(kind);
        let previous = pool.growth;
        pool.growth = previous.failed(error, crate::host::now_ms());
        let state = pool.growth;
        drop(pool);
        if previous == Growth::Ready || (previous != state && state == Growth::Unsupported) {
            tracing::warn!(kind = kind as usize, ?error, ?state, "heap growth failed, falling back to committed buffers");
        }
        return None;
    };
    crate::made::at("heap of placed buffers", size);
    crate::hostmem::heap_of_pieces(kind.place(), size);
    crate::host::name(&heap, || heap_name(kind, size));
    let mut free = BTreeMap::new();
    if free_bytes > 0 {
        free.insert(len, free_bytes);
    }
    let made = Heap {
        heap: heap.clone(), size, free, free_bytes, large_slots: free_bytes / MOST,
        empty_since: (len == 0).then(crate::host::now_ms),
    };
    let mut pool = pool(kind);
    // Returns or a pressure sweep can race a speculative CreateHeap.
    if len == 0 && match kind {
        Kind::Upload => !upload_growth_allowed()
            || pool.heaps.iter().flatten().filter(|h| h.empty()).count() >= UPLOAD_SPARES.load(Ordering::Relaxed),
        Kind::Card => crate::cardmem::pressure_level() >= 1 || crate::cardmem::recovering()
            || !card_needs_room(pool.growth, &pool.heaps, size),
        _ => false,
    } {
        drop(pool);
        release(kind, Some(made));
        return None;
    }
    if len != 0 && matches!(pool.growth, Growth::RetryAfter(_)) {
        pool.growth = Growth::Ready;
    }
    let number = match pool.heaps.iter().position(Option::is_none) {
        Some(i) => {
            pool.heaps[i] = Some(made);
            i
        }
        None => {
            pool.heaps.push(Some(made));
            pool.heaps.len() - 1
        }
    };
    Some((heap, number, 0))
}

/// Gives a placed buffer's piece back ([`put_back`]), counted.
fn give(kind: Kind, heap: usize, at: u64, len: u64) {
    put_back(kind, heap, at, len);
    GIVEN.0.fetch_add(1, Ordering::Relaxed);
}

// At moderate pressure keep the newly emptied heap in preference to a
// colder spare. A burst ending just before the sweep still gets reused.
fn retire_on_return(limit: usize, returned: usize, mut others: impl Iterator<Item = usize>) -> Option<usize> {
    match limit {
        0 => Some(returned),
        1 => others.next(),
        _ => others.nth(limit - 1).map(|_| returned),
    }
}

/// A piece free again: joined with the free pieces beside it. A heap it
/// leaves empty is released unless it is its kind's spare (module comment,
/// "Heaps go back").
fn put_back(kind: Kind, heap: usize, at: u64, len: u64) {
    let retain = kind == Kind::Upload && crate::perf_flags::upload_heap_retain();
    let released = {
        let mut pool = pool(kind);
        let Some(Some(h)) = pool.heaps.get_mut(heap) else { return };
        h.give_back(at, len);
        if !h.empty() {
            return;
        }
        if kind.on_card() || kind == Kind::Upload {
            h.empty_since = Some(crate::host::now_ms());
        }
        let mut others = pool.heaps.iter().enumerate().filter_map(|(i, h)| {
            (i != heap && h.as_ref().is_some_and(Heap::empty)).then_some(i)
        });
        let limit = UPLOAD_SPARES.load(Ordering::Relaxed);
        let retire = if kind == Kind::Upload && (retain || limit < UPLOAD_LIMIT) {
            retire_on_return(limit, heap, others)
        } else {
            others.next().map(|_| heap)
        };
        retire.and_then(|i| pool.heaps[i].take())
    };
    // The pool lock is gone before either deferred or immediate destruction.
    if let Some(heap) = released {
        retire_heaps(vec![(kind, heap)]);
    }
}

fn release(kind: Kind, released: Option<Heap>) {
    if let Some(h) = released {
        crate::hostmem::heap_of_pieces_gone(kind.place(), h.size);
        RELEASED.0.fetch_add(1, Ordering::Relaxed);
        drop(h);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CardTrim {
    Surplus,
    Pressure(u64),
}

/// The card heaps' sweep for figures `f`. Past the budget, and while the card
/// recovers from a spill (`crate::cardmem::recovering`, Wave 5L) even once
/// back under it, a spare empty for one sweep goes: what the system moved to
/// the PC's memory needs that room to come back.
fn card_trim(f: crate::cardmem::Figures, tight: bool, recovering: bool, level: u32) -> Option<CardTrim> {
    if f.over_budget() || (recovering && f.budget != 0) {
        Some(CardTrim::Pressure(OVER_BUDGET_IDLE_MS))
    } else if f.budget != 0 && (level >= 1 || ((tight || crate::texheap::compact_budget(f.budget)) && f.used >= f.target())) {
        Some(CardTrim::Pressure(SPARE_IDLE_MS))
    } else if !tight && f.budget != 0 {
        Some(CardTrim::Surplus)
    } else {
        None
    }
}

// Adapted from hodenbaer's VODKA #1541. A pool that cannot grow may
// still be able to serve the next allocation from its spare.
fn trim_card_spare(growth: Growth, empty: bool, empty_since: Option<u64>, now: u64, idle_ms: u64) -> bool {
    empty && growth.allowed(now) && empty_since.is_some_and(|since| now.saturating_sub(since) >= idle_ms)
}

// Under normal load remove only surplus spares, oldest first. Keep the
// decision and the removal under the same lock as allocation and return.
fn take_spare(kind: Kind, now: u64, idle_ms: u64, keep: usize) -> Option<Heap> {
    let mut pool = pool(kind);
    let growth = pool.growth;
    take_cold_spare(&mut pool.heaps, growth, now, idle_ms, keep)
}

fn take_cold_spare<H>(
    heaps: &mut [Option<Heap<H>>], growth: Growth, now: u64, idle_ms: u64, keep: usize,
) -> Option<Heap<H>> {
    if keep != 0 && heaps.iter().flatten().filter(|h| h.empty()).nth(keep).is_none() {
        return None;
    }
    heaps.iter_mut()
        .filter(|h| h.as_ref().is_some_and(|h| trim_card_spare(growth, h.empty(), h.empty_since, now, idle_ms)))
        .min_by_key(|h| h.as_ref().and_then(|h| h.empty_since))
        .and_then(Option::take)
}

/// Releases cold, fully empty DEFAULT heaps. Under pressure even the last spare can go.
/// The pool lock covers the age check and removal, so a racing allocation
/// either gets the heap and clears its age or searches for another one.
pub(crate) fn trim_idle_card_spare() {
    let Some(f) = crate::cardmem::figures() else { return };
    let idle_ms = match card_trim(f, crate::cardmem::tight_budget(), crate::cardmem::recovering(), crate::cardmem::pressure_level()) {
        None => return,
        Some(CardTrim::Surplus) => {
            // This sweep runs under the submission lock. Let the reaper
            // check the pool and release any surplus without blocking it.
            if let Some(Some(tx)) = REAPER.get() {
                let _ = tx.try_send(ReleaseWork::TrimCard);
            }
            return;
        }
        Some(CardTrim::Pressure(idle_ms)) => idle_ms,
    };
    let now = crate::host::now_ms();
    let released = CARD_KINDS.map(|kind| (kind, take_spare(kind, now, idle_ms, 0)));
    // This pressure sweep only runs at or above target. Reclaim before returning,
    // even if the next memory sample would allow deferral again.
    for (kind, spare) in released {
        release(kind, spare);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_KINDS: [Kind; KINDS] = [
        Kind::Card, Kind::Upload, Kind::ReadBack, Kind::Shared, Kind::CardTilesFixed, Kind::CardGeometryTiles,
    ];

    #[test]
    fn free_mb_sums_fragments_and_spares_before_rounding_and_skips_released_heaps() {
        let fragments = || card_heap(2 << 20, &[(0, 384 << 10), (1 << 20, 384 << 10)]);
        let spare = card_heap(FIXED_TILE_HEAP, &[(0, FIXED_TILE_HEAP)]);
        assert_eq!(free_mb(&[fragments(), None, fragments(), spare]), 1 + (FIXED_TILE_HEAP >> 20));
    }

    #[test]
    fn fullest_fit_skips_fragmented_heaps_and_keeps_first_tie() {
        let heaps = [
            None,
            card_heap(64, &[(0, 48)]),
            card_heap(64, &[(0, 8), (16, 8)]),
            card_heap(64, &[(0, 8), (24, 16)]),
            card_heap(64, &[(0, 24)]),
            card_heap(64, &[(32, 16)]),
        ];
        assert_eq!(fullest_fit(&heaps[..5], 16), Some((3, 24, 16)));
        assert_eq!(fullest_fit(&heaps, 16), Some((5, 32, 16)));
        assert_eq!(fullest_fit(&heaps, 49), None);
    }

    #[test]
    fn kinds_lock_independently_and_pieces_coalesce_on_return() {
        assert_eq!(std::mem::align_of_val(&POOLS[0]), 64);
        assert_eq!(std::mem::align_of_val(&GROWTH[0]), 64);
        assert_eq!(std::mem::align_of_val(&PLACED), 64);
        let mut guards = Vec::new();
        for kind in ALL_KINDS {
            guards.push(POOLS[kind as usize].0.try_lock().expect("independent pool"));
        }
        assert_eq!(card_free_mb(), [None; 3]);
        drop(guards);

        for kind in ALL_KINDS {
            let mut heap = Heap {
                heap: kind, size: 64, free: BTreeMap::from([(0, 64)]), free_bytes: 64, large_slots: 0, empty_since: Some(0),
            };
            for len in [16, 32] {
                let (at, n) = heap.first_fit(len).unwrap();
                heap.cut(at, n, len);
            }
            assert_eq!(heap.first_fit(17), None);
            assert_eq!(heap.empty_since, None);
            heap.give_back(0, 16);
            assert_eq!(heap.free_bytes, 32);
            assert_eq!(heap.first_fit(32), None); // Two separate pieces.
            heap.give_back(16, 32);
            assert!(heap.empty());
            assert_eq!(heap.first_fit(64), Some((0, 64)));
        }
    }

    fn card_heap(size: u64, pieces: &[(u64, u64)]) -> Option<Heap<()>> {
        let free: BTreeMap<u64, u64> = pieces.iter().copied().collect();
        let free_bytes = free.values().sum();
        let large_slots = free.values().map(|&n| n / MOST).sum();
        Some(Heap { heap: (), size, free, free_bytes, large_slots, empty_since: None })
    }

    #[test]
    fn prefill_capacity_matches_free_runs_after_mixed_returns() {
        let mut h = card_heap(HEAP, &[(0, HEAP)]).unwrap();
        let mut live = Vec::new();
        let check = |h: &Heap<()>| {
            assert_eq!(h.free_bytes, h.free.values().sum::<u64>());
            assert_eq!(h.large_slots, h.free.values().map(|&n| n / MOST).sum::<u64>());
            assert_eq!(h.first_fit(MOST).is_some(), h.large_slots != 0);
        };
        for len in [STEP, MOST, MOST - STEP, MOST / 2, STEP, MOST / 2 - STEP, MOST] {
            let (at, n) = h.first_fit(len).unwrap();
            h.cut(at, n, len);
            live.push((at, len));
            check(&h);
        }
        for i in [1, 3, 0, 2, 6, 4, 5] {
            let (at, len) = live[i];
            h.give_back(at, len);
            check(&h);
        }
        assert_eq!(h.first_fit(HEAP), Some((0, HEAP)));
    }

    #[test]
    fn card_prefill_switch_is_default_on() {
        assert!(parse_card_prefill(None));
        assert!(parse_card_prefill(Some("1")));
        for off in ["0", " 0 ", "off", "OFF", "false", "no"] {
            assert!(!parse_card_prefill(Some(off)), "{off:?}");
        }
    }

    #[test]
    fn card_prefill_needs_two_gib_past_the_heap_under_the_target() {
        use crate::cardmem::Figures;
        const GIB: u64 = 1 << 30;
        let heap = HEAP;
        // A 16 GB card (RTX 4080) at 9 GiB used: plenty of room.
        let roomy = Figures { budget: 15 * GIB, system: 15 * GIB, used: 9 * GIB };
        assert!(card_prefill_room(Some(roomy), heap, false));
        // Exactly at the edge: the target less the heap leaves 2 GiB, not more.
        let edge = Figures { used: roomy.target() - CARD_PREFILL_HEADROOM - heap, ..roomy };
        assert!(!card_prefill_room(Some(edge), heap, false));
        assert!(card_prefill_room(Some(Figures { used: edge.used - 1, ..edge }), heap, false));
        // Near or past the target or budget: never.
        for used in [roomy.target() - GIB, roomy.target(), roomy.budget, roomy.budget + GIB] {
            assert!(!card_prefill_room(Some(Figures { used, ..roomy }), heap, false), "{used}");
        }
        // No figures, no budget, or a card that shares its alias pool: never.
        assert!(!card_prefill_room(None, heap, false));
        assert!(!card_prefill_room(Some(Figures { budget: 0, ..roomy }), heap, false));
        assert!(!card_prefill_room(Some(roomy), heap, true));
    }

    #[test]
    fn card_prefill_only_when_the_pool_runs_low() {
        let heap = HEAP;
        // An empty spare: room enough.
        let spare = [card_heap(heap, &[(0, heap)])];
        assert!(!card_needs_room(Growth::Ready, &spare, heap));
        // Two heaps with half a heap free each, in pieces that fit MOST.
        let halves = [card_heap(heap, &[(0, heap / 2)]), card_heap(heap, &[(heap / 2, heap / 2)])];
        assert!(!card_needs_room(Growth::Ready, &halves, heap));
        // Under a heap free in all.
        let low = [card_heap(heap, &[(0, heap / 2)]), card_heap(heap, &[(0, MOST)]), None];
        assert!(card_needs_room(Growth::Ready, &low, heap));
        // A heap's worth free, but no piece fits the largest buffer.
        let pieces: Vec<(u64, u64)> = (0..heap / MOST * 2).map(|i| (i * MOST, MOST / 2)).collect();
        let scattered = [card_heap(heap, &pieces), card_heap(heap, &pieces)];
        assert!(card_needs_room(Growth::Ready, &scattered, heap));
        // No heaps at all, or a pool that cannot grow now.
        assert!(card_needs_room(Growth::Ready, &[] as &[Option<Heap<()>>], heap));
        assert!(!card_needs_room(Growth::RetryAfter(5), &low, heap));
        assert!(!card_needs_room(Growth::Unsupported, &low, heap));
    }

    #[test]
    fn deferred_release_charges_batches_through_destruction_and_never_exceeds_256_mib() {
        let pending = AtomicU64::new(0);
        let reserve = |bytes| reserve_release(&pending, bytes, UPLOAD_LIMIT, None);
        let in_driver = reserve(HEAP).unwrap();
        let queued = reserve(4 * SMALL_CARD_HEAP).unwrap();
        assert_eq!(pending.load(Ordering::Relaxed), 256 << 20);
        assert!(reserve(FIXED_TILE_HEAP).is_none());
        assert!(reserve(u64::MAX).is_none());
        drop(in_driver);
        assert_eq!(pending.load(Ordering::Relaxed), HEAP);
        drop(queued);
        assert!(reserve(3 * HEAP).is_none());
        assert_eq!(pending.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn deferred_release_bypasses_card_and_system_memory_pressure() {
        use crate::cardmem::Figures;
        let pending = AtomicU64::new(0);
        let f = Figures { budget: 8 << 30, system: 12 << 30, used: 0 };
        let reserve = |limit, used| reserve_release(&pending, HEAP, limit, Some(Figures { used, ..f }));
        assert!(reserve(UPLOAD_LIMIT, f.target() - 1).is_some());
        for used in [f.target(), f.budget, f.budget + 1] {
            assert!(reserve(UPLOAD_LIMIT, used).is_none());
        }
        for limit in [0, 1] {
            assert!(reserve(limit, 0).is_none());
        }
        assert_eq!(pending.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn heap_names_distinguish_kinds_and_reused_slots() {
        let mut generations = std::collections::HashSet::new();
        for (kind, label, size) in [
            (Kind::Card, "Card", HEAP),
            (Kind::Upload, "Upload", HEAP),
            (Kind::ReadBack, "ReadBack", HEAP),
            (Kind::Shared, "Shared", HEAP),
            (Kind::CardTilesFixed, "CardTilesFixed", FIXED_TILE_HEAP),
            (Kind::CardGeometryTiles, "CardGeometryTiles", geometry_heap_size(crate::pieces::CHUNK_TIGHT, true)),
            (Kind::Card, "Card", HEAP), // A replacement in the same slot.
        ] {
            let name = heap_name(kind, size);
            let (prefix, rest) = name.split_once(" gen=").unwrap();
            assert_eq!(prefix, format!("placed buffer heap {label}"));
            let (generation, bytes) = rest.split_once(" bytes=").unwrap();
            assert_eq!(bytes.parse::<u64>().unwrap(), size);
            assert!(generations.insert(generation.parse::<u64>().unwrap()));
        }
    }

    #[test]
    fn upload_growth_does_not_gate_other_heap_kinds_or_uncoordinated_requests() {
        let result = take_or_grow(Kind::Upload, true, || None, || {
            // Simulate a driver callback while the upload heap is being created.
            assert_eq!(take_or_grow(Kind::Upload, true, || None, || Some(0)), None);
            assert_eq!(take_or_grow(Kind::Upload, false, || None, || Some(1)), Some(1));
            for kind in ALL_KINDS.into_iter().filter(|&kind| kind != Kind::Upload) {
                assert_eq!(take_or_grow(kind, true, || None, || Some(2)), Some(2));
            }
            Some(3)
        });
        assert_eq!(result, Some(3));
    }

    #[test]
    fn transient_memory_pressure_does_not_disable_a_pool_for_the_session() {
        let oom = Some(HRESULT(crate::object::E_OUTOFMEMORY));
        let cooling = Growth::Ready.failed(oom, 100);
        assert!(!cooling.allowed(1099));
        assert!(cooling.allowed(1100));
        let unsupported = cooling.failed(None, 1100);
        assert!(!unsupported.allowed(u64::MAX));
        assert_eq!(unsupported.failed(oom, 1200), Growth::Unsupported);
    }

    #[test]
    fn upload_bursts_hold_spares_only_while_useful() {
        assert_eq!(UPLOAD_LIMIT, 2);
        assert!(!trim_upload(2, Some(20), UPLOAD_IDLE_MS + 19, UPLOAD_LIMIT, false));
        assert!(trim_upload(2, Some(20), UPLOAD_IDLE_MS + 20, UPLOAD_LIMIT, false));
        assert!(!trim_upload(2, Some(20), UPLOAD_IDLE_MS + 20, UPLOAD_LIMIT, true));
        assert!(!trim_upload(1, Some(20), UPLOAD_IDLE_MS + 20, UPLOAD_LIMIT, true));
        assert!(trim_upload(1, Some(20), 20, 0, true));
        assert!(trim_upload(2, Some(20), 20, 1, false));
        assert!(!trim_upload(2, Some(20), 20, 1, true));
        assert!(trim_upload(1, Some(20), UPLOAD_IDLE_MS + 20, 1, true));
        assert_eq!(retire_on_return(1, 4, [2].into_iter()), Some(2));
        assert_eq!(retire_on_return(UPLOAD_LIMIT, 2, 0..2), Some(2));
        assert_eq!(retire_on_return(UPLOAD_LIMIT, 1, 0..1), None);
    }

    #[test]
    fn repeated_upload_bursts_reuse_one_spare_unless_ram_is_critical() {
        let gib = 1 << 30;
        let allocations = |sample| {
            let ram = ram_pressure(false, Some(sample));
            let limit = upload_spares(ram, Some(sample), None, UPLOAD_LIMIT);
            let mut made = 0;
            let mut spare = None;
            for burst in 0..20 {
                let now = burst * 1000;
                let heap = take_or_grow(Kind::Upload, false, || spare.map(Some), || {
                    made += 1;
                    Some(made)
                }).unwrap();
                // Each burst returns its last piece, then crosses a sweep
                // before the next allocation. No two bursts overlap.
                spare = retire_on_return(limit, heap, std::iter::empty()).is_none().then_some(heap);
                if spare.is_some() && trim_upload(1, Some(now), now + 999, limit, true) {
                    spare = None;
                }
            }
            made
        };
        for (free, expected) in [(gib, 1), (gib - 1, 20)] {
            assert_eq!(allocations((free, 8 * gib)), expected);
            assert_eq!(allocations((8 * gib, free)), expected);
        }
    }

    #[test]
    fn ram_pressure_requires_both_headrooms_to_recover() {
        let gib = 1 << 30;
        for sample in [(gib, 8 * gib), (8 * gib, gib)] {
            assert!(ram_pressure(false, Some(sample)));
        }
        assert!(!ram_pressure(false, Some((2 * gib, 2 * gib))));
        assert!(ram_pressure(true, Some((3 * gib, 3 * gib - 1))));
        assert!(!ram_pressure(true, Some((3 * gib, 3 * gib))));
        for previous in [true, false] {
            assert_eq!(ram_pressure(previous, None), previous);
        }
        assert_eq!(upload_spares(true, None, None, 0), 0);
        assert_eq!(upload_spares(true, None, None, 1), 1);
        assert_eq!(upload_spares(false, None, Some([0, 0, 100, 76]), 1), 0);
        assert_eq!(upload_spares(false, None, Some([0, 0, 100, 75]), 1), UPLOAD_LIMIT);
        assert_eq!(upload_spares(false, None, Some([0, 0, 0, 76]), 1), UPLOAD_LIMIT);
    }

    #[test]
    fn physical_pressure_onset_retrims_the_driver_cache() {
        let gib = 1 << 30;
        assert!(retrims_on_pressure(false, true, Some((8 * gib, gib))));
        assert!(retrims_on_pressure(false, true, Some((gib, gib))));
        // Commit-only pressure, staying under pressure, or no sample: no pass.
        assert!(!retrims_on_pressure(false, true, Some((gib, 8 * gib))));
        assert!(!retrims_on_pressure(true, true, Some((8 * gib, gib))));
        assert!(!retrims_on_pressure(false, false, Some((8 * gib, gib))));
        assert!(!retrims_on_pressure(false, true, None));
    }

    #[test]
    fn ample_systems_keep_more_upload_spares_for_mip_bursts() {
        let gib = 1 << 30;
        let roomy = Some([16 * gib, 10 * gib, 32 * gib, 2 * gib]);
        assert_eq!(upload_spares(false, Some((16 * gib, 16 * gib)), roomy, UPLOAD_LIMIT), UPLOAD_AMPLE);
        assert!(UPLOAD_AMPLE > UPLOAD_LIMIT);
        // Short of RAM headroom, or a busy shared or card budget: the base reserve.
        assert_eq!(upload_spares(false, Some((16 * gib, 8 * gib - 1)), roomy, UPLOAD_LIMIT), UPLOAD_LIMIT);
        assert_eq!(upload_spares(false, None, roomy, UPLOAD_LIMIT), UPLOAD_LIMIT);
        let shared_busy = Some([16 * gib, 10 * gib, 32 * gib, 16 * gib + 1]);
        assert_eq!(upload_spares(false, Some((16 * gib, 16 * gib)), shared_busy, UPLOAD_LIMIT), UPLOAD_LIMIT);
        let card_full = Some([16 * gib, 15 * gib, 32 * gib, 2 * gib]);
        assert_eq!(upload_spares(false, Some((16 * gib, 16 * gib)), card_full, UPLOAD_LIMIT), UPLOAD_LIMIT);
        assert_eq!(upload_spares(false, Some((16 * gib, 16 * gib)), None, UPLOAD_LIMIT), UPLOAD_LIMIT);
        // An ample reserve is not pressure, and keeps up to its count.
        assert_eq!(retire_on_return(UPLOAD_AMPLE, 9, 0..UPLOAD_AMPLE - 1), None);
        assert_eq!(retire_on_return(UPLOAD_AMPLE, 9, 0..UPLOAD_AMPLE), Some(9));
    }

    #[test]
    fn only_over_budget_cards_use_the_short_spare_timeout() {
        use crate::cardmem::Figures;
        for (budget, tight) in [(7_u64 << 30, true), (16 << 30, false)] {
            let f = Figures { budget, system: budget, used: 0 };
            let normal = Some(if tight { CardTrim::Pressure(SPARE_IDLE_MS) } else { CardTrim::Surplus });
            let policy = |used| card_trim(Figures { used, ..f }, tight, false, 0);
            assert_eq!(policy(f.target() - 1), (!tight).then_some(CardTrim::Surplus));
            assert_eq!(policy(f.target()), normal);
            assert_eq!(policy(budget), normal);
            assert_eq!(policy(budget + 1), Some(CardTrim::Pressure(OVER_BUDGET_IDLE_MS)));
            assert_eq!(card_trim(Figures { budget: 0, system: 0, used: 1 }, tight, false, 0), None);
        }
    }

    #[test]
    fn twelve_gib_or_pressure_trims_the_last_cold_card_spare() {
        use crate::cardmem::Figures;
        for budget in [12_u64 << 30, 16 << 30] {
            let f = Figures { budget, system: budget, used: 0 };
            let trim = |used, level| card_trim(Figures { used, ..f }, false, false, level);
            let cold = Some(CardTrim::Pressure(SPARE_IDLE_MS));
            assert_eq!(trim(0, 0), Some(CardTrim::Surplus));
            assert_eq!(trim(0, 1), cold);
            assert_eq!(trim(f.target(), 0), if budget == 12 << 30 { cold } else { Some(CardTrim::Surplus) });
        }
    }

    #[test]
    fn a_spill_recovery_returns_the_last_empty_spare_after_one_sweep() {
        use crate::cardmem::Figures;
        // Back out of the garage: under the target, but the card recovers.
        for (budget, tight) in [(7_u64 << 30, true), (16 << 30, false)] {
            let f = Figures { budget, system: budget, used: 0 };
            for used in [0, f.target() - 1, f.target(), budget] {
                let trim = card_trim(Figures { used, ..f }, tight, true, 0);
                assert_eq!(trim, Some(CardTrim::Pressure(OVER_BUDGET_IDLE_MS)), "{used}");
            }
            // No usable budget: nothing to recover toward.
            assert_eq!(card_trim(Figures { budget: 0, system: 0, used: 1 }, tight, true, 0), None);
        }
        // The pressure sweep keeps no spare (`keep` 0): the last empty heap
        // goes one sweep after it emptied; a heap with a live piece stays.
        let mut heaps = [card_heap(SMALL_CARD_HEAP, &[(0, SMALL_CARD_HEAP)]), card_heap(SMALL_CARD_HEAP, &[(0, MOST / 2)])];
        heaps[0].as_mut().unwrap().empty_since = Some(1_000);
        let at = 1_000 + OVER_BUDGET_IDLE_MS;
        assert!(take_cold_spare(&mut heaps, Growth::Ready, at - 1, OVER_BUDGET_IDLE_MS, 0).is_none());
        let back = take_cold_spare(&mut heaps, Growth::Ready, at, OVER_BUDGET_IDLE_MS, 0).expect("the spare goes");
        assert_eq!(back.size, SMALL_CARD_HEAP);
        assert!(heaps[0].is_none() && heaps[1].is_some());
        assert!(take_cold_spare(&mut heaps, Growth::Ready, at * 10, OVER_BUDGET_IDLE_MS, 0).is_none());
        // Small card heaps are what lets them empty (VODKA v0.7.7 `7132b81`).
        assert_eq!(SMALL_CARD_HEAP, 32 << 20);
        assert_eq!(geometry_heap_size(crate::pieces::CHUNK_TIGHT, true), 8 << 20);
    }

    #[test]
    fn surplus_card_sweep_preserves_one_warm_heap_and_live_pieces() {
        let mut heaps = [card_heap(HEAP, &[(0, HEAP)]), None, card_heap(HEAP, &[(0, HEAP)]), card_heap(HEAP, &[(0, MOST)])];
        heaps[0].as_mut().unwrap().empty_since = Some(200);
        heaps[2].as_mut().unwrap().empty_since = Some(100);
        assert!(take_cold_spare(&mut heaps, Growth::Ready, 12_099, SURPLUS_IDLE_MS, 1).is_none());
        assert!(take_cold_spare(&mut heaps, Growth::Ready, 12_100, SURPLUS_IDLE_MS, 1).is_some());
        assert!(heaps[2].is_none());
        assert!(take_cold_spare(&mut heaps, Growth::Ready, 30_000, SURPLUS_IDLE_MS, 1).is_none());
        assert!(heaps[0].is_some());
        assert!(take_cold_spare(&mut heaps, Growth::Ready, 30_000, OVER_BUDGET_IDLE_MS, 0).is_some());
        assert_eq!(heaps[3].as_ref().unwrap().free_bytes, MOST);
    }

    #[test]
    fn trim_requires_a_continuously_empty_spare_and_a_pool_that_can_grow() {
        for kind in ALL_KINDS {
            assert_eq!(CARD_KINDS.contains(&kind), kind.on_card());
        }
        for idle in [SPARE_IDLE_MS, OVER_BUDGET_IDLE_MS] {
            let cold = 1_000 + idle;
            let trim = |growth, empty, since, now| trim_card_spare(growth, empty, since, now, idle);
            assert!(!trim(Growth::Ready, true, None, 20_000));
            assert!(!trim(Growth::Ready, true, Some(1_000), 999));
            assert!(!trim(Growth::Ready, true, Some(1_000), cold - 1));
            assert!(trim(Growth::Ready, true, Some(1_000), cold));
            assert!(!trim(Growth::Ready, false, Some(1_000), cold));
            assert!(!trim(Growth::Ready, true, Some(cold), cold));
            assert!(!trim(Growth::Unsupported, true, Some(1_000), cold));
            assert!(!trim(Growth::RetryAfter(cold + 1), true, Some(1_000), cold));
            assert!(trim(Growth::RetryAfter(cold), true, Some(1_000), cold));
        }
    }

    #[test]
    fn fixed_chunks_have_small_card_heaps_of_their_own() {
        assert!(Kind::CardTilesFixed.on_card() && Kind::Card.on_card());
        assert!(!Kind::Upload.on_card() && !Kind::ReadBack.on_card() && !Kind::Shared.on_card());
        assert!(matches!(Kind::CardTilesFixed.place(), crate::hostmem::Place::Card));
        assert_eq!(heap_size_of(Kind::CardTilesFixed), FIXED_TILE_HEAP);
        assert_eq!(selected_heap_size(Kind::Card, heap_size, None), heap_size());
        assert!(matches!(heap_size(), HEAP | MEDIUM_CARD_HEAP | SMALL_CARD_HEAP));
        // The fixed chunks (a structure's 64 KiB tile, the positions' pool's 1 MiB) fit,
        // several of the largest to a heap.
        assert!(FIXED_TILE_HEAP < HEAP && FIXED_TILE_HEAP.is_multiple_of(STEP));
        assert!(FIXED_TILE_HEAP >= 4 * (1 << 20));
        assert_eq!(fixed_kind(Kind::Card, crate::hostmem::Pool::RayTracing, 1 << 20), Kind::CardTilesFixed);
        assert_eq!(fixed_kind(Kind::Card, crate::hostmem::Pool::RayTracing, 64 << 10), Kind::CardTilesFixed);
        assert_eq!(fixed_kind(Kind::Card, crate::hostmem::Pool::RayTracing, 8 << 20), Kind::Card);
        assert_eq!(fixed_kind(Kind::Upload, crate::hostmem::Pool::RayTracing, 1 << 20), Kind::Upload);
    }

    #[test]
    fn geometry_tiles_use_dedicated_fixed_heap_kind() {
        use crate::hostmem::Pool::Geometry;
        use crate::pieces::{CHUNK_NORMAL, CHUNK_TIGHT};

        assert_eq!(geometry_heap_size(CHUNK_TIGHT, true), 8 << 20);
        assert_eq!(geometry_heap_size(CHUNK_NORMAL, false), 32 << 20);
        for chunk in [1 << 20, CHUNK_TIGHT, CHUNK_NORMAL] {
            let kind = fixed_kind_with(Kind::Card, Geometry, chunk, || chunk);
            assert_eq!(kind, Kind::CardGeometryTiles);
            assert!(CARD_KINDS.contains(&kind));
            assert!(matches!(kind.place(), crate::hostmem::Place::Card));
            for (tight, count) in [(true, 4), (false, 8)] {
                // Neither the general card override nor adapter sizing should
                // replace the latched geometry budget and chunk size.
                let size = selected_heap_size_with(kind, || unreachable!(), Some(HEAP), || (chunk, tight));
                assert_eq!(size, count * chunk);
                assert!(size <= MOST && size.is_multiple_of(STEP));
            }
            assert_eq!(fixed_kind_with(Kind::Upload, Geometry, chunk, || chunk), Kind::Upload);
            for size in [chunk - STEP, chunk + STEP] {
                assert_eq!(fixed_kind_with(Kind::Card, Geometry, size, || chunk), Kind::Card);
            }
        }
    }

    #[test]
    fn a_ray_tracing_slab_goes_to_a_fixed_heap() {
        assert_eq!(slab_kind(4 << 20, false, true), Some(Kind::CardTilesFixed));
        assert_eq!(slab_kind(4 << 20, false, false), Some(Kind::Card));
    }

    #[test]
    fn a_slab_of_its_own_is_committed() {
        for size in [(2 << 20) + 256, 4 << 20, 9 << 20] {
            assert_eq!(slab_kind(size, true, true), None);
            assert_eq!(slab_kind(size, true, false), Some(Kind::Card));
        }
    }

    #[test]
    fn other_pools_and_sizes_are_unchanged() {
        for size in [1 << 20, FIXED_TILE_HEAP - 256, FIXED_TILE_HEAP + 256] {
            assert_eq!(slab_kind(size, false, true), Some(Kind::Card));
        }
        assert_eq!(fixed_kind(Kind::Card, crate::hostmem::Pool::Copies, FIXED_TILE_HEAP), Kind::Card);
    }

    #[test]
    fn buffer_heap_override_preserves_placement_and_other_pools() {
        for (dedicated, system) in [(0, HEAP), (8 << 30, 64 << 20), (12 << 30, HEAP)] {
            let automatic = heap_size_for(dedicated);
            for (raw, mb) in [(" 32 ", 32), ("64", 64), ("128", 128)] {
                let card = card_heap_override(raw);
                assert_eq!(card, Some(mb << 20));
                let size = selected_heap_size(Kind::Card, || panic!("no adapter query needed"), card);
                assert_eq!(size, mb << 20);
                assert!(size >= MOST && size.is_multiple_of(STEP));
                assert_eq!(selected_heap_size(Kind::CardTilesFixed, || unreachable!(), card), FIXED_TILE_HEAP);
                for kind in [Kind::Upload, Kind::ReadBack, Kind::Shared] {
                    assert_eq!(selected_heap_size(kind, || automatic, card), system);
                }
            }
        }
        assert_eq!(card_heap_override("32"), Some(MOST));
    }

    #[test]
    #[ignore = "requires a D3D12 device and a fresh process for the global heap pool"]
    fn card_heap_places_largest_buffer_and_reuses_its_space() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: create the default device with a live output slot.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.expect("D3D12 device");
        let device = device.expect("device");
        let place = |bytes| {
            buffer(
                &device, Kind::Card, crate::hostmem::Pool::Geometry, bytes,
                D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_FLAG_NONE,
            )
        };
        let snapshot = || {
            let card = pool(Kind::Card);
            let mut heaps = card.heaps.iter().flatten();
            let h = heaps.next().expect("one card heap");
            assert!(heaps.next().is_none());
            (h.heap.clone(), h.size, h.free_bytes, h.free.clone())
        };
        let size = heap_size_of(Kind::Card);
        eprintln!("card heap {} MiB, placement {} MiB", size >> 20, MOST >> 20);
        assert!(place(MOST + 1).is_none());
        let first = place(MOST).expect("largest placed buffer");
        let occupied = snapshot();
        assert_eq!((occupied.1, occupied.2), (size, size - MOST));
        if size == MOST {
            assert!(occupied.3.is_empty());
        }
        drop(first);
        let free = snapshot();
        assert_eq!(free.2, size);
        assert_eq!(free.3, BTreeMap::from([(0, size)]));
        let second = place(MOST).expect("reuse");
        assert_eq!(snapshot(), occupied);
        drop(second);
        assert_eq!(snapshot(), free);
    }

    #[test]
    fn unsafe_or_invalid_buffer_heap_sizes_keep_automatic_sizing() {
        for raw in ["", "0", "16", "31", "33", "129", "-32", "32MB", "18446744073709551616"] {
            let card = card_heap_override(raw);
            assert_eq!(card, None);
            for dedicated in [0, 6 << 30, 12 << 30] {
                let auto = heap_size_for(dedicated);
                assert_eq!(selected_heap_size(Kind::Card, || auto, card), auto);
            }
        }
    }

    #[test]
    fn small_upload_allocations_still_trigger_proactive_refill_when_room_is_low() {
        let empty = Pool { heaps: Vec::new(), growth: Growth::Ready };
        assert!(should_prefill_upload(true, Kind::Upload, &empty));
        assert!(!should_prefill_upload(false, Kind::Upload, &empty));
        assert!(!should_prefill_upload(true, Kind::Card, &empty));
        let cooling = Pool { heaps: Vec::new(), growth: Growth::RetryAfter(100) };
        assert!(!should_prefill_upload(true, Kind::Upload, &cooling));
    }

    #[test]
    fn small_card_heap_is_32_mib_and_fits_most() {
        assert_eq!(heap_size_for(8 << 30), 32 << 20);
        assert_eq!(heap_size_for(SMALL_CARD - 1), SMALL_CARD_HEAP);
        assert_eq!(heap_size_for(SMALL_CARD), MEDIUM_CARD_HEAP);
        assert_eq!(heap_size_for(12 << 30), MEDIUM_CARD_HEAP);
        assert_eq!(heap_size_for((12 << 30) + 1), HEAP);
        assert_eq!(heap_size_for(0), HEAP);
        assert!(SMALL_CARD_HEAP >= MOST);
        assert_eq!(SMALL_CARD_HEAP % STEP, 0);
    }
}

/// The piece a placed buffer lies in, given back when the host destroys the
/// buffer: private data of the buffer, a minimal COM object (its first
/// field the table of `IUnknown`'s three methods). Its bytes are counted in
/// `pool` (`crate::hostmem`) while it is taken.
#[repr(C)]
struct Piece {
    methods: &'static Methods,
    refs: AtomicU32,
    pool: crate::hostmem::Pool,
    kind: Kind,
    heap: usize,
    at: u64,
    len: u64,
}

#[repr(C)]
struct Methods {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

static METHODS: Methods = Methods { query: Piece::query, add_ref: Piece::add_ref, release: Piece::release };

/// The key of a [`Piece`] in a buffer's private data.
const KEY: GUID = GUID::from_u128(0x8f3a_2c51_6d0b_4e7a_9c14_5b2e_71d8_a6f3);

impl Piece {
    unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        if out.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        // SAFETY: the caller's pointers; `this` is a live `Piece`.
        unsafe {
            if !iid.is_null() && *iid == IUnknown::IID {
                Piece::add_ref(this);
                *out = this;
                return windows::Win32::Foundation::S_OK;
            }
            *out = std::ptr::null_mut();
        }
        windows::Win32::Foundation::E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        unsafe { &*this.cast::<Piece>() }.refs.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        let left = unsafe { &*this.cast::<Piece>() }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            // SAFETY: the last reference: made by `Box::into_raw` in `buffer`.
            let piece = unsafe { Box::from_raw(this.cast::<Piece>()) };
            crate::hostmem::piece_back(piece.pool, piece.kind.place(), piece.len);
            give(piece.kind, piece.heap, piece.at, piece.len);
        }
        left
    }
}

/// Only structure slabs opt into this route. A scratch buffer or title
/// block of exactly the same size still belongs to the general card heaps.
/// An own slab has a single long-lived occupant, even if exactly 4 MiB.
pub(crate) fn rt_slab_kind(size: u64, own: bool) -> Option<Kind> {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let enabled = *ENABLED.get_or_init(|| {
        !std::env::var("LARP_RT_SLAB_HEAPS").is_ok_and(|v| v.trim() == "0")
    });
    slab_kind(size, own, enabled)
}

fn slab_kind(size: u64, own: bool, enabled: bool) -> Option<Kind> {
    if !enabled {
        Some(Kind::Card)
    } else if own {
        None
    } else if size == FIXED_TILE_HEAP {
        Some(fixed_kind(Kind::Card, crate::hostmem::Pool::RayTracing, size))
    } else {
        Some(Kind::Card)
    }
}

/// A buffer of `size` bytes of `kind` for `pool`, placed in a heap of ours,
/// starting in `state` with `flags`; `None` where it is too large for one
/// or no heap can be made (the caller makes a committed one, as before).
/// Its bytes are not zeroed.
#[track_caller]
pub(crate) fn buffer(
    device: &ID3D12Device,
    kind: Kind,
    pool: crate::hostmem::Pool,
    size: u64,
    state: D3D12_RESOURCE_STATES,
    flags: D3D12_RESOURCE_FLAGS,
) -> Option<ID3D12Resource> {
    let len = size.max(1).next_multiple_of(STEP);
    if len > MOST {
        return None;
    }
    let (heap, number, at) = take(device, kind, len)?;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a heap of ours and a piece of it nothing else lies in.
    let placed = unsafe { device.CreatePlacedResource(&heap, at, &desc, state, None, &mut made) };
    let Some(buffer) = placed.as_ref().ok().and(made) else {
        put_back(kind, number, at, len);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                error = ?placed.err(),
                size,
                kind = kind as usize,
                "a buffer could not be placed in a heap of ours: committed instead (said once)"
            );
        });
        return None;
    };
    let piece = Box::into_raw(Box::new(Piece {
        methods: &METHODS,
        refs: AtomicU32::new(1),
        pool,
        kind,
        heap: number,
        at,
        len,
    }));
    // SAFETY: a COM object of ours, its first field its method table; the
    // `IUnknown` made here owns the reference it was made with.
    let unknown = unsafe { IUnknown::from_raw(piece.cast()) };
    // Piece::release unconditionally reverses both charges, even if the
    // driver refuses the private data and we immediately undo the placement.
    crate::hostmem::piece(pool, kind.place(), len);
    PLACED.0.fetch_add(1, Ordering::Relaxed);
    // SAFETY: a plain call on a live buffer; the host takes a reference of
    // its own, and releases it when it destroys the buffer.
    if unsafe { buffer.SetPrivateDataInterface(&KEY, &unknown) }.is_err() {
        // PR #219: destroy the unpublished buffer before releasing the
        // piece for reuse. The caller can now use its committed fallback.
        drop(buffer);
        drop(unknown);
        return None;
    }
    Some(buffer)
}

/// A heap range charged to its pool until dropped. A sparse resource keeps it until
/// its tiles are unmapped. A list's indirect budget instead owns it alongside a
/// placed buffer and drops the buffer first. In either case the range must outlive
/// every submission that can reach it.
/// A piece that was one buffer's is another's only in a later submission: D3D12 needs no
/// aliasing barrier there ("the synchronization definition of ExecuteCommandLists is equivalent
/// to an aliasing barrier", `CreatePlacedResource`), and a buffer needs no initialization.
pub(crate) struct Tiles {
    heap: ID3D12Heap,
    number: usize,
    at: u64,
    len: u64,
    kind: Kind,
    pool: crate::hostmem::Pool,
}

// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Tiles {}
// SAFETY: as above.
unsafe impl Sync for Tiles {}

impl Tiles {
    /// The heap it lies in.
    pub(crate) fn heap(&self) -> &ID3D12Heap {
        &self.heap
    }

    /// Its offset in the heap, in bytes (on 64 KiB, a tile's size).
    pub(crate) fn at(&self) -> u64 {
        self.at
    }
}

impl Drop for Tiles {
    fn drop(&mut self) {
        crate::hostmem::piece_back(self.pool, self.kind.place(), self.len);
        put_back(self.kind, self.number, self.at, self.len);
    }
}

/// A piece of `len` bytes (whole 64 KiB tiles, at most the largest piece a buffer is cut from)
/// of a heap of `kind` for `pool`, with no buffer in it; `None` where it is larger or no heap
/// has room and none can be made.
pub(crate) fn tiles(device: &ID3D12Device, kind: Kind, pool: crate::hostmem::Pool, len: u64) -> Option<Tiles> {
    if len == 0 || !len.is_multiple_of(STEP) || len > MOST {
        return None;
    }
    let kind = fixed_kind(kind, pool, len);
    let (heap, number, at) = take(device, kind, len)?;
    crate::hostmem::piece(pool, kind.place(), len);
    Some(Tiles { heap, number, at, len, kind, pool })
}

/// The kind a chunk of `len` bytes for `pool` asked of `kind` is taken from: the card's
/// chunks of ray tracing (the structures' and positions' pool's, `crate::sparse`, which never
/// move) go to heaps of their own of [`FIXED_TILE_HEAP`] (LarpCity #5692, `15e0c686`).
/// Streamed geometry has a separate pool for its larger chunks.
fn fixed_kind(kind: Kind, pool: crate::hostmem::Pool, len: u64) -> Kind {
    fixed_kind_with(kind, pool, len, crate::pieces::chunk_size)
}

fn fixed_kind_with(kind: Kind, pool: crate::hostmem::Pool, len: u64, geometry_chunk: impl FnOnce() -> u64) -> Kind {
    match kind {
        Kind::Card if matches!(pool, crate::hostmem::Pool::RayTracing) && len <= FIXED_TILE_HEAP => {
            Kind::CardTilesFixed
        }
        Kind::Card if matches!(pool, crate::hostmem::Pool::Geometry) && len == geometry_chunk() => {
            Kind::CardGeometryTiles
        }
        kind => kind,
    }
}

/// For the line of `crate::made`: buffers placed and given back since the
/// start, pieces lost, heaps held, heaps released since the start.
pub(crate) fn counts() -> [u64; 5] {
    let heaps = POOLS.iter().map(|CacheLine(p)| {
        p.lock().unwrap_or_else(|e| e.into_inner()).heaps.iter().flatten().count() as u64
    }).sum();
    [
        PLACED.0.load(Ordering::Relaxed),
        GIVEN.0.load(Ordering::Relaxed),
        0, // Legacy lost-piece count. Failed attachments now return the piece.
        heaps,
        RELEASED.0.load(Ordering::Relaxed),
    ]
}
