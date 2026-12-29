//! The pages of the frame's memory a recording job may take, by the engine's own books.
//!
//! The engine hands them out in the order of the frame's jobs. Of the jobs that are not done each of the oldest, as many as there are recording
//! threads, has some kept for it; all others only get what is in a small pool. With five threads that is 46, 38, 32, 28 and 24 pages, and 44 in the
//! pool. A job that has taken more than half of the largest share (23) ends its list at the next draw, and waits there for its turn (not within the
//! few stretches that have to stay in one list). So a job with at least one page more than that usually waits nowhere else before its turn. In the
//! engine's order the running jobs are the oldest ones, and the shares are made for that.
//!
//! A job that is taken ahead of its turn ([`super::order`]) has no share. With the pool empty it stands still in the middle of the function that
//! wanted a page, with whatever locks its callers hold, until all jobs before it are done. Should one of those want such a lock, neither goes on, and
//! after 30 seconds the engine's watchdog ends the game. (That is what the reports of such ends fit. None had the threads in it: [`stalled`] says
//! more in the next.) So it gets as much as the last of the oldest has before it begins ([`Pages::lend`]), out of the pool and booked as the engine
//! books what a job takes from there; is there not enough, it is not taken ahead. What it did not need goes back ([`Pages::give_back`]).
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU32, Ordering::*};

use super::image;

/// How many pages are in the pool.
const POOL: usize = 0x9C3_D7EC;
/// The largest share, as the function that asks whether a list is to end reads it.
const LARGEST: usize = 0x6CE_E310;
/// The frame's jobs, one behind the other, how many there are, and how many of them are not done.
const JOBS: usize = 0x9C3_BE60;
const COUNT: usize = 0x9C3_D7E0;
const LEFT: usize = 0x9C3_D7D8;
/// Pages nobody has that only a job still to be queued gets.
const LATER: usize = 0x9C3_D7D4;

/// In a job: whether it is done, how many before it are not, its pages, its number.
const DONE: usize = 0x20;
const RANK: usize = 0x24;
const PAGES: usize = 0x28;
const NUMBER: usize = 0x2C;
const JOB: usize = 0x30;

/// The code those places were read from.
const CODE: [(usize, &[u8]); 7] = [
    // A page from the pool: `mov ecx, [pool]`, `test ecx, ecx`; then `lock add dword [rdi], 10001h`.
    (0x49ED, &[0x8B, 0x0D, 0xF9, 0x8D, 0xC3, 0x09, 0x85, 0xC9]),
    (0x4A26, &[0xF0, 0x81, 0x07, 0x01, 0x00, 0x01, 0x00]),
    // Whether a list is to end: the largest share, halved, against the pages taken.
    (0x4E8_8F77, &[0x8B, 0x05, 0x93, 0x53, 0xE6, 0x01, 0x8B, 0x12, 0xD1, 0xE8, 0x0F, 0xB6, 0xD6]),
    // The recording thread gives its context the job's pages: `lea r15, [rbx+28h]`.
    (0x43C_446C, &[0x4C, 0x8D, 0x7B, 0x28]),
    // Pages go back: `lock cmpxchg [rdx], r10d` and, behind it, `lock add [pool], r9d`.
    (0x5_7465, &[0xF0, 0x44, 0x0F, 0xB1, 0x12]),
    (0x5_7470, &[0xF0, 0x44, 0x01, 0x0D, 0x74, 0x63, 0xBE, 0x09]),
    // The end of a job goes through those behind it: the array and the count.
    (0x4DE_B5BA, &[0x48, 0x8D, 0x1D, 0x9F, 0x08, 0xE5, 0x04]),
];

/// A job's pages in one word: how many it may take, how many it has taken, and how many of the first came from the pool (eight bits each); its turn
/// (bit 25), in how many stretches it is that have to stay in one list (two bits), and who waits for one of those (four).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Books {
    may: u32,
    has: u32,
    pool: u32,
    turn: bool,
    whole: u32,
    waits: u32,
}

impl Books {
    fn of(word: u32) -> Books {
        Books { may: word & 0xFF, has: word >> 8 & 0xFF, pool: word >> 16 & 0xFF, turn: word >> 25 & 1 != 0, whole: word >> 26 & 3, waits: word >> 28 }
    }
}

/// One page more that a job may take, and one more from the pool.
const ONE: u32 = 0x1_0001;

/// The pool and the largest share.
pub(super) struct Pages {
    pool: &'static AtomicU32,
    largest: &'static AtomicU32,
}

impl Pages {
    /// `None`: the program's code is not what this was read from.
    ///
    /// # Safety
    /// The verified image is mapped at `base` for good.
    pub(super) unsafe fn find(base: usize) -> Option<Pages> {
        if let Some((rva, _)) = CODE.iter().find(|(rva, code)| !image::matches(base, *rva, code)) {
            tracing::warn!("the engine: unexpected bytes at +{rva:#x}, where recording jobs take their pages");
            return None;
        }
        // SAFETY: aligned variables of the engine's, which it changes with locked instructions or while no job is queued.
        unsafe { Some(Pages { pool: AtomicU32::from_ptr((base + POOL) as *mut u32), largest: AtomicU32::from_ptr((base + LARGEST) as *mut u32) }) }
    }

    /// The job about to be taken ahead of its turn may take as many pages as it can before it waits for that at a draw. `false`: the pool has not enough.
    ///
    /// # Safety
    /// `job` is a queued one that has not begun, under the lock of the engine's ring.
    pub(super) unsafe fn lend(&self, job: usize) -> bool {
        let largest = self.largest.load(Relaxed);
        if !(1..=0xFF).contains(&largest) {
            return false;
        }
        // SAFETY: the caller's.
        let word = unsafe { AtomicU32::from_ptr((job + PAGES) as *mut u32) };
        let books = Books::of(word.load(Acquire));
        let more = (largest / 2 + 1).saturating_sub(books.may.saturating_sub(books.has));
        if more == 0 {
            return true;
        }
        // (An older job's end may give this one more meanwhile, but no job has more than the largest share by that.)
        if largest + books.may + more > 0xFF || self.pool.try_update(AcqRel, Acquire, |pool| pool.checked_sub(more)).is_err() {
            return false;
        }
        word.fetch_add(more * ONE, AcqRel);
        true
    }

    /// The job is recorded: what it may still take goes back to the pool, but for one page its thread may need to end the list. (As the engine does
    /// it where a list ends. Whoever waits for the pool is woken right behind this, where the job retires.)
    ///
    /// # Safety
    /// The calling thread has just recorded `job`, which has not retired.
    pub(super) unsafe fn give_back(&self, job: usize) {
        // SAFETY: the caller's.
        let word = unsafe { AtomicU32::from_ptr((job + PAGES) as *mut u32) };
        let spare = |word: u32| {
            let books = Books::of(word);
            books.pool.min(books.may.saturating_sub(books.has + 1))
        };
        if let Ok(before) = word.try_update(AcqRel, Acquire, |word| Some(word - spare(word) * ONE)) {
            self.pool.fetch_add(spare(before), AcqRel);
        }
    }
}

/// What the recording jobs that are not done wait for, for the log of a game that stands still. Everything is read through the kernel.
pub(super) fn stalled(base: usize) -> Option<String> {
    let word = |at: usize| {
        let mut word = [0; 4];
        image::read(at, &mut word).then(|| u32::from_le_bytes(word))
    };
    if !CODE.iter().all(|(rva, code)| image::matches(base, *rva, code)) {
        return None;
    }
    told([POOL, LATER, COUNT, LEFT, LARGEST].map(|at| word(base + at)), |job, at| word(base + JOBS + job * JOB + at))
}

fn told(all: [Option<u32>; 5], job: impl Fn(usize, usize) -> Option<u32>) -> Option<String> {
    /// The ring of jobs has as many places, and the log so many words.
    const MOST: u32 = 128;
    const SAID: usize = 24;
    let [pool, later, count, left, largest] = all;
    let (pool, later, count, left, largest) = (pool?, later?, count?.min(MOST), left?, largest?);
    let mut line = format!("recording: {left} of {count} jobs are not done; {pool} pages in the pool, {later} for later jobs, {largest} the largest share");
    let open = (0..count as usize).filter(|&k| job(k, DONE).is_some_and(|done| done & 0xFF == 0));
    for k in open.take(SAID) {
        let (rank, books) = (job(k, RANK)?, Books::of(job(k, PAGES)?));
        let _ = write!(line, "; job {} (place {rank}) has {} of {} pages, {} from the pool", job(k, NUMBER)?, books.has, books.may, books.pool);
        if books.turn {
            line.push_str(", its turn");
        }
        if books.whole != 0 {
            line.push_str(", cannot end its list");
        }
        if books.waits != 0 {
            let _ = write!(line, ", thread {} waits", books.waits - 1);
        }
    }
    Some(line)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// The books of an engine with so many pages in its pool.
    pub(in crate::engine) fn pages(pool: u32, largest: u32) -> Pages {
        Pages { pool: Box::leak(Box::new(AtomicU32::new(pool))), largest: Box::leak(Box::new(AtomicU32::new(largest))) }
    }

    pub(in crate::engine) fn pool(pages: &Pages) -> u32 {
        pages.pool.load(SeqCst)
    }

    fn job(word: u32) -> Box<[AtomicU32; JOB / 4]> {
        let job: Box<[AtomicU32; JOB / 4]> = Box::default();
        job[PAGES / 4].store(word, SeqCst);
        job
    }

    fn books(job: &[AtomicU32; JOB / 4]) -> [u32; 3] {
        let b = Books::of(job[PAGES / 4].load(SeqCst));
        [b.may, b.has, b.pool]
    }

    #[test]
    fn a_job_ahead_of_its_turn_has_what_the_last_of_the_oldest_has() {
        // Five threads: 46 pages at the most, a list ends behind the 23rd, and 24 for the fifth job.
        let p = pages(44, 46);
        let (first, second, own) = (job(0), job(0), job(28));
        let at = |job: &[AtomicU32; JOB / 4]| job.as_ptr() as usize;
        // SAFETY (all of it): jobs of the test's.
        unsafe {
            assert!(p.lend(at(&first)));
            assert_eq!((books(&first), pool(&p)), ([24, 0, 24], 20));
            assert!(!p.lend(at(&second)), "not a page less than that");
            assert_eq!((books(&second), pool(&p)), ([0, 0, 0], 20));
            assert!(p.lend(at(&own)), "it has enough of its own");
            assert_eq!((books(&own), pool(&p)), ([28, 0, 0], 20));
            // It took nine; one stays for the end of its list.
            first[PAGES / 4].fetch_add(9 << 8, SeqCst);
            p.give_back(at(&first));
            assert_eq!((books(&first), pool(&p)), ([10, 9, 10], 34));
            p.give_back(at(&first));
            assert_eq!((books(&first), pool(&p)), ([10, 9, 10], 34));
            assert!(p.lend(at(&second)), "and the next one can go ahead");
        }
    }

    #[test]
    fn turn_waiter_and_own_share_stay_as_the_engine_has_them() {
        let p = pages(40, 46);
        let word = 0x3200_0000 | 6 << 8 | 10;
        let one = job(word);
        // SAFETY (both): a job of the test's.
        unsafe { assert!(p.lend(one.as_ptr() as usize)) };
        assert_eq!((one[PAGES / 4].load(SeqCst), pool(&p)), (word + 20 * ONE, 20));
        unsafe { p.give_back(one.as_ptr() as usize) };
        assert_eq!((one[PAGES / 4].load(SeqCst), pool(&p)), (word, 40), "only what came from the pool");
    }

    #[test]
    fn nothing_is_lent_while_the_shares_make_no_sense() {
        for (pool_has, largest) in [(44, 0), (44, 256), (0, 46), (23, 46)] {
            let (p, one) = (pages(pool_has, largest), job(0));
            // SAFETY: a job of the test's.
            assert!(!unsafe { p.lend(one.as_ptr() as usize) });
            assert_eq!((books(&one), pool(&p)), ([0; 3], pool_has));
        }
    }

    #[test]
    fn no_page_is_lost_or_made_whoever_else_changes_the_books() {
        let p = pages(44, 46);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for round in 0..20_000u32 {
                        let one = job(0);
                        // SAFETY (both): a job of this thread's.
                        if !unsafe { p.lend(one.as_ptr() as usize) } {
                            continue;
                        }
                        let taken = round % 24;
                        one[PAGES / 4].fetch_add(taken << 8, SeqCst);
                        unsafe { p.give_back(one.as_ptr() as usize) };
                        let [may, has, from_pool] = books(&one);
                        assert!(has == taken && may == from_pool && may == taken + 1);
                        p.pool.fetch_add(from_pool, SeqCst);
                    }
                });
            }
        });
        assert_eq!(pool(&p), 44);
    }

    #[test]
    fn the_log_says_who_waits_for_pages() {
        let jobs = [[1, 0, 0, 0], [0, 0, 0x0200_0000 | 46 << 8 | 46, 1], [0, 1, 0x4400_0000 | 3 << 16 | 3 << 8 | 3, 40]];
        let job = |k: usize, at: usize| Some(jobs[k][(at - DONE) / 4]);
        assert_eq!(
            told([Some(0), Some(7), Some(3), Some(2), Some(46)], job).unwrap(),
            "recording: 2 of 3 jobs are not done; 0 pages in the pool, 7 for later jobs, 46 the largest share; job 1 (place 0) has 46 of 46 pages, 0 from \
             the pool, its turn; job 40 (place 1) has 3 of 3 pages, 3 from the pool, cannot end its list, thread 3 waits"
        );
        assert_eq!(told([None; 5], job), None);
        assert_eq!(stalled(0), None);
    }

    #[test]
    #[ignore = "needs the game's program (TEQUILA_TEST_PROGRAM)"]
    fn the_program_keeps_its_books_there() {
        let base = super::super::program_tests::lay_out().base;
        // SAFETY: the image was laid out for good, and none of it runs.
        assert!(unsafe { Pages::find(base) }.is_some());
        assert!(stalled(base).unwrap().starts_with("recording: 0 of 0 jobs"));
        let at = |rva: usize, back: usize| {
            let mut to = [0; 4];
            assert!(image::read(base + rva, &mut to));
            (rva + back).wrapping_add_signed(i32::from_le_bytes(to) as isize)
        };
        assert_eq!([at(0x49EF, 4), at(0x4E8_8F79, 4), at(0x5_7474, 4), at(0x4DE_B5BD, 4)], [POOL, LARGEST, POOL, JOBS]);
        assert_eq!([at(0x4DE_B5DC, 4), at(0x4DE_B623, 4), at(0x4DE_B629, 4)], [COUNT, LATER, LEFT]);
    }
}
