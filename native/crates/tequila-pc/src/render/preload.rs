//! More pipelines than those of earlier runs, made while the game loads (`docs/PC_RENDER.md`, "Pipelines before play").
//!
//! [`super::ahead`] has what a run drew with and what is often drawn with: some 5,000 of the 114,000 forms that are kept on disk. Whoever drives
//! somewhere new wants others, and a street full of them stands still for each: 4 to 8 ms from disk, and 20 to 240 when Windows is busy with its file. So
//! the rest of what may stay is filled too, the likeliest first ([`likely`]), as long as nobody plays. Of what no list named, two long drives wanted 837
//! of 3,670 compute pipelines, about one in sixty of what draws with programs a list knows, and one in several hundred of the rest (the test
//! `what_a_fuller_start_would_have_had`).
//!
//! All of them cannot be there. On an RTX 4080 (driver 32.0.16.2114) the driver has 0.43 MB of ordinary memory for each that was drawn with (4,040: 1,728
//! MB), and 12,000, most of them only made, are 2,562 MB: 15 GB for all of them at the least, 48 at the most. [`Preload::asked`] says how many are. From
//! disk the 6,727 of those that no list names took 2.8 s on eight threads (the test `what_a_fuller_start_costs`).
//!
//! In play nothing of this goes on by itself: the driver makes pipelines slower the more threads ask it, and a draw may be one that asks.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};

use super::ahead::{Wanted, in_order};
use super::desc::Pipeline;
use super::frames;
use super::pipelines::{KEPT, kept_with, memory_here};
use super::prepare::Headroom;
use super::programs::Programs;
use crate::panels::waiting::{self, Wish};

/// What a state is counted with, a little more than it takes.
const EACH: u64 = 512 << 10;
/// Ordinary memory the game takes after its start, which is not given away; and of what the page file backs, more.
const GAME: u64 = 14 << 30;
const GAME_COMMIT: u64 = 18 << 30;
/// With less than this left nothing more is made, whatever was counted at the start.
const LEAST: Headroom = Headroom { commit: 6 << 30, ram: 4 << 30 };
/// Free slots kept below `most` in `Auto` so active play does not trigger immediate eviction sweeps.
const ROOM: usize = 2048;
/// So many are in the queue at a time: what is asked for meanwhile does not stand behind thousands, and memory is looked at in between.
const BATCH: usize = 256;
/// With a number of the player's own, this goes on in play: one after the other, with a pause between them.
const PAUSE: Duration = Duration::from_millis(20);
const LOOK: Duration = Duration::from_millis(5);
const LOOK_IN_PLAY: Duration = Duration::from_millis(250);
/// How long nothing may get on while the start waits ([`Preload::wait`]).
const STANDS: Duration = Duration::from_secs(30);

/// Still to be asked for, for the bar of the start.
static COMING: AtomicU64 = AtomicU64::new(0);

pub(super) fn paced() -> bool {
    super::dlss_inputs::says("LARP_PC_PRELOAD_PACE")
}

/// Only the startup producer may wait for space. Recorders also call prepare (for the quad mask).
/// The earlier-run and frequent lists arrive before fill and used to bypass its batch limit entirely.
pub(super) fn pace_startup(pending: impl Fn() -> u64) {
    if pending() < BATCH as u64 || std::thread::current().name() != Some("pc-ahead") {
        return;
    }
    while pending() > (BATCH / 2) as u64 {
        std::thread::sleep(LOOK);
    }
}

/// So many more are to be asked for ([`Programs::ahead`]).
pub(super) fn will_come(n: usize) {
    COMING.store(n as u64, Relaxed);
}

/// How many are not in the renderer's own queue yet, while nobody plays.
pub(super) fn coming() -> u64 {
    if frames::world_drawn() { 0 } else { COMING.load(Relaxed) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    /// As it was before: what lists name, and no more.
    Names,
    Auto,
    /// As many as there are, or so many, if there is memory for them.
    Most(usize),
}

impl How {
    /// `LARP_PC_STARTUP_PRELOAD`, `LARP_PC_PRELOAD_ALL` and `LARP_PC_PRELOAD_LIMIT`.
    fn of(startup: Option<&str>, all: Option<&str>, limit: Option<&str>) -> How {
        let is = |v: Option<&str>, names: &[&str]| v.is_some_and(|v| names.contains(&v.trim().to_ascii_lowercase().as_str()));
        if is(startup, &["0", "off", "false", "no"]) {
            return How::Names;
        }
        if is(all, &["1", "on", "true", "yes"]) {
            return How::Most(usize::MAX);
        }
        match limit.map(str::trim).and_then(|n| n.parse().ok()) {
            Some(n) => How::Most(n),
            None if is(limit, &["all"]) => How::Most(usize::MAX),
            None => How::Auto,
        }
    }

    /// How many states are to be there when the game begins, what lists name among them. `total`: the PC's memory; `free`: what is left before anything is
    /// made (none: Windows does not say); `most`: how many stay.
    fn limit(self, total: u64, free: Option<Headroom>, most: usize) -> usize {
        let room = free.map_or(0, |free| (free.ram.saturating_sub(GAME).min(free.commit.saturating_sub(GAME_COMMIT)) / EACH) as usize);
        match self {
            How::Names => 0,
            // (The smallest kind of PC stays as it is: its few places are for what it draws with.)
            How::Auto if kept_with(total) == KEPT => 0,
            How::Auto => room.min(most.saturating_sub(ROOM)),
            How::Most(n) => room.min(n),
        }
    }
}

/// What this start does.
#[derive(Clone, Copy, Debug)]
pub(super) struct Preload {
    how: How,
    /// So many states are there at the end, if there are so many; 0: none but those by name.
    limit: usize,
    /// The game begins behind it, unless `LARP_PC_PRELOAD_WAIT=0`. (What is not there when somebody drives costs a frame, and the processor.)
    wait: bool,
}

impl Preload {
    /// By the environment, and the memory there is now. `most`: how many states stay.
    pub(super) fn asked(most: usize) -> Preload {
        let of = |name| std::env::var(name).ok();
        let how = How::of(of("LARP_PC_STARTUP_PRELOAD").as_deref(), of("LARP_PC_PRELOAD_ALL").as_deref(), of("LARP_PC_PRELOAD_LIMIT").as_deref());
        let (total, free) = (memory_here(), Headroom::now());
        let limit = how.limit(total, free, most);
        let wait = how != How::Names && super::dlss_inputs::says("LARP_PC_PRELOAD_WAIT");
        let gib = |bytes: u64| bytes as f64 / f64::from(1 << 30);
        let [ram, commit] = free.map_or([0.0; 2], |f| [gib(f.ram), gib(f.commit)]);
        tracing::info!(?how, limit, wait, paced = paced(), "PC renderer: pipelines made while the game loads: {ram:.1} of {:.1} GiB of memory are free, {commit:.1} with the page file", gib(total));
        Preload { how, limit, wait }
    }

    /// How many states have to be able to stay for it.
    pub(super) fn stays(&self, most: usize) -> usize {
        if matches!(self.how, How::Most(_)) { most.max(self.limit) } else { most }
    }

    /// How many are still to be made when `there` are asked for.
    pub(super) fn room(&self, there: usize) -> usize {
        self.limit.saturating_sub(there)
    }

    /// Asks for `wanted`, a batch after the other, for as long as it takes. Nobody plays meanwhile, or it waits (unless the player gave a number).
    pub(super) fn fill(&self, programs: &Programs, wanted: Vec<Wanted>) {
        // SAFETY: this thread's own priority.
        let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
        let (began, all) = (Instant::now(), wanted.len());
        let pace = paced();
        COMING.store(all as u64, Relaxed);
        let (mut low, mut played) = (false, false);
        let came = feed(
            wanted.len(),
            |some| {
                wanted[some.clone()].iter().for_each(|(of, quad)| drop(programs.pipelines.prepare(of, *quad)));
                COMING.store((all - some.end) as u64, Relaxed);
            },
            || {
                let plays = frames::world_drawn() && (pace || !tequila_input::on_loading_screen()) && !tequila_input::paused();
                if plays && !std::mem::replace(&mut played, true) {
                    tracing::info!("PC renderer: somebody plays: slowing pipeline preload");
                }
                let short = !Headroom::now().is_some_and(|free| free.ram >= LEAST.ram && free.commit >= LEAST.commit);
                if short && !std::mem::replace(&mut low, true) {
                    tracing::info!("PC renderer: too little memory is left for more pipelines made ahead");
                }
                next(plays, short, matches!(self.how, How::Most(_)), self.wait, programs.waiting() as usize, pace)
            },
        );
        COMING.store(0, Relaxed);
        tracing::info!("PC renderer: {came} of {all} pipelines nothing was drawn with yet are made ahead, after {:.1} s", began.elapsed().as_secs_f64());
    }

    /// Before the game begins: returns when all is made, or the player does not want to wait, or nothing gets on. `over`: nothing more is asked for.
    pub(super) fn wait(&self, programs: &Programs, over: &AtomicBool) {
        /// Longer than this nobody waits for what is only a help.
        const MOST: Duration = Duration::from_secs(75);
        if !self.wait {
            return;
        }
        let shown = waiting::again();
        programs.pipelines.hurry(true);
        let (began, mut last, mut moved) = (Instant::now(), 0, Instant::now());
        loop {
            let [made, _, waiting] = programs.pipelines_are();
            let left = waiting + COMING.load(Relaxed);
            if over.load(Relaxed) && waiting == 0 {
                break;
            }
            if made != last {
                (last, moved) = (made, Instant::now());
            }
            if began.elapsed() > MOST {
                tracing::info!("PC renderer: the game begins, {left} pipelines are made behind it");
                break;
            }
            if moved.elapsed() > STANDS {
                tracing::warn!("PC renderer: no pipeline was made for {} s: the game begins without the rest", STANDS.as_secs());
                break;
            }
            if shown {
                let rate = made as f64 / began.elapsed().as_secs_f64().max(0.001);
                let part = made as f32 / (made + left).max(1) as f32;
                // (While more may still be asked for, it is not all.)
                let part = if over.load(Relaxed) { part } else { part.min(0.97) };
                waiting::at(part, (made > 1000).then(|| Duration::from_secs_f64(left as f64 / rate.max(1.0))));
                match waiting::wish() {
                    Wish::Wait => {}
                    Wish::GoOn => break,
                    Wish::End => crate::system::gone(0),
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        programs.pipelines.hurry(false);
        waiting::begins();
        tracing::info!("PC renderer: the game waited {:.1} s for {} pipelines", began.elapsed().as_secs_f64(), programs.made());
    }
}

/// What comes next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    /// So many more.
    Some(usize, Duration),
    /// It is looked at again after this time.
    Later(Duration),
    Never,
}

/// `short`: there is too little memory. `asked`: the player gave a number. `waits`: the start waits for it. `queued`: so many are not made yet.
fn next(plays: bool, short: bool, asked: bool, waits: bool, queued: usize, pace: bool) -> Next {
    // Recheck play and headroom between refills instead of blocking midway through a batch.
    let batch = if pace { BATCH / 2 } else { BATCH };
    match (short, plays) {
        // (Memory may be there again when the game has loaded; but nobody waits for that.)
        (true, _) if waits && !plays => Next::Never,
        (true, _) | (_, true) if short || !asked => Next::Later(LOOK_IN_PLAY),
        (_, true) if queued > 0 => Next::Later(PAUSE),
        (_, true) => Next::Some(1, PAUSE),
        _ if queued > batch => Next::Later(LOOK),
        _ => Next::Some(batch, Duration::ZERO),
    }
}

/// Asks for all of `n`, as `next` says. How many that were.
fn feed(n: usize, mut ask: impl FnMut(std::ops::Range<usize>), mut next: impl FnMut() -> Next) -> usize {
    let mut at = 0;
    while at < n {
        let pause = match next() {
            Next::Some(some, pause) => {
                let end = (at + some.max(1)).min(n);
                ask(at..end);
                at = end;
                pause
            }
            Next::Later(pause) => pause,
            Next::Never => break,
        };
        if !pause.is_zero() {
            std::thread::sleep(pause);
        }
    }
    at
}

/// The first `most` of `all` that are not among `named` (which were asked for), the likeliest first: compute pipelines, which the engine stands still
/// for one after the other; then what is made of programs something was drawn with, what has one of them, the forms of these with the quad mask, and the rest.
pub(super) fn likely(all: Vec<Pipeline>, named: Vec<Wanted>, most: usize) -> Vec<Wanted> {
    if most == 0 {
        return Vec::new();
    }
    let mut order = in_order(all, named);
    order.retain(|(kind, _)| *kind != 0);
    order.sort_by_key(|(kind, (of, _))| match kind {
        _ if of.compute.is_some() => 0,
        4 => 3,
        3 => 4,
        kind => *kind,
    });
    order.truncate(most);
    order.into_iter().map(|(_, of)| of).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    fn free(ram: u64, commit: u64) -> Option<Headroom> {
        Some(Headroom { ram: ram * GIB, commit: commit * GIB })
    }

    #[test]
    fn the_environment_says_how_many() {
        assert_eq!(How::of(None, None, None), How::Auto);
        assert_eq!(How::of(Some("0"), Some("1"), Some("9000")), How::Names, "the way back counts before all else");
        assert_eq!(How::of(Some("1"), Some("1"), Some("9000")), How::Most(usize::MAX));
        assert_eq!([Some("9000"), Some(" all "), Some("auto"), Some("many")].map(|n| How::of(None, None, n)), [How::Most(9000), How::Most(usize::MAX), How::Auto, How::Auto]);
        assert_eq!(How::of(None, Some("0"), None), How::Auto);
    }

    #[test]
    fn there_is_always_memory_left_for_the_game() {
        // 16 GB: as before, and not even whoever asks for all of them runs out of it.
        assert_eq!(How::Auto.limit(16 * GIB, free(11, 20), 4096), 0);
        assert_eq!(How::Most(usize::MAX).limit(16 * GIB, free(11, 40), 4096), 0);
        // 32 GB with little free, with much, and without a page file.
        assert_eq!(How::Auto.limit(32 * GIB, free(15, 60), 8192), 2048);
        assert_eq!(How::Auto.limit(32 * GIB, free(24, 60), 8192), 8192 - ROOM);
        assert_eq!(How::Auto.limit(32 * GIB, free(24, 19), 8192), 2048);
        assert_eq!(How::Auto.limit(64 * GIB, free(44, 100), 16_384), 16_384 - ROOM);
        let all = How::Most(usize::MAX).limit(64 * GIB, free(44, 100), 16_384);
        assert_eq!(all, 30 * 2048);
        assert_eq!(How::Most(20_000).limit(64 * GIB, free(44, 100), 16_384), 20_000);
        assert_eq!([How::Names, How::Auto].map(|how| how.limit(64 * GIB, None, 16_384)), [0, 0]);
        // What was asked for stays; by itself nothing changes how many do.
        let of = |how, limit| Preload { how, limit, wait: false };
        assert_eq!((of(How::Most(usize::MAX), all).stays(16_384), of(How::Auto, 8000).stays(16_384)), (all, 16_384));
        assert_eq!([of(How::Auto, 8000).room(5000), of(How::Auto, 4000).room(5000)], [3000, 0]);
    }

    #[test]
    fn only_the_startup_producer_waits_for_a_batch_to_drain() {
        use std::cell::Cell;
        let check = || {
            let left = Cell::new(BATCH);
            pace_startup(|| {
                let n = left.get();
                left.set(n.saturating_sub(BATCH / 4));
                n as u64
            });
            left.get()
        };
        assert_eq!(check(), BATCH * 3 / 4);
        assert_eq!(std::thread::Builder::new().name("pc-ahead".into()).spawn(check).unwrap().join().unwrap(), BATCH / 4);
    }

    #[test]
    fn nothing_goes_on_in_play_unless_somebody_wants_it() {
        for pace in [false, true] {
            assert_eq!(next(true, false, false, false, 0, pace), Next::Later(LOOK_IN_PLAY));
            assert_eq!([0, 3].map(|queued| next(true, false, true, false, queued, pace)), [Next::Some(1, PAUSE), Next::Later(PAUSE)]);
            let batch = if pace { BATCH / 2 } else { BATCH };
            let more = Next::Some(batch, Duration::ZERO);
            assert_eq!([0, batch, batch + 1].map(|queued| next(false, false, false, false, queued, pace)), [more, more, Next::Later(LOOK)]);
            // Too little memory: later, but nobody waits for it.
            for (plays, asked) in [(false, false), (false, true), (true, false), (true, true)] {
                assert_eq!(next(plays, true, asked, false, 0, pace), Next::Later(LOOK_IN_PLAY));
            }
            assert_eq!(next(false, true, true, true, 0, pace), Next::Never);
        }
    }

    #[test]
    fn each_is_asked_for_once_and_in_order() {
        let mut says = [Next::Some(4, Duration::ZERO), Next::Later(Duration::ZERO), Next::Some(1, Duration::ZERO)].into_iter().cycle();
        let mut asked = Vec::new();
        assert_eq!(feed(23, |some| asked.extend(some), || says.next().unwrap()), 23);
        assert_eq!(asked, (0..23).collect::<Vec<_>>());
        let mut says = [Next::Some(4, Duration::ZERO), Next::Never].into_iter();
        assert_eq!(feed(23, |_| {}, || says.next().unwrap()), 4);
        assert_eq!(feed(0, |_| panic!("nothing"), || panic!("nothing")), 0);
    }

    #[test]
    fn compute_pipelines_come_first_then_what_is_near() {
        let draws = |vertex, pixel| Pipeline { vertex: Some(vertex), pixel: Some(pixel), compute: None, graphics: Some(super::super::created::plain()), ..Pipeline::compute(0, 0) };
        let all = vec![draws(8, 9), draws(1, 9), draws(1, 4), draws(3, 2), draws(1, 2), Pipeline::compute(7, 0), Pipeline::compute(6, 0)];
        let named = vec![(draws(1, 2), false), (draws(3, 4), false), (Pipeline::compute(6, 0), false)];
        let said = |most| likely(all.clone(), named.clone(), most).iter().map(|(p, _)| (p.compute.or(p.vertex).unwrap(), p.pixel.unwrap_or(0))).collect::<Vec<_>>();
        assert_eq!(said(9), [(7, 0), (1, 4), (3, 2), (1, 9), (8, 9)]);
        assert_eq!(said(2), [(7, 0), (1, 4)]);
        assert!(said(0).is_empty());
    }
}
