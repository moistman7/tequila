//! Structures of instances that programs pick out of the view heap by a number (`docs/PC_RENDER.md`, "Structures").
//!
//! Most programs that trace rays have their structure in a table, and the recorder binds it as a root view. The five that trace the shadows of lamps
//! have two ways: a lamp's record can name the slot of a view, and only where it names none do they take the one in the table. Such a slot needs a real
//! view of the structure, and beside it, in the list of shifts, the mark by which the programs know one ([`MARK`]). To a slot without the mark they
//! trace nothing, so everything there is lit.
//!
//! The engine writes a view's record before or after the structure is built, and gives the structure's memory back while the record still stands. A
//! view of memory without a finished structure can stop the card for good. So a slot is shown only from the build on, and no longer than the memory is
//! sure to be there. ([`super::field::FRAMES`]. Lists that were recorded before still read it for some frames.)
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering::Acquire, Ordering::Release};
use std::sync::{Mutex, MutexGuard};

/// What the list of shifts says of a slot with a structure (`SHIFT_STRUCTURE` of `shaders/replace/trace_shadow_rays.hlsli`).
pub(super) const MARK: u32 = 0x80;

/// Frames for which a structure that was given back is still shown: one less than its memory stays.
const SHOWN: u64 = super::field::FRAMES - 1;

/// `LARP_PC_HEAP_STRUCTURES=0`: such slots show nothing.
pub(super) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| super::dlss_inputs::says("LARP_PC_HEAP_STRUCTURES"))
}

/// What becomes of a structure of instances at an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    Built(u64),
    /// Its memory was given back.
    Left(u64),
    /// Something else is built there.
    Replaced(u64),
}

#[derive(Default)]
struct Books {
    /// Where structures are built now.
    built: HashSet<u64>,
    /// Which address each slot's record names, and the other way round.
    named: HashMap<u32, u64>,
    slots: HashMap<u64, Vec<u32>>,
    /// Those given back, and in which frame.
    left: VecDeque<(u64, u64)>,
}

/// See the module. Whoever writes a slot's view holds `Places::making` of it, before the lock in here.
pub(super) struct Scenes {
    books: Mutex<Books>,
    /// A bit for each slot in `Books::named`: every other view that is written asks this, and takes no lock.
    any: Box<[AtomicU64]>,
    /// Slots that got a view, since the start.
    pub(super) shown: AtomicU64,
}

impl Scenes {
    pub(super) fn new(slots: u32) -> Self {
        Self { books: Mutex::default(), any: (0..slots.div_ceil(64)).map(|_| AtomicU64::new(0)).collect(), shown: AtomicU64::new(0) }
    }

    fn books(&self) -> MutexGuard<'_, Books> {
        self.books.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A slot's record names the structure at `at`: whether one is built there, so that the slot can show it.
    pub(super) fn names(&self, slot: u32, at: u64) -> bool {
        let mut b = self.books();
        if b.named.get(&slot) != Some(&at) {
            b.forget(slot);
            b.named.insert(slot, at);
            self.any[slot as usize / 64].fetch_or(1 << (slot % 64), Release);
            b.slots.entry(at).or_default().push(slot);
        }
        b.built.contains(&at)
    }

    /// A slot that named one has another record now.
    #[inline]
    pub(super) fn forget(&self, slot: u32) {
        let (any, bit) = (&self.any[slot as usize / 64], 1 << (slot % 64));
        if any.load(Acquire) & bit != 0 {
            any.fetch_and(!bit, Release);
            self.books().forget(slot);
        }
    }

    /// What to write anew now that `change` came about: these slots.
    pub(super) fn after(&self, change: Change, frame: u64) -> Vec<u32> {
        let mut b = self.books();
        match change {
            Change::Built(at) if b.built.insert(at) => b.slots.get(&at).cloned().unwrap_or_default(),
            Change::Replaced(at) if b.built.remove(&at) => b.slots.get(&at).cloned().unwrap_or_default(),
            Change::Built(_) | Change::Replaced(_) => Vec::new(),
            Change::Left(at) => {
                if b.built.remove(&at) {
                    b.left.push_back((frame, at));
                }
                Vec::new()
            }
        }
    }

    /// The slots whose structure is about to lose its memory.
    pub(super) fn over(&self, frame: u64) -> Vec<u32> {
        let mut b = self.books();
        let mut all = Vec::new();
        while b.left.front().is_some_and(|(since, _)| since + SHOWN <= frame) {
            // (The engine deals the same places out again: another may be built there by now, or have come and gone since.)
            if let Some((_, at)) = b.left.pop_front()
                && !b.built.contains(&at)
                && !b.left.iter().any(|(_, later)| *later == at)
                && let Some(slots) = b.slots.get(&at)
            {
                all.extend_from_slice(slots);
            }
        }
        all
    }

    /// The address the slot's record names, and whether a structure is built there.
    pub(super) fn of(&self, slot: u32) -> Option<(u64, bool)> {
        let b = self.books();
        let at = *b.named.get(&slot)?;
        Some((at, b.built.contains(&at)))
    }

    /// How many slots name one, and how many structures there are.
    pub(super) fn counts(&self) -> [usize; 2] {
        let b = self.books();
        [b.named.len(), b.built.len()]
    }
}

impl Books {
    fn forget(&mut self, slot: u32) {
        let Some(at) = self.named.remove(&slot) else { return };
        if let Some(slots) = self.slots.get_mut(&at) {
            slots.retain(|s| *s != slot);
            if slots.is_empty() {
                self.slots.remove(&at);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slot_shows_a_structure_whichever_comes_first() {
        let s = Scenes::new(64);
        assert!(!s.names(7, 0x1000), "nothing is built there yet");
        assert_eq!(s.after(Change::Built(0x1000), 1), [7]);
        assert!(s.after(Change::Built(0x1000), 2).is_empty(), "built anew in place: the slot shows it already");
        assert!(s.names(8, 0x1000), "built before the record");
        assert_eq!((s.of(7), s.of(9)), (Some((0x1000, true)), None));
    }

    #[test]
    fn a_slot_shows_it_until_shortly_before_its_memory_goes() {
        let s = Scenes::new(64);
        s.names(7, 0x1000);
        s.after(Change::Built(0x1000), 1);
        s.after(Change::Left(0x1000), 10);
        assert_eq!(s.of(7), Some((0x1000, false)));
        assert!((10..10 + SHOWN).all(|frame| s.over(frame).is_empty()));
        assert_eq!(s.over(10 + SHOWN), [7]);
        assert!(SHOWN < super::super::field::FRAMES);
        // The engine builds there again: the same record shows it again.
        assert_eq!(s.after(Change::Built(0x1000), 30), [7]);
    }

    #[test]
    fn one_built_at_the_same_place_again_stays_shown() {
        let s = Scenes::new(64);
        s.names(7, 0x1000);
        s.after(Change::Built(0x1000), 1);
        s.after(Change::Left(0x1000), 2);
        s.after(Change::Built(0x1000), 3);
        assert!(s.over(2 + SHOWN).is_empty());
        // Gone, back and gone again: the last time counts.
        s.after(Change::Left(0x1000), 10);
        s.after(Change::Built(0x1000), 11);
        s.after(Change::Left(0x1000), 12);
        assert!(s.over(10 + SHOWN).is_empty());
        assert_eq!(s.over(12 + SHOWN), [7]);
    }

    #[test]
    fn what_is_no_structure_of_instances_any_more_is_not_shown_at_all() {
        let s = Scenes::new(64);
        s.names(7, 0x1000);
        s.after(Change::Built(0x1000), 1);
        assert_eq!(s.after(Change::Replaced(0x1000), 2), [7]);
        assert_eq!(s.of(7), Some((0x1000, false)));
        assert!(s.after(Change::Replaced(0x1000), 3).is_empty());
    }

    #[test]
    fn a_slot_follows_its_record() {
        let s = Scenes::new(64);
        s.names(7, 0x1000);
        s.names(7, 0x2000);
        assert!(s.after(Change::Built(0x1000), 1).is_empty());
        assert_eq!(s.after(Change::Built(0x2000), 1), [7]);
        s.forget(7);
        s.after(Change::Left(0x2000), 2);
        assert!(s.over(2 + SHOWN).is_empty());
        assert_eq!(s.counts(), [0, 1]);
    }
}
