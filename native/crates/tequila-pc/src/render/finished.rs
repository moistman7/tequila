//! Which pipelines are finished for this program (`docs/PC_RENDER.md`, "Pipelines before play").
//!
//! What [`super::compiled`] keeps is the first half of the compiler's work. The other half, the code the card runs, the driver gives to Windows, which keeps
//! it in a folder that belongs to the path of the program ([`Place`]) and says nowhere what it has. So the names of those that are finished are written
//! down here, one file for each such folder. It begins with the card, its driver and the time Windows' file was made: if somebody empties the folder,
//! as Windows offers when it tidies up, there is another file afterwards, and everything is finished once more.
//!
//! Windows' file may also stay and lose some of what it had, and nothing says so: the names here then promise what is not there, and each such pipeline
//! costs the driver 50 to 300 ms of work when a draw first wants it, though its first half is kept. The game counts those ([`Watch`]). With enough of them
//! it leaves a mark ([`Mark`]), and the next step before play goes through all names once more: what Windows still has is loaded in a millisecond or two,
//! and only what is gone is made. Once for each of Windows' files: if that does not help, it is not done at every start.
//! `LARP_PC_STALE_CACHE_REPAIR=0` does without.
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::hash::BuildHasherDefault;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::Duration;

use super::compiled::{HEAD, Name};
use super::driver::Place;
use super::fast::Sum;
use super::prepare::Access;

/// (What the first kind named was not always there: [`super::driver::without_its_own`].)
const TAG: &[u8; 8] = b"HPCDONE2";
const EACH: usize = size_of::<Name>();
const BUFFER: usize = 64 << 10;
type Names = HashSet<Name, BuildHasherDefault<Sum>>;

/// See the module.
pub(super) struct Finished {
    /// The file, written at its end only, and what stands in it.
    known: Access<(BufWriter<File>, Names)>,
    failed: AtomicBool,
}

impl Finished {
    /// `folder`: where the first halves are kept, `head`: what theirs begin with ([`super::compiled::card`]).
    pub(super) fn open(folder: &Path, head: &[u8; HEAD], place: &Place) -> std::io::Result<Finished> {
        Self::open_with(folder, head, place, super::prepare::fast())
    }

    fn open_with(folder: &Path, head: &[u8; HEAD], place: &Place, fast: bool) -> std::io::Result<Finished> {
        let begins = [&TAG[..], head, &place.made.to_le_bytes()].concat();
        let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(folder.join(format!("finished-{}.bin", place.name)))?;
        let mut have = Vec::with_capacity(file.metadata()?.len() as usize);
        file.read_to_end(&mut have)?;
        let mut known = Names::default();
        if let Some(names) = have.strip_prefix(&begins[..]) {
            known.reserve(names.len() / EACH);
            known.extend(names.as_chunks::<EACH>().0.iter().map(|name| Name::from_le_bytes(*name)));
            // (The last one may have been cut short.)
            let whole = (begins.len() + names.len() / EACH * EACH) as u64;
            file.set_len(whole)?;
            file.seek(SeekFrom::Start(whole))?;
        } else {
            file.set_len(0)?;
            file.seek(SeekFrom::Start(0))?;
            file.write_all(&begins)?;
        }
        let file = BufWriter::with_capacity(if fast { BUFFER } else { 0 }, file);
        Ok(Finished { known: Access::new((file, known), fast), failed: AtomicBool::new(false) })
    }

    pub(super) fn has(&self, name: Name) -> bool {
        self.known.read(|(_, names)| names.contains(&name))
    }

    /// The driver has finished it. (If that cannot be written down, it is done once more at another start.)
    pub(super) fn add(&self, name: Name) {
        self.known.write(|(file, names)| {
            if !names.insert(name) {
                return;
            }
            let write = file.write_all(&name.to_le_bytes()).and_then(|()| {
                if file.buffer().len() >= BUFFER { file.flush() } else { Ok(()) }
            });
            if let Err(why) = write {
                self.failed.store(true, Relaxed);
                tracing::warn!(%why, "PC renderer: could not record a finished pipeline");
            }
        });
    }

    pub(super) fn flush(&self) -> bool {
        if let Err(why) = self.known.write(|(file, _)| file.flush()) {
            self.failed.store(true, Relaxed);
            tracing::warn!(%why, "PC renderer: could not flush finished pipelines");
        }
        !self.failed.load(Relaxed)
    }
}

/// Work of the driver's, for a pipeline from disk, from which on its other half was not there. (Time a thread only waits does not count: Windows locks its
/// file now and then.)
const SLOW: Duration = Duration::from_millis(50);
/// So many of those in one run are no accident. Of some 65 logs of 0.8.1 and 0.8.2 most had none, five had one and one had two; one had 4, and six had
/// 7 to 36.
const MANY: u32 = 6;

/// Whether what Windows lost is looked for and made again.
pub(super) fn repairs() -> bool {
    super::dlss_inputs::says("LARP_PC_STALE_CACHE_REPAIR")
}

/// What is known of one of Windows' files beside the names: that it lost some of them, or that they were all gone through again because of that. Both
/// are for this card, driver and file only, as the names are.
pub(super) struct Mark {
    finished: PathBuf,
    stale: PathBuf,
    repaired: PathBuf,
    says: Vec<u8>,
}

impl Mark {
    pub(super) fn new(folder: &Path, head: &[u8; HEAD], place: &Place) -> Mark {
        let file = |what: &str| folder.join(format!("{what}-{}.bin", place.name));
        Mark { finished: file("finished"), stale: file("stale"), repaired: file("repaired"), says: [&b"HPCSTAL1"[..], head, &place.made.to_le_bytes()].concat() }
    }

    fn stands(&self, file: &Path) -> bool {
        std::fs::read(file).is_ok_and(|have| have == self.says)
    }

    /// The names are to be gone through again.
    pub(super) fn is_stale(&self) -> bool {
        self.stands(&self.stale)
    }

    /// For the process that compiles, before it opens the names: if they are not to be trusted, there are none. Whether that was so.
    pub(super) fn settle(&self) -> bool {
        if !self.is_stale() {
            return false;
        }
        // (First that it was done: whatever fails behind this, no start does it again and again.)
        let done = std::fs::rename(&self.stale, &self.repaired).and_then(|()| match std::fs::remove_file(&self.finished) {
            Err(why) if why.kind() != std::io::ErrorKind::NotFound => Err(why),
            _ => Ok(()),
        });
        match &done {
            Ok(()) => tracing::info!("PC renderer: the driver shader cache had dropped precompiled entries: every pipeline is looked up there once more, and only what is missing is rebuilt"),
            Err(why) => tracing::warn!(%why, "PC renderer: the record of finished pipelines could not be reset, the driver shader cache is not repaired"),
        }
        done.is_ok()
    }
}

/// Counts, while the game runs, what was to be finished and was not.
struct Watch {
    mark: Mark,
    slow: AtomicU32,
}

impl Watch {
    fn new(mark: Mark) -> Watch {
        Watch { mark, slow: AtomicU32::new(0) }
    }

    /// A draw waited for a pipeline from disk, and its thread was at work for `work`.
    fn loaded(&self, work: Duration) {
        if work < SLOW || self.slow.fetch_add(1, Relaxed) + 1 != MANY {
            return;
        }
        let what = format!("{MANY} pipelines recorded as finished each took the driver {} ms or more to rebuild: the driver shader cache dropped precompiled entries", SLOW.as_millis());
        if self.mark.stands(&self.mark.repaired) {
            tracing::warn!("PC renderer: {what}, although it was repaired before. It is not repaired again by itself");
        } else if let Err(why) = std::fs::write(&self.mark.stale, &self.mark.says) {
            tracing::warn!(%why, "PC renderer: {what}, and that could not be written down for the next start");
        } else {
            tracing::warn!("PC renderer: {what}. The next start checks them all and rebuilds only what is missing (LARP_PC_STALE_CACHE_REPAIR=0: not)");
        }
    }
}

static WATCH: OnceLock<Watch> = OnceLock::new();

/// Nothing is missing by what is written down, so what is slow from now on was lost.
pub(super) fn watch(mark: Mark) {
    if repairs() {
        let _ = WATCH.set(Watch::new(mark));
    }
}

/// See [`Watch::loaded`].
pub(super) fn loaded(work: Duration) {
    if let Some(watch) = WATCH.get() {
        watch.loaded(work);
    }
}

impl Drop for Finished {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::compiled::tests::folder;

    #[test]
    fn pages_and_the_last_partial_page_survive_reopen_and_torn_names() {
        for fast in [false, true] {
            let at = folder(if fast { "finished-buffered" } else { "finished-direct" });
            std::fs::create_dir_all(&at).unwrap();
            let place = Place { name: "test".into(), made: 99, bytes: 0 };
            let open = || Finished::open_with(&at, &[5; HEAD], &place, fast).unwrap();
            let file = at.join("finished-test.bin");
            let len = || std::fs::metadata(&file).unwrap().len() as usize - TAG.len() - HEAD - 8;
            let cache = open();
            let page = (BUFFER / EACH) as Name;
            assert_eq!((BUFFER, page), (65_536, 4096));
            for n in 0..page - 1 {
                cache.add(n);
                assert!(cache.has(n));
            }
            assert_eq!(len(), if fast { 0 } else { BUFFER - EACH });
            cache.add(page - 1);
            assert_eq!(len(), BUFFER);
            cache.add(page);
            cache.add(page);
            drop(cache);
            assert_eq!(len(), BUFFER + EACH);
            OpenOptions::new().append(true).open(&file).unwrap().write_all(&[7; EACH - 1]).unwrap();
            let cache = open();
            assert_eq!(len(), BUFFER + EACH);
            assert!((0..=page).all(|n| cache.has(n)));
            cache.add(page + 1);
            assert!(cache.flush());
            assert_eq!(len(), BUFFER + 2 * EACH);
            drop(cache);
            let cache = open();
            assert!((0..=page + 1).all(|n| cache.has(n)));
            drop(cache);
            let bytes = std::fs::read(&file).unwrap();
            let names = &bytes[TAG.len() + HEAD + 8..];
            assert!(names.chunks_exact(EACH).enumerate().all(|(i, name)| name == (i as Name).to_le_bytes()));
            std::fs::remove_dir_all(at).unwrap();
        }
    }

    fn stale_folder(name: &str) -> PathBuf {
        let at = folder(name);
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).unwrap();
        at
    }

    /// What waits of the reports' healthy runs were like. None of it may cost anybody a look at 120,000 pipelines.
    #[test]
    fn a_healthy_cache_is_never_gone_through_again() {
        let at = stale_folder("finished-healthy");
        let place = Place { name: "a".into(), made: 5, bytes: 0 };
        let mark = || Mark::new(&at, &[1; HEAD], &place);
        let names = Finished::open(&at, &[1; HEAD], &place).unwrap();
        (0..100).for_each(|n| names.add(n));
        drop(names);
        let watch = Watch::new(mark());
        // From disk in no time, many times over; slower, on a slow processor; and now and then one that takes long.
        (0..100_000).for_each(|_| watch.loaded(Duration::from_millis(2)));
        (0..1000).for_each(|_| watch.loaded(Duration::from_micros(49_999)));
        (1..MANY).for_each(|_| watch.loaded(Duration::from_millis(900)));
        assert!(!mark().is_stale() && !mark().settle());
        let names = Finished::open(&at, &[1; HEAD], &place).unwrap();
        assert!((0..100).all(|n| names.has(n)));
        drop(names);
        assert_eq!(std::fs::read_dir(&at).unwrap().count(), 1, "nothing else was written");
        std::fs::remove_dir_all(at).unwrap();
    }

    #[test]
    fn what_windows_lost_is_looked_for_once() {
        let at = stale_folder("finished-stale");
        let place = |name: &str, made| Place { name: name.into(), made, bytes: 0 };
        let (here, other) = (place("a", 5), place("b", 5));
        let mark = |place: &Place| Mark::new(&at, &[1; HEAD], place);
        let open = |place: &Place| Finished::open(&at, &[1; HEAD], place).unwrap();
        let slow = |place: &Place| {
            let watch = Watch::new(mark(place));
            (0..40).for_each(|_| watch.loaded(Duration::from_millis(100)));
        };
        open(&here).add(7);
        open(&other).add(7);
        slow(&here);
        assert!(mark(&here).is_stale() && open(&here).has(7), "the game itself takes nothing back");
        // Another program's, another driver's, or a new file of Windows' are not meant.
        assert!(!mark(&other).settle() && !mark(&place("a", 6)).settle() && !Mark::new(&at, &[2; HEAD], &here).settle());
        assert!(mark(&here).settle());
        assert!(!open(&here).has(7) && open(&other).has(7));
        // Broken off and gone on with, what is done by then stays.
        open(&here).add(8);
        assert!(!mark(&here).settle() && open(&here).has(8));
        // It did not help: that is said, and not done at every start.
        slow(&here);
        assert!(!mark(&here).is_stale());
        // Windows has another file: that one may be repaired once, too.
        slow(&place("a", 6));
        assert!(mark(&place("a", 6)).settle());
        std::fs::remove_dir_all(at).unwrap();
    }

    #[test]
    fn a_failed_final_flush_cannot_mark_the_preparation_complete() {
        let at = folder("finished-failed");
        std::fs::create_dir_all(&at).unwrap();
        let place = Place { name: "test".into(), made: 99, bytes: 0 };
        let cache = Finished::open_with(&at, &[9; HEAD], &place, true).unwrap();
        let read_only = File::open(at.join("finished-test.bin")).unwrap();
        cache.known.write(|(file, _)| *file = BufWriter::with_capacity(BUFFER, read_only));
        cache.add(7);
        assert!(!cache.flush());
        drop(cache);
        assert!(!Finished::open_with(&at, &[9; HEAD], &place, true).unwrap().has(7));
        std::fs::remove_dir_all(at).unwrap();
    }

    #[test]
    fn what_is_finished_is_known_the_next_time_for_the_same_driver_and_place() {
        let at = folder("finished");
        std::fs::create_dir_all(&at).unwrap();
        let place = |name: &str, made| Place { name: name.into(), made, bytes: 0 };
        let open = |head: u8, place: &Place| Finished::open(&at, &[head; HEAD], place).unwrap();
        let here = place("5b2c", 100);
        let first = open(1, &here);
        assert!(!first.has(7));
        [7, 8, 7, u128::MAX].into_iter().for_each(|name| first.add(name));
        assert!(first.has(7) && first.has(u128::MAX) && !first.has(9));
        drop(first);
        let file = at.join("finished-5b2c.bin");
        let len = || std::fs::metadata(&file).unwrap().len();
        assert_eq!(len() as usize, 8 + HEAD + 8 + 3 * EACH, "each once");
        // Another program's are its own.
        assert!(!open(1, &place("77", 100)).has(7));
        // Killed while it wrote the last one.
        OpenOptions::new().write(true).open(&file).unwrap().set_len(len() - 1).unwrap();
        let again = open(1, &here);
        assert!(again.has(7) && again.has(8) && !again.has(u128::MAX));
        again.add(9);
        drop(again);
        let again = open(1, &here);
        assert!(again.has(8) && again.has(9));
        drop(again);
        // Another driver, or the folder was emptied: nothing is.
        assert!(!open(2, &here).has(7));
        open(2, &here).add(7);
        assert!(open(2, &here).has(7) && !open(2, &place("5b2c", 101)).has(7));
        let _ = std::fs::remove_dir_all(&at);
    }
}
