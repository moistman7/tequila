//! TrueKeys (mouse and keyboard), which its installer puts in the game's folder in the name of the game's FidelityFX loader. The console's exe loads
//! that DLL and so starts it; here nothing asks for it ([`crate::system::absent`] answers for it, and goes on doing so), so it is loaded for its own
//! sake: once the program is there, before anything of ours is in it, and only if it is found. In its `DllMain` it looks for the game as the process's
//! program, by its time stamp and by exactly the size the console's exe has, so the header says that size while it loads.
//!
//! Whether it started shows in the program: it turns the call that looks up the interface's files to itself, from which it starts its controls at the
//! first one. Only then the keyboard and the mouse are left to it ([`tequila_input::yield_to_truekeys`]).
//!
//! `LARP_TRUEKEYS=0`: it is not loaded, and ours stay on. `1`: ours are off, whatever is found. Its log, `truekeys.log`, is in the game's folder.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use larp_modman::truekeys::{asked, stand_in};

/// The call that looks up a file of the interface, and the function it is of.
const LOOKUP_CALL: usize = 0x1A3_00B0;
const LOOKUP: usize = 0x1A3_0100;

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Nothing,
    /// It is there, and stays unloaded: why.
    LeftOut(&'static str),
    Load,
    /// Ours are off: why.
    Yield(&'static str),
}

/// `off`: the player wants no mods. `running`: it has started already, as a mod. `found`: it is in the game's folder.
fn step(asked: Option<bool>, off: bool, running: bool, found: bool) -> Step {
    match (asked, found) {
        (Some(false), true) => Step::LeftOut("LARP_TRUEKEYS=0"),
        (Some(false), false) => Step::Nothing,
        // (Not a second time: both would change the same code.)
        _ if running => Step::Yield("started from the mods folder"),
        (_, true) if off => Step::LeftOut("mods are off"),
        (_, true) => Step::Load,
        (Some(true), false) => Step::Yield("LARP_TRUEKEYS=1"),
        (None, false) => Step::Nothing,
    }
}

/// Whether `code`, at [`LOOKUP_CALL`], is a call of something else than the game's own function.
fn turned(code: [u8; 5]) -> bool {
    let [0xE8, distance @ ..] = code else { return false };
    (LOOKUP_CALL + 5).wrapping_add_signed(i32::from_le_bytes(distance) as isize) != LOOKUP
}

/// Whether somebody has turned that call in the program mapped at `base`.
fn lookup_turned(base: usize) -> bool {
    if base == 0 || super::mapped_image_size(base).is_none_or(|size| size < (LOOKUP_CALL + 5) as u64) {
        return false;
    }
    // SAFETY: inside the program's code, as Windows mapped it.
    turned(unsafe { ((base + LOOKUP_CALL) as *const [u8; 5]).read_unaligned() })
}

pub(super) fn is_its_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("truekey") && super::is_external_input_mod_name(&name)
}

static PAD_CALLS_REFRESHED: AtomicBool = AtomicBool::new(false);

fn after_truekeys_lookup(_rcx: usize, _cookie: usize) {
    if !PAD_CALLS_REFRESHED.load(Ordering::Acquire) && tequila_input::refresh_truekeys_pad_calls() {
        PAD_CALLS_REFRESHED.store(true, Ordering::Release);
    }
}

/// Wraps TrueKeys's already-installed hook at [`LOOKUP_CALL`] (single-threaded at startup,
/// before any game threads run) so that when TrueKeys finishes patching the pad call sites
/// on its first lookup call, [`tequila_input::refresh_truekeys_pad_calls`] snapshots them
/// safely on the same thread.
pub(super) fn hook_lookup_after(base: usize) {
    if !lookup_turned(base) {
        return;
    }
    // SAFETY: `lookup_turned` verified `base != 0` and `LOOKUP_CALL + 5` is within mapped image bounds.
    let old = unsafe { ((base + LOOKUP_CALL) as *const [u8; 5]).read_unaligned() };
    // SAFETY: single-threaded startup before any title code runs; `LOOKUP_CALL` is a valid E8 call.
    if let Err(why) = unsafe { larp_loader::call_after(base + LOOKUP_CALL, &old, after_truekeys_lookup, 0) } {
        tracing::warn!(error = %why, "TrueKeys: could not hook post-lookup pad refresh");
    }
}

/// Looks for it in the `game`'s folder, loads it and leaves the keyboard and the mouse to it. After the other mods, whose `size_of_image` this is too:
/// that of the console's exe.
pub(crate) fn begin(game: &Path, size_of_image: u32) {
    let base = super::process_base();
    let as_mod = super::LOADED.get().and_then(|loaded| loaded.mods.iter().find(|name| is_its_name(name)));
    let turned_before = as_mod.is_some() && lookup_turned(base);
    let asked = asked();
    let found = stand_in(game);
    if let Some(path) = &found {
        tracing::info!(path = %path.display(), "TrueKeys: found in the game's folder");
    }
    if let Some(name) = as_mod.filter(|_| !turned_before) {
        tracing::warn!(mod_name = %name, "TrueKeys: loaded from the mods folder, but it did not start (its truekeys.log may say why)");
    }
    let step = step(asked, off(), turned_before, found.is_some());
    if turned_before || step == Step::Load {
        warn_without_pictures(game);
    }
    match (step, found) {
        (Step::Nothing, _) | (Step::Load, None) => {}
        (Step::LeftOut(why), _) => tracing::info!("TrueKeys: not loaded ({why})"),
        (Step::Yield(why), _) => {
            tequila_input::yield_to_truekeys(why);
            if turned_before {
                hook_lookup_after(base);
            }
        }
        (Step::Load, Some(path)) => {
            let before = lookup_turned(base);
            match load(&path, base, size_of_image) {
                Err(code) => {
                    let meaning = super::error_meaning(code).unwrap_or("Windows says no more");
                    tracing::warn!(path = %path.display(), error = code, "TrueKeys: failed to load: {meaning}. The game starts without it, with Tequila's own mouse and keyboard");
                }
                Ok(()) if !before && lookup_turned(base) => {
                    tracing::info!("TrueKeys: loaded and started (its own log is truekeys.log in the game's folder)");
                    tequila_input::yield_to_truekeys("started from the game's folder");
                    hook_lookup_after(base);
                }
                Ok(()) => {
                    let other = if before { "another mod has changed what it starts from" } else { "its truekeys.log may say why" };
                    tracing::warn!("TrueKeys: loaded, but it did not start ({other}). Tequila's own mouse and keyboard stay on; LARP_TRUEKEYS=1 turns them off");
                    if asked == Some(true) {
                        tequila_input::yield_to_truekeys("LARP_TRUEKEYS=1");
                    }
                }
            }
        }
    }
}

/// `LARP_NO_MODS=1`, or a mods folder's `all-off.txt`.
fn off() -> bool {
    larp_modman::env_off() || mods_dirs().iter().any(|dir| larp_modman::is_all_off(dir))
}

fn mods_dirs() -> Vec<PathBuf> {
    let named = std::env::var_os("LARP_MODS_DIR").filter(|dir| !dir.is_empty()).map(Into::into);
    let program = std::env::current_exe().ok();
    super::dirs_of(named, program.as_deref().and_then(Path::parent))
}

/// Its pictures for the prompts, which its installer puts beside its settings.
const PICTURES: &str = "input_icons_truekeys.gfx";

/// Says so in the log if its pictures are nowhere it may have them: for the copy in the game's folder and for one from a mods folder.
pub(super) fn warn_without_pictures(game: &Path) {
    let dirs = mods_dirs();
    if pictures_missing(std::iter::once(game).chain(dirs.iter().map(|dir| &**dir))) {
        tracing::warn!("TrueKeys: {PICTURES} is neither in {} nor in a mods folder: button prompts will be empty. Install TrueKeys again", game.display());
    }
}

/// Without its pictures it still asks the game for them by their numbers, and every prompt of a key is empty.
fn pictures_missing<'a>(mut dirs: impl Iterator<Item = &'a Path>) -> bool {
    !dirs.any(|dir| dir.join(PICTURES).is_file())
}

fn load(path: &Path, base: usize, size_of_image: u32) -> Result<(), u32> {
    let ours = (base != 0)
        .then(|| super::mapped_image_size(base))
        .flatten()
        .and_then(|size| u32::try_from(size).ok())
        .filter(|&size| size > size_of_image);
    let _back = ours.and_then(|mapped_size| match super::patch_pe_size_of_image(base, size_of_image) {
        Ok(()) => Some(super::PeSizeRestore { base, mapped_size }),
        Err(why) => {
            tracing::warn!(error = %why, "TrueKeys: it will not know the game: the size in the program's header stays ours");
            None
        }
    });
    // (Windows takes the original beside it only with the whole path.)
    super::load_library_ex(&std::path::absolute(path).unwrap_or_else(|_| path.to_owned()), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_it_nothing_is_done() {
        for off in [false, true] {
            assert_eq!(step(None, off, false, false), Step::Nothing);
            assert_eq!(step(Some(false), off, false, false), Step::Nothing);
        }
    }

    #[test]
    fn it_is_loaded_once_and_only_if_it_is_wanted() {
        for asked in [None, Some(true)] {
            assert_eq!(step(asked, false, false, true), Step::Load);
            assert_eq!(step(asked, true, false, true), Step::LeftOut("mods are off"));
            for found in [false, true] {
                assert_eq!(step(asked, false, true, found), Step::Yield("started from the mods folder"));
            }
        }
        for running in [false, true] {
            assert_eq!(step(Some(false), false, running, true), Step::LeftOut("LARP_TRUEKEYS=0"));
            assert_eq!(step(Some(false), false, running, false), Step::Nothing);
        }
        assert_eq!(step(Some(true), false, false, false), Step::Yield("LARP_TRUEKEYS=1"));
    }

    #[test]
    fn it_has_started_once_the_lookup_is_its() {
        // As the console's exe has it.
        let own = ((LOOKUP - LOOKUP_CALL - 5) as i32).to_le_bytes();
        assert_eq!(own, [0x4B, 0, 0, 0]);
        assert!(!turned([0xE8, own[0], own[1], own[2], own[3]]));
        assert!(turned([0xE8, 0, 0, 0, 0x10]));
        assert!(turned([0xE8, 0, 0, 0, 0xF0]));
        assert!(!turned([0; 5]) && !turned([0xE9, 0, 0, 0, 0x10]));
        assert!(!lookup_turned(0));
    }

    #[test]
    fn its_names_are_not_those_of_other_input_mods() {
        for name in ["TrueKeys.asi", "truekeys.dll", "TrueKey.dll", "native-truekeys.dll", "native_truekeys.dll"] {
            assert!(is_its_name(name), "{name}");
        }
        for name in ["native_input.dll", "truekeys-helper.dll", "vicehook.dll"] {
            assert!(!is_its_name(name), "{name}");
        }
    }

    #[test]
    fn its_pictures_are_looked_for_where_it_looks() {
        let folder = std::env::temp_dir().join(format!("tequila-truekeys-pictures-{}", std::process::id()));
        let (game, mods) = (folder.join("game"), folder.join("mods"));
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(&mods).unwrap();
        let missing = || pictures_missing([&*game, &*mods].into_iter());
        let before = missing();
        std::fs::write(mods.join(PICTURES), b"GFX").unwrap();
        let after = missing();
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(before && !after);
    }

    /// Windows says so if it cannot be loaded, and what it was about to be told goes back.
    #[test]
    fn a_broken_one_is_an_error() {
        let path = std::env::temp_dir().join(format!("tequila-truekeys-broken-{}.dll", std::process::id()));
        std::fs::write(&path, b"MZ truekeys, but no program").unwrap();
        let base = super::super::process_base();
        let before = super::super::mapped_image_size(base);
        let answer = load(&path, base, 0x1000);
        std::fs::remove_file(&path).unwrap();
        assert!(answer.is_err());
        assert_eq!(super::super::mapped_image_size(base), before);
    }
}
