//! TrueKeys 0.6.3 starts synchronously at DLL attach. It expects bound
//! title imports and the original image size, before the first game frame.
//! The regular mods pass is too early. Keep the plugin and game files untouched.
use super::{PeSizeRestore, mapped_image_size, patch_pe_size_of_image};
use larp_loader::LoadedImage;
use std::{
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::OnceLock,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_APPLICATION_DIR,
    LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};

use windows_sys::Win32::Foundation::HMODULE;
const RELEASE: &str = "7b6b08d6210dcf4202c0e9408bfb0d5dba266c3e8e2f60a23483dedc016148f7";
const FFX: &str = "f2a1938cf34f2ba62564d281d2f175e0cc120e56d6d757bcd2afc1e00f37ed18";
const ALIAS: &str = "amd_fidelityfx_loader_xbox_original.dll";
const SOURCE: &str = "amd_fidelityfx_loader_xbox.dll";
static PENDING: OnceLock<PathBuf> = OnceLock::new();

fn matches(path: &Path, hash: &str) -> bool {
    path.is_file()
        && std::fs::read(path).is_ok_and(|data| blake3::hash(&data).to_hex().as_str() == hash)
}
fn selected(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case("truekeys.dll"))
        && matches(path, RELEASE)
}
pub(super) fn defer(path: &Path) -> bool {
    if !super::compat_enabled()
        || ["TEQUILA_TRUEKEYS", "LARP_MOD_PE_COMPAT"]
            .iter()
            .any(|k| std::env::var(k).is_ok_and(|v| super::asks_off(&v)))
        || !selected(path)
    {
        return false;
    }
    if PENDING.set(path.to_owned()).is_ok() {
        tracing::info!("TrueKeys 0.6.3: waiting for title imports");
    }
    true
}
pub(super) fn pending() -> bool {
    PENDING.get().is_some()
}
/// The copy that [`start`] loads later.
pub(super) fn deferred() -> Option<&'static Path> {
    PENDING.get().map(PathBuf::as_path)
}

fn dependency(game: &Path, program: &Path) -> Result<(), String> {
    let dest = program.join(ALIAS);
    if dest.try_exists().map_err(|e| e.to_string())? {
        return matches(&dest, FFX)
            .then_some(())
            .ok_or_else(|| "unexpected FidelityFX alias, left unchanged".into());
    }
    let source = game.join(SOURCE);
    if !matches(&source, FFX) {
        return Err("original title FidelityFX loader unavailable".into());
    }
    // Publish only a complete copy. Never rename or replace a game file.
    let tmp = program.join(format!(".truekeys-{}.tmp", std::process::id()));
    let mut out = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    let result = (|| -> Result<(), String> {
        let mut input = std::fs::File::open(&source).map_err(|e| e.to_string())?;
        std::io::copy(&mut input, &mut out).map_err(|e| e.to_string())?;
        out.sync_all().map_err(|e| e.to_string())?;
        drop(out);
        if !matches(&tmp, FFX) {
            return Err("FidelityFX copy mismatch".into());
        }
        std::fs::hard_link(&tmp, &dest).map_err(|e| e.to_string())
    })();
    let _ = std::fs::remove_file(tmp);
    result
}

fn title(stamp: u32, original: u32, mapped: u32) -> bool {
    stamp == 0x6af783d4 && original == 0x0b06d000 && mapped >= original
}

pub(super) fn waiting(name: &str) -> bool {
    pending() && name.eq_ignore_ascii_case("truekeys.dll")
}

// Match the actual file, not just the module basename. A different copy must
// never receive the 0.6.3-specific initialization call.
fn check_path(module: HMODULE, expected: &Path) -> Result<(), String> {
    let mut buf = vec![0u16; 32768];
    // SAFETY: GetModuleFileNameW writes at most buf.len() code units.
    let len = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return Err("cannot resolve loaded module".into());
    }
    let actual = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]));
    if actual.canonicalize().map_err(|e| e.to_string())?
        != expected.canonicalize().map_err(|e| e.to_string())?
    {
        return Err(format!("conflicting module at {}", actual.display()));
    }
    Ok(())
}

fn existing(name: &str, expected: &Path) -> Result<Option<HMODULE>, String> {
    let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
    // SAFETY: terminated basename. This borrowed handle is only used for
    // path lookup and comparison. LoadLibraryExW owns the session reference.
    let module = unsafe { GetModuleHandleW(wide.as_ptr()) };
    if module.is_null() {
        return Ok(None);
    }
    check_path(module, expected)?;
    Ok(Some(module))
}

const ACCEPTED: [u32; 2] = [0x06791ab4, 0x564];
fn finish_setup(
    preloaded: bool,
    read: impl Fn() -> [u32; 2],
    resume: impl FnOnce() -> bool,
) -> Result<&'static str, String> {
    match read() {
        ACCEPTED => Ok(if preloaded {
            "already initialized"
        } else {
            "normal load"
        }),
        [0, 0] if preloaded => {
            if resume() && read() == ACCEPTED {
                Ok("resumed after early load")
            } else {
                Err("preloaded runtime did not recognize the title".into())
            }
        }
        [0, 0] => Err("runtime did not recognize the title".into()),
        _ => Err("unexpected TrueKeys import directory".into()),
    }
}

// SAFETY: only for the retained, path-checked, exact 0.6.3 Windows release.
// The game imports are bound and execution has not entered the game yet.
unsafe fn activate(handle: HMODULE, preloaded: bool) -> Result<&'static str, String> {
    // SAFETY: this release exports two aligned u32 values. Its synchronous
    // startup writes them before returning, only for the supported title.
    let marker = unsafe { GetProcAddress(handle, c"TRUEKEYS_IMPORT_DIR".as_ptr().cast()) }
        .ok_or("missing TrueKeys state")? as *const [u32; 2];
    let read = || unsafe { marker.read_volatile() };
    finish_setup(preloaded, read, || {
        // A second LoadLibrary cannot initialize a previously passive copy.
        // Use this release's own guarded entry so it selects the correct
        // import directory itself. Never replay an initialized instance.
        type Entry = unsafe extern "system" fn(HMODULE, u32, *mut std::ffi::c_void) -> i32;
        // SAFETY: the verified stand-in exports this exact ABI. The callback
        // only checks the title and starts the runtime once for process attach.
        unsafe {
            let Some(entry) = GetProcAddress(handle, c"truekeys_dll_main".as_ptr().cast()) else {
                return false;
            };
            let entry: Entry = std::mem::transmute(entry);
            entry(handle, 1, std::ptr::null_mut()) != 0
        }
    })
}

fn attach(
    image: &LoadedImage,
    game: &Path,
    program: &Path,
    path: &Path,
) -> Result<&'static str, String> {
    let base = image.base();
    if base == 0 || base != super::process_base() || !selected(path) {
        return Err("plugin or process changed".into());
    }
    let info = image.info();
    let mapped = mapped_image_size(base).ok_or("no mapped size")? as u32;
    if !title(info.timestamp, info.size_of_image, mapped) {
        return Err("unsupported title".into());
    }
    let previous = existing("truekeys.dll", path)?;
    let alias = program.join(ALIAS);
    existing(ALIAS, &alias)?;
    dependency(game, program)?;
    let wide: Vec<_> = path
        .canonicalize()
        .map_err(|e| e.to_string())?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    {
        let _restore = if mapped > info.size_of_image {
            patch_pe_size_of_image(base, info.size_of_image)?;
            Some(PeSizeRestore {
                base,
                mapped_size: mapped,
            })
        } else {
            None
        };
        // SAFETY: full verified plugin path, terminated. Resolve the original
        // loader only beside the native program, never from arbitrary mod folders.
        let module = unsafe {
            LoadLibraryExW(
                wide.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        if previous.is_some_and(|old| old != module) {
            return Err("TrueKeys module changed during startup".into());
        }
        check_path(module, path)?;
        existing(ALIAS, &alias)?.ok_or("FidelityFX alias missing after load")?;
        // SAFETY: the selected release and loaded paths match. Keep the
        // title compatibility guard through startup, including a late resume.
        unsafe { activate(module, previous.is_some()) }
    }
}

pub(crate) fn start(image: &LoadedImage, game: &Path, program: &Path) {
    let Some(path) = PENDING.get() else { return };
    // Keep the existing game-folder path and explicit LARP_TRUEKEYS policy.
    if larp_modman::truekeys::asked() == Some(false)
        || larp_modman::truekeys::stand_in(game).is_some()
        || (tequila_input::truekeys() && larp_modman::truekeys::asked() != Some(true))
    {
        return;
    }
    match attach(image, game, program, path) {
        Ok(mode) => {
            tequila_input::yield_to_truekeys("TrueKeys 0.6.3 in mods after import binding");
            super::truekeys::hook_lookup_after(image.base());
            super::truekeys::warn_without_pictures(game);
            tracing::info!(mode,path=%path.display(),"Mod profile truekeys active: 0.6.3 accepted the title after import binding");
        }
        Err(why) => tracing::warn!("TrueKeys: {why}; keeping Tequila input"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preloaded_starts_only_once() {
        let marker = std::cell::Cell::new([0, 0]);
        assert!(
            finish_setup(
                true,
                || marker.get(),
                || {
                    marker.set(ACCEPTED);
                    true
                }
            )
            .is_ok()
        );
        assert!(finish_setup(true, || marker.get(), || panic!("double start")).is_ok());
        assert!(finish_setup(false, || ACCEPTED, || panic!("fresh load")).is_ok());
    }
    #[test]
    fn rejected_or_foreign_state_keeps_input() {
        assert!(finish_setup(false, || [0, 0], || panic!("fresh load")).is_err());
        assert!(finish_setup(true, || [1, 2], || panic!("unknown")).is_err());
        assert!(finish_setup(true, || [0, 0], || true).is_err());
        assert!(finish_setup(true, || [0, 0], || false).is_err());
    }
    #[test]
    fn module_path_must_match() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_str().unwrap();
        assert!(existing(name, &exe).unwrap().is_some());
        assert!(existing(name, exe.parent().unwrap()).is_err());
    }
    #[test]
    fn exact_title_and_passthrough() {
        assert!(title(0x6af783d4, 0xb06d000, 0xb073000));
        assert!(!title(1, 0xb06d000, 0xb073000));
        assert!(!title(0x6af783d4, 0xb06d000, 0x1000));
        assert!(!selected(Path::new("other.dll")));
    }
    #[test]
    fn installed_files_and_dependency() {
        let Some(dir) = std::env::var_os("TQ_TRUEKEYS_TEST").map(PathBuf::from) else {
            return;
        };
        let Some(game) = std::env::var_os("TEQUILA_TEST_PROGRAM").map(PathBuf::from) else {
            return;
        };
        assert!(dir.ends_with("truekeys-fixture"));
        let game = game.parent().unwrap();
        let demo = dir.join("native");
        let bad = dir.join("unrelated");
        assert!(selected(&dir.join("truekeys.dll")));
        assert!(dependency(game, &bad).is_err());
        assert_eq!(std::fs::read(bad.join(ALIAS)).unwrap(), b"keep");
        dependency(game, &demo).unwrap();
        dependency(game, &demo).unwrap();
        assert!(matches(&game.join(SOURCE), FFX));
        assert!(matches(&demo.join(ALIAS), FFX));
    }
}
