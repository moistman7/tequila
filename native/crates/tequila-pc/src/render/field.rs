//! A stretch of the card's addresses that is dealt out in pieces, with memory behind those that are used ([`Field`]): the structures rays
//! are traced through, and what is kept beside them.
//!
//! A buffer takes addresses only. Memory of the card comes behind it by the block, each with a heap of its own, when a piece lies there, and
//! goes again some seconds after the last piece did. So the span can be as long as anybody ever wants, and a program that reads past a piece
//! reads nothing or something else of the same buffer, but never an address that is nobody's. Pieces are dealt out from the front, where
//! there is memory already if they fit, so what is used stays together and the blocks behind it run empty.
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::w;

use super::card;
use super::mapper::{Mapper, Row};
use super::space::buffer_desc;
use crate::d3d::err;

const TILE: u64 = 64 << 10;
/// What has memory or has none: a heap. (Small, as pieces scatter: one keeps all of its block. A heap only the card sees takes 0.2 ms.)
const BLOCK: u64 = 2 << 20;
const TILES: u32 = (BLOCK / TILE) as u32;
/// Pieces begin on multiples of this, as structures have to.
pub(super) const ALIGN: u64 = 256;
/// Frames after which no list uses what was given back any more.
pub(super) const FRAMES: u64 = 6;
/// Frames a block keeps its memory with nothing in it, if that is not too long ([`card::is_done_with`]). (Whoever drives through a town comes for it
/// again at once.)
const KEPT: u64 = 300;
/// Blocks that lose their memory in a frame, and heaps that go, at the most: 16 MiB, or about 1 GiB a second. Leaving a district empties hundreds at
/// once, and to unmap and release them all in one frame is a hitch. When the card's memory is short ([`card::short`]) there is no limit.
const TRIMMED: usize = 8;

/// See the module. Places are counted from its beginning.
pub(super) struct Field {
    device: ID3D12Device,
    mapper: Arc<Mapper>,
    resource: ID3D12Resource,
    pub(super) va: u64,
    books: Mutex<Books>,
}

#[derive(Default)]
struct Block {
    heap: Option<ID3D12Heap>,
    /// How many pieces with memory lie in it, wholly or in part.
    pieces: u32,
    /// The frame it last ran empty in.
    emptied: u64,
}

/// What of a piece is given back.
#[derive(Clone, Copy, PartialEq)]
struct Of {
    addresses: bool,
    memory: bool,
}

struct Books {
    /// Addresses nobody has: where they begin and how many.
    free: BTreeMap<u64, u64>,
    /// Given back in which frame: where, how much, and what of it.
    leaving: VecDeque<(u64, u64, u64, Of)>,
    blocks: Box<[Block]>,
    /// Blocks whose last piece went, in which frame and when.
    empty: VecDeque<(u64, u32, Instant)>,
    /// Memory nothing leads to any more once the mapper has come so far.
    gone: VecDeque<(u64, ID3D12Heap)>,
    /// Bytes of addresses dealt out, and blocks with memory.
    taken: u64,
    backed: u64,
}

// SAFETY: D3D12 objects are free-threaded; the rest is a mutex.
unsafe impl Send for Field {}
// SAFETY: as above.
unsafe impl Sync for Field {}

impl Drop for Field {
    fn drop(&mut self) {
        self.mapper.settle();
    }
}

/// The blocks some bytes lie in.
fn blocks_of(at: u64, bytes: u64) -> std::ops::Range<usize> {
    (at / BLOCK) as usize..((at + bytes.max(1) - 1) / BLOCK) as usize + 1
}

fn atomic_heaps() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| super::dlss_inputs::says("LARP_PC_RT_ATOMIC_HEAPS"))
}

/// Start returning empty heaps before the card's emergency trim (768 MiB).
/// The budget includes the player's software limit. A missing budget is not pressure.
fn tight(memory: Option<[u64; 2]>) -> bool {
    memory.is_some_and(|[used, room]| room != 0 && room.saturating_sub(used) < 1536 << 20)
}

pub(super) fn pressure_trim() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| super::dlss_inputs::says("LARP_PC_FIELD_PRESSURE_TRIM")) && tight(card::memory_used())
}

/// A failed request owns no pieces, so none can register an empty block when
/// they leave. Keep all new heaps private until the last creation succeeds.
/// On error Rust drops those never mapped, without involving the GPU fence.
fn supply<B, H, E>(
    blocks: &mut [B],
    atomic: bool,
    present: impl Fn(&B) -> bool,
    mut create: impl FnMut(usize) -> Result<H, E>,
    mut publish: impl FnMut(usize, &mut B, H),
) -> Result<(), E> {
    let mut pending = Vec::new();
    for (i, block) in blocks.iter_mut().enumerate() {
        if present(block) {
            continue;
        }
        let heap = create(i)?;
        if atomic {
            pending.push((i, heap));
        } else {
            publish(i, block, heap);
        }
    }
    for (i, heap) in pending {
        publish(i, &mut blocks[i], heap);
    }
    Ok(())
}

impl Books {
    /// Addresses for a piece: the first place that is long enough and has memory already, else the first one.
    fn addresses(&mut self, bytes: u64) -> Option<u64> {
        let fits = |(_, len): &(&u64, &u64)| **len >= bytes;
        let ready = |(at, _): &(&u64, &u64)| self.blocks.get(blocks_of(**at, bytes)).is_some_and(|b| b.iter().all(|b| b.heap.is_some()));
        // (Some thousands at the most, and few are taken in a frame.)
        let mut first = None;
        let found = self.free.iter().filter(fits).inspect(|&place| _ = first.get_or_insert(place)).find(ready);
        let (&at, &len) = found.or(first)?;
        self.free.remove(&at);
        if len > bytes {
            self.free.insert(at + bytes, len - bytes);
        }
        self.taken += bytes;
        Some(at)
    }

    fn join(&mut self, at: u64, bytes: u64) {
        self.taken -= bytes;
        let (mut at, mut len) = (at, bytes);
        if let Some((&before, &its)) = self.free.range(..at).next_back()
            && before + its == at
        {
            self.free.remove(&before);
            (at, len) = (before, its + len);
        }
        if let Some(its) = self.free.remove(&(at + len)) {
            len += its;
        }
        self.free.insert(at, len);
    }
}

impl Field {
    /// `span` bytes of addresses, of which the last tile is never dealt out. `structures`: rays are traced through what lies in it. Memory is
    /// put behind it through `mapper`, for which queues that run lists wait.
    pub(super) fn new(device: &ID3D12Device, mapper: &Arc<Mapper>, span: u64, structures: bool) -> Result<Field, String> {
        let desc = buffer_desc(span, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        let state = if structures { D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE } else { D3D12_RESOURCE_STATE_COMMON };
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: plain creations and a query.
        unsafe {
            device.CreateReservedResource(&desc, state, None, &mut resource).map_err(err("a field's addresses"))?;
            let resource = resource.ok_or("no addresses for a field")?;
            // (For whoever looks at a capture.)
            let _ = resource.SetName(if structures { w!("structures for rays") } else { w!("beside the structures") });
            let books = Books {
                free: BTreeMap::from([(0, span - TILE)]),
                leaving: VecDeque::new(),
                blocks: (0..span.div_ceil(BLOCK)).map(|_| Block::default()).collect(),
                empty: VecDeque::new(),
                gone: VecDeque::new(),
                taken: 0,
                backed: 0,
            };
            Ok(Field { device: device.clone(), mapper: mapper.clone(), va: resource.GetGPUVirtualAddress(), resource, books: Mutex::new(books) })
        }
    }

    fn lock(&self) -> MutexGuard<'_, Books> {
        self.books.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn whole(bytes: u64) -> u64 {
        bytes.max(1).next_multiple_of(ALIGN)
    }

    /// A piece of the addresses, without memory. `None`: there is none that long.
    pub(super) fn take_bare(&self, bytes: u64) -> Option<u64> {
        self.lock().addresses(Self::whole(bytes))
    }

    /// A piece with memory behind it.
    pub(super) fn take(&self, bytes: u64) -> Result<u64, String> {
        let bytes = Self::whole(bytes);
        let mut b = self.lock();
        let at = b.addresses(bytes).ok_or("a field has no piece that long")?;
        self.put_memory(&mut b, at, bytes).inspect_err(|_| b.join(at, bytes))?;
        Ok(at)
    }

    /// Memory stands behind these bytes until it is given back ([`Self::leave_memory`], once for each time).
    pub(super) fn back(&self, at: u64, bytes: u64) -> Result<(), String> {
        self.put_memory(&mut self.lock(), at, bytes)
    }

    fn put_memory(&self, b: &mut Books, at: u64, bytes: u64) -> Result<(), String> {
        let blocks = blocks_of(at, bytes);
        if blocks.end > b.blocks.len() {
            return Err("past the end of a field".into());
        }
        let create = |_: usize| -> Result<ID3D12Heap, String> {
            let desc = D3D12_HEAP_DESC {
                SizeInBytes: BLOCK,
                Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS | D3D12_HEAP_FLAG_CREATE_NOT_ZEROED,
                ..Default::default()
            };
            let mut heap: Option<ID3D12Heap> = None;
            // SAFETY: a plain creation.
            card::again(|| unsafe { self.device.CreateHeap(&desc, &mut heap) }, super::files_card::empties).map_err(err("a field's memory"))?;
            let heap = heap.ok_or("no memory for a field")?;
            card::stays(&self.device, &heap, true);
            Ok(heap)
        };
        let atomic = blocks.len() > 1 && atomic_heaps();
        let backed = &mut b.backed;
        let result = supply(&mut b.blocks[blocks.clone()], atomic, |block| block.heap.is_some(), create, |i, block, heap| {
            self.map(blocks.start + i, Some(&heap));
            block.heap = Some(heap);
            *backed += 1;
        });
        if let Err(why) = result {
            // Even in the incremental A/B path, don't strand heaps that were
            // published before failure. No piece count has been incremented yet.
            if !atomic && blocks.len() > 1 {
                for n in blocks {
                    if b.blocks[n].pieces == 0 && let Some(heap) = b.blocks[n].heap.take() {
                        self.map(n, None);
                        b.backed -= 1;
                        b.gone.push_back((self.mapper.sent(), heap));
                    }
                }
            }
            return Err(why);
        }
        blocks.for_each(|n| b.blocks[n].pieces += 1);
        Ok(())
    }

    /// Puts a heap behind a block, or nothing: then it reads as noughts, and what is written there is lost.
    fn map(&self, block: usize, heap: Option<&ID3D12Heap>) {
        self.mapper.map(&self.resource, heap, &[Row { to: block as u32 * TILES, from: 0, tiles: TILES }]);
    }

    /// Nobody asks for a piece any more; it is dealt out again when no list of this frame's (`now`) can use it.
    pub(super) fn leave(&self, at: u64, bytes: u64, now: u64) {
        self.lock().leaving.push_back((now, at, Self::whole(bytes), Of { addresses: true, memory: true }));
    }

    /// The same of a piece without memory ([`Self::take_bare`]).
    pub(super) fn leave_bare(&self, at: u64, bytes: u64, now: u64) {
        self.lock().leaving.push_back((now, at, Self::whole(bytes), Of { addresses: true, memory: false }));
    }

    /// The same of the memory alone ([`Self::back`]).
    pub(super) fn leave_memory(&self, at: u64, bytes: u64, now: u64) {
        self.lock().leaving.push_back((now, at, bytes, Of { addresses: false, memory: true }));
    }

    #[cfg(test)]
    fn frame(&self, now: u64) {
        self.collect(now, pressure_trim);
    }

    /// A frame ended. `pressure`: memory nobody uses goes back at once; it is only asked if there is some.
    pub(super) fn collect(&self, now: u64, pressure: impl FnOnce() -> bool) {
        let most = if super::rays::cpu_opt2() && !card::short() { TRIMMED } else { usize::MAX };
        self.sweep(now, most, pressure);
    }

    fn sweep(&self, now: u64, most: usize, pressure: impl FnOnce() -> bool) {
        let mut b = self.lock();
        while let Some((_, at, bytes, of)) = b.leaving.pop_front_if(|(since, ..)| *since + FRAMES <= now) {
            if of.memory {
                for n in blocks_of(at, bytes) {
                    b.blocks[n].pieces -= 1;
                    if b.blocks[n].pieces == 0 {
                        b.blocks[n].emptied = now;
                        b.empty.push_back((now, n as u32, Instant::now()));
                    }
                }
            }
            if of.addresses {
                b.join(at, bytes);
            }
        }
        // Only shorten the empty cache's grace. Never shorten the lists' lifetime above,
        // or release a heap before the mapper has finished unmapping it below.
        let trim = !b.empty.is_empty()
            && (card::short() || {
                // (That asks Windows. Recorders that need a piece do not wait for its answer.)
                drop(b);
                let tight = pressure();
                b = self.lock();
                tight
            });
        let mut freed = Vec::new();
        while freed.len() < most
            && let Some((since, n, _)) = b.empty.pop_front_if(|&mut (since, _, at)| trim || since + KEPT <= now || card::is_done_with(at))
        {
            // (Used again since: if it ran empty again, that is written down behind this one.)
            let again = !trim && b.blocks[n as usize].emptied > since;
            if b.blocks[n as usize].pieces == 0
                && !again
                && let Some(heap) = b.blocks[n as usize].heap.take()
            {
                self.map(n as usize, None);
                b.backed -= 1;
                freed.push(heap);
            }
        }
        if !freed.is_empty() {
            let sent = self.mapper.sent();
            b.gone.extend(freed.drain(..).map(|h| (sent, h)));
        }
        if !b.gone.is_empty() {
            let done = self.mapper.done();
            while freed.len() < most
                && let Some((_, heap)) = b.gone.pop_front_if(|(sent, _)| *sent <= done)
            {
                freed.push(heap);
            }
        }
        drop(b);
        drop(freed);
    }

    /// Bytes dealt out, and bytes of memory.
    pub(super) fn bytes(&self) -> (u64, u64) {
        let b = self.lock();
        (b.taken, b.backed * BLOCK)
    }

    /// The buffer itself, for copies.
    pub(super) fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    /// Where the last piece that anybody has ends.
    pub(super) fn end(&self) -> u64 {
        self.lock().free.last_key_value().map_or(0, |(&at, _)| at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::testgpu::Gpu;

    #[test]
    fn trim_only_when_the_budget_is_known_and_tight() {
        for room in [8 << 30, 12 << 30, 16 << 30] {
            assert!(!tight(Some([room - (1536 << 20), room])));
            assert!(tight(Some([room - (1536 << 20) + 1, room])));
            assert!(tight(Some([room + 1, room])));
        }
        assert!(!tight(None) && !tight(Some([1, 0])));
    }

    #[test]
    fn pressure_trims_empty_blocks_after_the_last_user_and_waits_for_unmapping() {
        let Some(gpu) = Gpu::get() else { return };
        let mapper = Mapper::new(&gpu.device).unwrap();
        let f = Field::new(&gpu.device, &mapper, 4 * BLOCK, false).unwrap();
        let at = f.take(2 * BLOCK).unwrap();
        f.back(at + BLOCK, ALIGN).unwrap();
        f.leave(at, 2 * BLOCK, 0);
        f.collect(FRAMES - 1, || true);
        assert_eq!(f.bytes(), (2 * BLOCK, 2 * BLOCK));
        f.collect(FRAMES, || false);
        assert_eq!(f.bytes(), (0, 2 * BLOCK));
        f.collect(FRAMES + 1, || true);
        assert_eq!(f.bytes(), (0, BLOCK), "the second block still has a user");
        assert_eq!(f.lock().gone.len(), 1);
        mapper.settle();
        f.collect(FRAMES + 2, || true);
        assert!(f.lock().gone.is_empty());
        f.leave_memory(at + BLOCK, ALIGN, FRAMES + 2);
        f.collect(2 * FRAMES + 2, || true);
        assert_eq!(f.bytes(), (0, 0));
    }

    /// What a district left behind goes over some frames, all of it, oldest first; and at once when memory is short.
    #[test]
    fn a_burst_of_empty_blocks_is_trimmed_over_several_frames_and_completely() {
        let Some(gpu) = Gpu::get() else { return };
        let blocks = 3 * TRIMMED as u64 + 1;
        for most in [TRIMMED, usize::MAX] {
            let mapper = Mapper::new(&gpu.device).unwrap();
            let f = Field::new(&gpu.device, &mapper, (blocks + 1) * BLOCK, false).unwrap();
            let at = f.take(blocks * BLOCK).unwrap();
            f.leave(at, blocks * BLOCK, 0);
            f.sweep(FRAMES - 1, most, || true);
            assert_eq!(f.bytes(), (blocks * BLOCK, blocks * BLOCK), "lists may still use it");
            let mut left = blocks;
            for frame in 0..blocks.div_ceil(TRIMMED as u64) {
                // (The rest does not depend on pressure lasting: its time comes as before.)
                f.sweep(FRAMES + frame, most, || true);
                left = left.saturating_sub(most as u64);
                assert_eq!(f.bytes(), (0, left * BLOCK));
                assert!(f.lock().blocks[..(blocks - left) as usize].iter().all(|b| b.heap.is_none()), "oldest first");
                mapper.settle();
            }
            f.sweep(FRAMES + blocks, most, || true);
            assert_eq!((f.bytes(), f.lock().gone.len()), ((0, 0), 0));
            // Blocks that wait their turn serve again as they are.
            let again = f.take(blocks * BLOCK).unwrap();
            f.leave(again, blocks * BLOCK, 100);
            f.sweep(100 + FRAMES, TRIMMED, || true);
            let last = f.take_bare(blocks * BLOCK).unwrap();
            f.back(last + (blocks - 1) * BLOCK, ALIGN).unwrap();
            for frame in 1..blocks {
                f.sweep(100 + FRAMES + frame, TRIMMED, || true);
                mapper.settle();
            }
            assert_eq!(f.bytes().1, BLOCK, "the one in use");
            gpu.write_buffer(f.resource(), last + (blocks - 1) * BLOCK, &[3; 16]);
            assert_eq!(gpu.read_buffer(f.resource(), last + (blocks - 1) * BLOCK, 16), [3; 16]);
        }
        assert_eq!(gpu.complaints(), Vec::<String>::new());
    }

    #[test]
    fn failed_field_allocations_publish_nothing_and_keep_all_prior_heaps() {
        use std::cell::Cell;
        struct Heap<'a>(&'a Cell<usize>);
        impl Drop for Heap<'_> {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }
        for (fail, released) in [(0, 0), (2, 1), (4, 2)] {
            let drops = Cell::new(0);
            let mut slots = [false, true, false, true, false];
            let mut calls = 0;
            let result = supply(
                &mut slots,
                true,
                |&exists| exists,
                |i| if i == fail { Err(i) } else { Ok(Heap(&drops)) },
                |_, exists, _| {
                    calls += 1;
                    *exists = true;
                },
            );
            assert_eq!(result, Err(fail));
            assert_eq!(calls, 0);
            assert_eq!(slots, [false, true, false, true, false]);
            assert_eq!(drops.get(), released);
        }
    }

    #[test]
    fn field_heap_publish_order_and_holes_match_after_a_retry() {
        for atomic in [false, true] {
            let mut blocks = [None, Some(40), None, Some(50), None];
            let mut calls = Vec::new();
            for _ in 0..2 {
                supply(&mut blocks, atomic, Option::is_some, |i| Ok::<_, ()>(i), |i, b, h| {
                    *b = Some(h);
                    calls.push(i);
                }).unwrap();
            }
            assert_eq!(calls, [0, 2, 4]);
            assert_eq!(blocks, [Some(0), Some(40), Some(2), Some(50), Some(4)]);
        }
    }

    #[test]
    fn pieces_have_memory_and_are_dealt_out_again_later() {
        let Some(gpu) = Gpu::get() else { return };
        let f = Field::new(&gpu.device, &Mapper::new(&gpu.device).unwrap(), 64 << 20, false).expect("a field");
        let a = f.take(100).unwrap();
        let b = f.take(TILE).unwrap();
        let c = f.take(BLOCK + 5).unwrap();
        assert_eq!((a, b, c), (0, 256, 256 + TILE), "one behind the other");
        assert_eq!(f.bytes(), (256 + TILE + BLOCK + 256, 2 * BLOCK));
        assert_eq!(f.end(), 256 + TILE + BLOCK + 256);
        // (So big a piece begins in the first block and ends in the second.)
        gpu.write_buffer(f.resource(), c + BLOCK - 8, &[1, 2, 3, 4, 5, 6, 7, 8]);
        gpu.write_buffer(f.resource(), b, &[9; 4]);
        assert_eq!(gpu.read_buffer(f.resource(), c + BLOCK - 8, 8), [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(gpu.read_buffer(f.resource(), b, 4), [9; 4]);
        // What is given back stays as it is for the lists of some frames, and joins its neighbours then.
        f.leave(b, TILE, 10);
        f.leave(a, 100, 10);
        f.frame(9 + FRAMES);
        assert_eq!(f.take(8).unwrap(), 512 + TILE + BLOCK);
        f.frame(10 + FRAMES);
        assert_eq!(f.take(256 + TILE).unwrap(), 0);
        // The last tile is nobody's, and what does not fit is refused.
        assert!(f.take(64 << 20).is_err());
        let rest = f.take_bare((31 << 20) - 3 * TILE).expect("addresses alone");
        assert_eq!(f.bytes().1, 2 * BLOCK, "no memory for them yet");
        f.back(rest + (20 << 20), 4096).unwrap();
        gpu.write_buffer(f.resource(), rest + (20 << 20), &[7; 16]);
        assert_eq!(gpu.read_buffer(f.resource(), rest + (20 << 20), 16), [7; 16]);
        let said = gpu.complaints();
        assert!(said.is_empty(), "{said:?}");
    }

    #[test]
    fn memory_goes_some_time_after_the_last_piece() {
        let Some(gpu) = Gpu::get() else { return };
        let f = Field::new(&gpu.device, &Mapper::new(&gpu.device).unwrap(), 64 << 20, false).expect("a field");
        let [low, high, last] = [BLOCK - 256, BLOCK, BLOCK / 2].map(|bytes| f.take(bytes).unwrap());
        assert_eq!((low, high, last, f.bytes().1), (0, BLOCK - 256, 2 * BLOCK - 256, 3 * BLOCK));
        gpu.write_buffer(f.resource(), high + 1024, &[5; 8]);
        f.leave(high, BLOCK, 100);
        f.frame(100 + FRAMES);
        // A smaller one fits in its place, where there is memory, so the first two blocks stay in use and the third does by the last piece.
        let small = f.take(4096).unwrap();
        assert_eq!(small, high);
        f.leave(last, BLOCK / 2, 101);
        f.frame(101 + FRAMES);
        f.frame(100 + FRAMES + KEPT);
        assert_eq!(f.bytes().1, 3 * BLOCK, "a moment too early");
        f.frame(101 + FRAMES + KEPT);
        assert_eq!(f.bytes(), (BLOCK - 256 + 4096, 2 * BLOCK));
        assert_eq!(gpu.read_buffer(f.resource(), 2 * BLOCK + 64, 4), [0; 4], "nothing is behind it");
        f.frame(102 + FRAMES + KEPT);
        assert!(f.lock().gone.is_empty(), "the heap is gone when the queue has come by");
        // What lies there next has memory again. A block that was used in between is not taken for empty since the first time.
        let again = f.take(2 * BLOCK).unwrap();
        gpu.write_buffer(f.resource(), again + BLOCK, &[6; 8]);
        assert_eq!(gpu.read_buffer(f.resource(), again + BLOCK, 8), [6; 8]);
        f.leave(again, 2 * BLOCK, 1000);
        f.frame(1000 + FRAMES);
        let third = f.take(2 * BLOCK).unwrap();
        assert_eq!(third, again);
        f.leave(third, 2 * BLOCK, 1200);
        f.frame(1200 + FRAMES);
        f.frame(1000 + FRAMES + KEPT);
        assert!(f.bytes().1 > 2 * BLOCK);
        f.frame(1200 + FRAMES + KEPT);
        assert_eq!(f.bytes(), (BLOCK - 256 + 4096, 2 * BLOCK));
        // Addresses alone, with memory for a part of them.
        let bare = f.take_bare(20 << 20).unwrap();
        f.back(bare + BLOCK, 100).unwrap();
        f.back(bare + BLOCK + 512, 100).unwrap();
        let with = f.bytes().1;
        f.leave_memory(bare + BLOCK, 100, 2000);
        f.frame(2000 + FRAMES);
        f.frame(2000 + FRAMES + KEPT);
        assert_eq!(f.bytes().1, with, "the other one is still there");
        f.leave_memory(bare + BLOCK + 512, 100, 2500);
        f.leave_bare(bare, 20 << 20, 2500);
        f.frame(2500 + FRAMES);
        f.frame(2500 + FRAMES + KEPT);
        assert_eq!(f.bytes(), (BLOCK - 256 + 4096, 2 * BLOCK));
        let said = gpu.complaints();
        assert!(said.is_empty(), "{said:?}");
    }
}
