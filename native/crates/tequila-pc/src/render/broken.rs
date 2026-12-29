//! Pipelines the driver's compiler crashes on (`docs/PC_RENDER.md`, "Pipelines before play").
//!
//! Such a crash ends the process that compiles, not one pipeline. So that process says in the memory it shares with whoever started it what each of its
//! threads has in hand ([`InHand`]): that memory is still there when the process is not, and costs no write to a disk. Started again, it first makes what
//! was in hand then, one at a time. What it crashes on alone, too, goes on a list on disk ([`Broken`]) and is not compiled any more.
//!
//! The names on the list are those of [`super::compiled`]: another description or another code of a program is another pipeline. And the list is for one
//! card, driver and build of Direct3D, as what is kept is; with another one it begins anew.
use std::collections::HashMap;
use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::compiled::{HEAD, Name};

/// The list, in the folder of what is kept. (`apps/larp`'s `native/prepare.rs` reads it, too.)
pub(super) const FILE: &str = "broken.txt";
const TITLE: &str = "pipelines this driver's compiler crashes on, for ";
/// So many of the list the log names one by one.
const TOLD: usize = 40;

// ---- The list ----------------------------------------------------------------------------------------------------------------------------

/// See the module.
pub(crate) struct Broken {
    path: PathBuf,
    /// The first line: for which card and driver the list is.
    title: String,
    /// By name, with the programs, for people.
    all: Mutex<HashMap<Name, String>>,
}

impl Broken {
    /// The list of a folder, for the card and driver `head` names ([`super::compiled::card`]). One that is for another is deleted.
    pub(super) fn open(folder: &Path, head: &[u8; HEAD]) -> Broken {
        let title = format!("{TITLE}{}", head.iter().map(|byte| format!("{byte:02x}")).collect::<String>());
        let path = folder.join(FILE);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let mut lines = text.lines();
        let all = if lines.next() == Some(&title) {
            lines.filter_map(|line| line.split_once(' ')).filter_map(|(name, of)| Some((Name::from_str_radix(name, 16).ok()?, of.to_owned()))).collect()
        } else {
            let _ = std::fs::remove_file(&path);
            HashMap::new()
        };
        Broken { path, title, all: Mutex::new(all) }
    }

    fn all(&self) -> MutexGuard<'_, HashMap<Name, String>> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn has(&self, name: Name) -> bool {
        self.all().contains_key(&name)
    }

    /// The programs of those on it.
    pub(super) fn programs(&self) -> Vec<String> {
        self.all().values().cloned().collect()
    }

    /// The pipeline is on the list from now on. (Written whole, beside the old one: there are few.)
    pub(super) fn add(&self, name: Name, of: &str) {
        let mut all = self.all();
        all.insert(name, of.to_owned());
        let text = sorted(&all).into_iter().fold(format!("{}\n", self.title), |text, line| text + &line + "\n");
        let beside = self.path.with_extension("new");
        if let Err(why) = std::fs::write(&beside, text).and_then(|()| std::fs::rename(&beside, &self.path)) {
            tracing::warn!("PC renderer: {}: {why}; the next start tries that pipeline again", self.path.display());
        }
    }

    /// Names them in the log, if there are any.
    pub(super) fn say(&self) {
        let lines = sorted(&self.all());
        if lines.is_empty() {
            return;
        }
        tracing::warn!("PC renderer: {} pipelines are not compiled and left out, because this driver's compiler crashes on them ({}):", lines.len(), self.path.display());
        lines.iter().take(TOLD).for_each(|line| tracing::warn!("PC renderer: left out: {line}"));
    }
}

fn sorted(all: &HashMap<Name, String>) -> Vec<String> {
    let mut lines: Vec<String> = all.iter().map(|(name, of)| format!("{name:032x} {of}")).collect();
    lines.sort_unstable();
    lines
}

// ---- What is in hand ---------------------------------------------------------------------------------------------------------------------

const SLOTS: usize = 128;
const NOTHING: u32 = 0;
/// A thread compiles it, beside others.
const AMONG: u32 = 1;
/// It was in hand when the process crashed: it has to be made alone.
const SUSPECT: u32 = 2;
/// It is made now, and nothing else.
const ALONE: u32 = 3;

#[repr(C)]
struct Slot {
    state: AtomicU32,
    len: AtomicU32,
    name: [AtomicU64; 2],
    text: [AtomicU8; 96],
}

impl Slot {
    fn name(&self) -> Name {
        let [low, high] = [0, 1].map(|i| Name::from(self.name[i].load(Relaxed)));
        high << 64 | low
    }

    fn text(&self) -> String {
        let bytes: Vec<u8> = self.text.iter().take(self.len.load(Relaxed) as usize).map(|b| b.load(Relaxed)).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// The pipelines in hand, in shared memory. (Noughts at first: none.)
#[repr(C)]
pub(super) struct InHand([Slot; SLOTS]);

impl InHand {
    /// A thread begins with a pipeline, called `of`. Its place, for [`Self::ends`]; none is left where more threads are at it than there are places.
    pub(super) fn begins(&self, name: Name, of: &dyn Display) -> Option<usize> {
        // (Whoever crashes while it is only half written has not begun with it.)
        const WRITTEN: u32 = u32::MAX;
        let at = self.0.iter().position(|slot| slot.state.compare_exchange(NOTHING, WRITTEN, Acquire, Relaxed).is_ok())?;
        let slot = &self.0[at];
        [name as u64, (name >> 64) as u64].into_iter().zip(&slot.name).for_each(|(half, to)| to.store(half, Relaxed));
        let text = of.to_string();
        let len = text.bytes().zip(&slot.text).map(|(byte, to)| to.store(byte, Relaxed)).count();
        slot.len.store(len as u32, Relaxed);
        slot.state.store(AMONG, Release);
        Some(at)
    }

    /// A suspect is made now, alone.
    pub(super) fn alone(&self, at: usize) {
        self.0[at].state.store(ALONE, Release);
    }

    pub(super) fn ends(&self, at: usize) {
        self.0[at].state.store(NOTHING, Release);
    }

    /// For a process that begins: what the one before it had in hand when it crashed. First what it crashed on alone (`found` gets that before it is
    /// forgotten here), then the suspects, with their places.
    pub(super) fn left(&self, found: &mut dyn FnMut(Name, &str)) -> HashMap<Name, usize> {
        let mut suspects = HashMap::new();
        for (at, slot) in self.0.iter().enumerate() {
            match slot.state.load(Acquire) {
                NOTHING => {}
                ALONE => {
                    found(slot.name(), &slot.text());
                    self.ends(at);
                }
                AMONG | SUSPECT => {
                    slot.state.store(SUSPECT, Release);
                    if let Some(twice) = suspects.insert(slot.name(), at) {
                        self.ends(twice);
                    }
                }
                _ => self.ends(at),
            }
        }
        suspects
    }

    pub(super) fn called(&self, at: usize) -> String {
        self.0[at].text()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::render::compiled::tests::folder;

    /// Programs' hashes with a comma between them: a process with this crashes when it makes a pipeline of one. Behind one with `?` it does so only as
    /// long as the file [`ONCE`] names is not there, which it makes. Of one with `!` it takes memory instead, until somebody ends it.
    /// One with `~` crashes only as long as ours runs and not the title's own ([`super::super::theirs`]).
    pub(in crate::render) const CRASHES: &str = "TEQUILA_TEST_CRASHES";
    pub(in crate::render) const ONCE: &str = "TEQUILA_TEST_CRASHED";
    /// So many bytes it takes at a time, ten times a second for four seconds.
    pub(in crate::render) const TAKEN: usize = 256 << 20;

    /// Does as a driver whose compiler crashes on a pipeline called `of`.
    pub(in crate::render) fn crash_on_purpose(of: &dyn Display) {
        use windows::Win32::System::Diagnostics::Debug::{SEM_NOGPFAULTERRORBOX, SetErrorMode};
        let Ok(all) = std::env::var(CRASHES) else { return };
        let of = of.to_string();
        if all.split(',').any(|hash| hash.strip_suffix('!').is_some_and(|hash| of.contains(hash))) {
            // (Asked for and not touched.)
            let mut taken = Vec::new();
            for _ in 0..40 {
                taken.push(std::hint::black_box(Vec::<u8>::with_capacity(TAKEN)));
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            return;
        }
        let first = || std::fs::File::create_new(std::env::var(ONCE).expect("a file")).is_ok();
        let ours = |hash: &str| !u64::from_str_radix(hash, 16).is_ok_and(crate::render::theirs::wanted);
        let crashes = all.split(',').any(|hash| match hash.strip_suffix('~') {
            Some(hash) => of.contains(hash) && ours(hash),
            None => of.contains(hash.trim_end_matches('?')) && (!hash.ends_with('?') || first()),
        });
        if crashes {
            // (So that the others have begun with something, too.)
            std::thread::sleep(std::time::Duration::from_millis(100));
            // SAFETY: none: this is to crash as a driver does. (Without Windows' own report of it.)
            unsafe {
                SetErrorMode(SEM_NOGPFAULTERRORBOX);
                std::ptr::without_provenance_mut::<u32>(8).write_volatile(1);
            }
        }
    }

    #[test]
    fn the_list_is_for_one_card_and_driver() {
        let at = folder("broken");
        std::fs::create_dir_all(&at).unwrap();
        let open = |driver| Broken::open(&at, &[driver; HEAD]);
        let list = open(1);
        assert!(!list.has(5) && !at.join(FILE).exists());
        list.add(5, "compute 0000000000000007");
        list.add(Name::MAX, "mesh 0000000000000001 with pixel 0000000000000002");
        assert!(list.has(5) && list.has(Name::MAX) && !list.has(6));
        let list = open(1);
        assert_eq!(sorted(&list.all()), [
            "00000000000000000000000000000005 compute 0000000000000007",
            "ffffffffffffffffffffffffffffffff mesh 0000000000000001 with pixel 0000000000000002",
        ]);
        // Another driver: everything is tried again, and the old list does not come back.
        assert!(!open(2).has(5) && !open(1).has(5));
        std::fs::write(at.join(FILE), "something else\n00000000000000000000000000000005 x\n").unwrap();
        assert!(!open(1).has(5));
        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn what_was_in_hand_is_made_alone_and_what_crashes_then_is_found() {
        // SAFETY: atomics, for which noughts will do.
        let hand: Box<InHand> = unsafe { Box::new(std::mem::zeroed()) };
        let left = |found: &mut Vec<(Name, String)>| hand.left(&mut |name, of| found.push((name, of.to_owned())));
        let mut found = Vec::new();
        assert!(left(&mut found).is_empty());
        let big = Name::MAX - 5;
        let places = [(1, "one"), (big, "two"), (3, "three")].map(|(name, of)| hand.begins(name, &of).unwrap());
        hand.ends(places[0]);
        // It crashed with two in hand.
        let suspects = left(&mut found);
        assert_eq!((suspects.len(), suspects[&big], suspects[&3], hand.called(places[1])), (2, places[1], places[2], "two".into()));
        // The first goes well, the other crashes again.
        hand.alone(places[1]);
        hand.ends(places[1]);
        hand.alone(places[2]);
        assert!(found.is_empty() && left(&mut found).is_empty());
        assert_eq!(found, [(3, "three".to_owned())]);
        assert!(left(&mut found).is_empty() && found.len() == 1);
        // It crashes before it comes to a suspect: that stays one.
        hand.begins(9, &"x".repeat(200)).unwrap();
        assert_eq!((left(&mut found).len(), left(&mut found).len(), hand.called(0)), (1, 1, "x".repeat(96)));
        // More threads than places.
        (1..SLOTS).for_each(|n| assert!(hand.begins(n as Name, &"").is_some()));
        assert!(hand.begins(500, &"").is_none());
    }
}
