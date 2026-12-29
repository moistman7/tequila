//! Films the player does not want to see (docs/PC_SYSTEM.md, "Films"): the one before the menu, and the moving pictures of the menu.
//!
//! The library opens a film as ever. One that is left out is put on its last picture before its first one is shown, and none of it is unpacked: the
//! engine sees that it is over and goes on. Only the functions the engine calls for an open film are ours, and all of them take the film first and
//! three plain arguments at the most, so four are handed on as they are. Once the world is there every film plays: a mission waits for its own.
//!
//! The one before the menu is the first of a run. While a saved game loads, before the world is drawn, the televisions in it open films of their own
//! that play once as well, and so does the beginning of a new game. Left out, those were never unpacked, and the engine showed the noughts their
//! pictures are made of: green. (Darner's `system/skip.rs`, GPL-3.0-or-later.) So that no film ever looks like that, whatever keeps it from being
//! unpacked, its pictures are made black as the library is told of them. (larp-more-better's `bink.rs`, v0.8.0, GPL-3.0-or-later.)
//! From Darner's `bink.rs` by C-GDev (GPL-3.0-or-later).
//!
//! Every call for any open film looks here first, from whichever of the engine's threads it comes. So nothing is written to the log under the lock:
//! a film that is opened must not hold up the pictures of those that play. (`LARP_PC_AUDIO_OPT=0`: it is, as before.)
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use super::tasks::lock;

/// 0: all play; 1: the first is left out, if it plays once; 2: those that begin again as well.
static WHICH: AtomicU8 = AtomicU8::new(0);

pub(crate) fn skip_films(which: u8) {
    WHICH.store(which, Relaxed);
}

/// How the library's description of an open film begins.
#[repr(C)]
struct Film {
    width: u32,
    height: u32,
    pictures: u32,
    /// The one it shows, from 1; and the one before.
    now: u32,
    last: u32,
    _rate: [u32; 2],
    _error: u32,
    flags: u32,
}
const _: () = assert!(std::mem::offset_of!(Film, flags) == 0x20);
/// It begins again after its last picture.
const AGAIN: u32 = 0x80;

/// One of the five parts of a picture: where it lies, whether there is one, and how many bytes a row of it takes.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Plane {
    at: usize,
    there: u32,
    row: u32,
}
/// The pictures the engine gives the library to unpack a film into, in turn: of each its brightness, its red and its blue, how much it covers, and one
/// for HDR.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Pictures {
    count: u32,
    /// Width and height of the brightness.
    size: [u32; 2],
    /// ... and of the colours.
    of_colour: [u32; 2],
    _now: u32,
    planes: [[Plane; 5]; 3],
}
const _: () = assert!(std::mem::offset_of!(Pictures, planes) == 0x18 && size_of::<Pictures>() == 0x108);
/// Black as films have it. Colours of nought are no colours: they are far on the side of green.
const BLACK: u8 = 16;
const NO_COLOUR: u8 = 128;

type Call = extern "system" fn(*mut Film, usize, usize, usize) -> usize;

/// The library's functions, ours in their place, and theirs.
const NAMES: [&str; 10] = [
    "BinkClose", "BinkWait", "BinkShouldSkip", "BinkDoFrame", "BinkDoFrameAsync", "BinkDoFrameAsyncMulti", "BinkDoFrameAsyncWait", "BinkNextFrame", "BinkGoto",
    "BinkRegisterFrameBuffers",
];
// (There is no picture to wait for, to pass over or to go to; and what is begun is done.)
const OURS: [Call; 10] = [close, of::<1, 0>, of::<2, 0>, of::<3, 0>, of::<4, 1>, of::<5, 1>, of::<6, 1>, of::<7, 0>, of::<8, 0>, pictures];
static THEIRS: [AtomicUsize; 10] = [const { AtomicUsize::new(0) }; 10];

/// Whoever is to be called for the library's function `name`, which is at `at`.
pub(super) fn instead(name: &str, at: usize) -> usize {
    let Some(i) = NAMES.iter().position(|&n| n == name) else { return at };
    THEIRS[i].store(at, Release);
    OURS[i] as usize
}

/// The open films that were looked at, and whether each is left out.
static OPEN: Mutex<Option<HashMap<usize, (bool, Option<Instant>)>>> = Mutex::new(None);
/// One was looked at in this run.
static SEEN: AtomicBool = AtomicBool::new(false);

/// A switch that is on unless the player turns it off.
fn by_default(kept: &'static OnceLock<bool>, name: &str) -> bool {
    *kept.get_or_init(|| !std::env::var(name).is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")))
}

/// `LARP_PC_SKIP_FIRST_FILM=0`: all that play once and come before the world are left out, as up to 0.7.2, the televisions' among them.
fn only_the_first() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    by_default(&ON, "LARP_PC_SKIP_FIRST_FILM")
}

/// `LARP_FILM_BLACK=0`: the pictures stay as the engine made them.
fn begins_black() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    by_default(&ON, "LARP_FILM_BLACK")
}

fn left_out(which: u8, again: bool, pictures: u32, in_the_world: bool, first: bool) -> bool {
    pictures > 0 && !in_the_world && if again { which == 2 } else { which != 0 && first }
}

fn is_left_out(film: *mut Film) -> bool {
    if film.is_null() {
        return false;
    }
    let mut open = lock(&OPEN);
    let mut found = None;
    let (out, _) = *open.get_or_insert_default().entry(film as usize).or_insert_with(|| {
        // SAFETY: the film the library opened for the engine.
        let Film { width, height, pictures, flags, .. } = unsafe { film.read_unaligned() };
        let again = flags & AGAIN != 0;
        // (Other tests of this process draw worlds of theirs.)
        let in_the_world = !cfg!(test) && crate::render::frames::world_drawn();
        let first = !SEEN.swap(true, Relaxed);
        let out = left_out(WHICH.load(Relaxed), again, pictures, in_the_world, first || !only_the_first());
        let intro = first && !again && !in_the_world;
        found = Some((width, height, pictures, again, intro));
        (out, intro.then(Instant::now))
    });
    if out {
        // SAFETY: as above; the engine reads these, and the library does nothing with this film any more but close it.
        unsafe { ((*film).now, (*film).last) = ((*film).pictures, (*film).pictures) };
    }
    let _held = (!tequila_sound::optimized()).then_some(open);
    if let Some((width, height, pictures, again, intro)) = found {
        let what = if out { "left out" } else { "played" };
        tracing::info!("films: one of {width}x{height} with {pictures} pictures{} is {what}", if again { ", over and over," } else { "" });
        if intro {
            crate::render::frames::loading("intro opened");
        }
    }
    out
}

fn theirs(i: usize) -> Call {
    // SAFETY: ours is called only where `instead` put it, and that has theirs from then on.
    unsafe { std::mem::transmute::<usize, Call>(THEIRS[i].load(Acquire)) }
}

/// The function `I`, which answers `DONE` for a film that is left out.
extern "system" fn of<const I: usize, const DONE: usize>(film: *mut Film, a: usize, b: usize, c: usize) -> usize {
    if is_left_out(film) { DONE } else { theirs(I)(film, a, b, c) }
}

extern "system" fn close(film: *mut Film, a: usize, b: usize, c: usize) -> usize {
    // (Another film may lie in its place.)
    let was = lock(&OPEN).as_mut().and_then(|open| open.remove(&(film as usize)));
    let result = theirs(0)(film, a, b, c);
    if let Some((skipped, Some(began))) = was {
        tracing::info!(skipped, ms = began.elapsed().as_millis() as u64, "loading: intro lifetime");
        crate::render::frames::loading("intro closed");
    }
    result
}

/// The parts of its pictures that make up what one sees of `film`: where, how many bytes, and what black is there. None if anything about them is not
/// as the library itself wants it: then nothing is written.
///
/// # Safety
/// `film` is an open one, and `given` what the engine gives the library for it.
unsafe fn seen_parts(film: *const Film, given: *const Pictures) -> Option<Vec<(usize, usize, u8)>> {
    if film.is_null() || given.is_null() {
        return None;
    }
    // SAFETY: by contract.
    let (Film { width, height, .. }, Pictures { count, size, of_colour, planes, .. }) = unsafe { (film.read_unaligned(), given.read_unaligned()) };
    let near = |is: u32, wanted: u32| (wanted..=wanted.saturating_add(256)).contains(&is);
    let half = |all: u32| (all / 2).max(1);
    let good = (1..=8192).contains(&width) && (1..=8192).contains(&height) && (1..=planes.len() as u32).contains(&count)
        && near(size[0], width) && near(size[1], height) && near(of_colour[0], half(width)) && near(of_colour[1], half(height));
    if !good {
        return None;
    }
    let mut out = Vec::new();
    for set in &planes[..count as usize] {
        for (plane, [wide, high], black) in [(set[0], size, BLACK), (set[1], of_colour, NO_COLOUR), (set[2], of_colour, NO_COLOUR)] {
            if plane.there == 0 || plane.at == 0 {
                continue;
            }
            // (The first 64 KB are nobody's. A row of a small film is as long as rows of a texture have to be.)
            if plane.at < 0x1_0000 || !(wide..=(wide * 4).max(wide + 256)).contains(&plane.row) {
                return None;
            }
            out.push((plane.at, plane.row as usize * high as usize, black));
        }
    }
    Some(out)
}

/// The engine says where the pictures of a film go, just before the first of it is unpacked. It made them of noughts, and shows them from then on
/// whether anything was unpacked or not.
extern "system" fn pictures(film: *mut Film, given: usize, b: usize, c: usize) -> usize {
    if begins_black() {
        // SAFETY: the engine's own arguments. The parts are the engine's memory for this film, which the library writes to from this call on and
        // nobody reads yet.
        unsafe {
            for (at, bytes, black) in seen_parts(film, given as *const Pictures).unwrap_or_default() {
                std::ptr::write_bytes(at as *mut u8, black, bytes);
            }
        }
    }
    theirs(9)(film, given, b, c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn films_are_left_out_only_before_the_world() {
        assert_eq!([0, 1, 2].map(|which| left_out(which, false, 300, false, true)), [false, true, true]);
        assert_eq!([0, 1, 2].map(|which| left_out(which, true, 300, false, true)), [false, false, true]);
        assert!(!left_out(2, false, 300, true, true) && !left_out(2, false, 0, false, true));
    }

    /// A television's, while the saved game it stands in loads; or the beginning of a new game.
    #[test]
    fn only_the_first_of_those_that_play_once_is_left_out() {
        assert_eq!([0, 1, 2].map(|which| left_out(which, false, 987, false, false)), [false; 3]);
        assert!(left_out(2, true, 502, false, false), "the menu's own is not the first");
    }

    /// Of noughts it would be green: brightness, red and blue as the engine's program turns them into a colour.
    #[test]
    fn a_film_nobody_unpacked_is_black() {
        let colour = |y: u8, red: u8, blue: u8| {
            let (y, red, blue) = (1.164 * (f32::from(y) - 16.0), f32::from(red) - 128.0, f32::from(blue) - 128.0);
            [y + 1.793 * red, y - 0.213 * blue - 0.533 * red, y + 2.112 * blue].map(|c| c.clamp(0.0, 255.0) as u8)
        };
        let [red, green, blue] = colour(0, 0, 0);
        assert!(red == 0 && green > 70 && blue == 0);
        assert_eq!(colour(BLACK, NO_COLOUR, NO_COLOUR), [0; 3]);

        extern "system" fn library(_: *mut Film, given: usize, _: usize, _: usize) -> usize {
            given
        }
        // SAFETY: a function of this kind on both sides.
        let told = unsafe { std::mem::transmute::<usize, Call>(instead("BinkRegisterFrameBuffers", library as *const () as usize)) };
        // 64 x 36 of a film in rows of 80 bytes, the colours in rows of 48; behind each part something that is not the film's.
        let mut film = Film { width: 64, height: 36, pictures: 10, now: 1, last: 0, _rate: [30, 1], _error: 0, flags: 0 };
        let mut parts: Vec<Vec<u8>> = (0..10).map(|i| vec![0; if i % 5 % 3 == 0 { 80 * 40 } else { 48 * 24 } + 7]).collect();
        let mut given = Pictures { count: 2, size: [64, 40], of_colour: [32, 24], ..Pictures::default() };
        for (i, part) in parts.iter_mut().enumerate() {
            // (Without the one for HDR.)
            given.planes[i / 5][i % 5] = Plane { at: part.as_mut_ptr() as usize, there: u32::from(i % 5 != 4), row: if i % 5 % 3 == 0 { 80 } else { 48 } };
        }
        let at = &raw const given as usize;
        assert_eq!(told(&mut film, at, 0, 0), at);
        for (i, part) in parts.iter().enumerate() {
            let (ours, behind) = part.split_at(part.len() - 7);
            let wanted = [BLACK, NO_COLOUR, NO_COLOUR, 0, 0][i % 5];
            assert!(ours.iter().all(|&b| b == wanted) && behind == [0; 7], "part {i}");
        }

        // What does not fit the film is not written to, and the library is told all the same.
        parts.iter_mut().for_each(|part| part.fill(9));
        for wrong in [
            Pictures { count: 0, ..given },
            Pictures { count: 4, ..given },
            Pictures { size: [32, 40], ..given },
            Pictures { of_colour: [32, 4000], ..given },
            Pictures { planes: given.planes.map(|set| set.map(|plane| Plane { row: 16, ..plane })), ..given },
            Pictures { planes: given.planes.map(|set| set.map(|plane| Plane { at: 0x40, ..plane })), ..given },
        ] {
            let at = &raw const wrong as usize;
            assert_eq!(told(&mut film, at, 0, 0), at);
        }
        assert_eq!((told(&mut film, 0, 0, 0), told(std::ptr::null_mut(), at, 0, 0)), (0, at));
        assert!(parts.iter().flatten().all(|&b| b == 9));
    }

    #[test]
    fn a_film_left_out_is_on_its_last_picture_and_the_others_are_the_librarys() {
        extern "system" fn library(_: *mut Film, a: usize, _: usize, c: usize) -> usize {
            a + c
        }
        let call = |name: &str| -> Call {
            // SAFETY: a function of this kind on both sides.
            unsafe { std::mem::transmute::<usize, Call>(instead(name, library as *const () as usize)) }
        };
        let [wait, begin, next, close] = ["BinkWait", "BinkDoFrameAsync", "BinkNextFrame", "BinkClose"].map(call);
        assert_eq!(instead("BinkOpen", 7), 7);
        let film = |flags| Film { width: 3840, height: 2160, pictures: 450, now: 1, last: 0, _rate: [30, 1], _error: 0, flags };
        let (mut once, mut over, mut later) = (film(0), film(AGAIN), film(0));
        skip_films(1);
        assert_eq!((wait(&mut once, 40, 0, 2), begin(&mut once, 40, 0, 2), next(&mut once, 0, 0, 0)), (0, 1, 0));
        assert_eq!((once.now, once.last), (450, 450));
        assert_eq!((wait(&mut over, 40, 0, 2), over.now), (42, 1));
        assert_eq!((wait(&mut later, 40, 0, 2), begin(&mut later, 40, 0, 2), later.now), (42, 42, 1));
        // A film that is open stays as it was looked at; the next one in its place is looked at anew.
        skip_films(0);
        assert_eq!(wait(&mut once, 40, 0, 2), 0);
        assert_eq!(close(&mut once, 40, 0, 2), 42);
        assert_eq!(wait(&mut once, 40, 0, 2), 42);
        close(&mut once, 0, 0, 0);
        close(&mut over, 0, 0, 0);
        close(&mut later, 0, 0, 0);
    }
}
