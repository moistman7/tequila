//! Tequila's optional client adapter for the standalone FasterMP v4 host.
//! The documented SIXM_CLIENT_DLL must be named sixm.dll. This module lives
//! under Tequila's own runtime directory, never in the player's mods folder.
//! The real client is loaded by the regular Tequila loader, in the same process.
//! ABI reference: FasterMP d590cac, crates/larp-mod-api/src/lib.rs (GPL-3.0+).
use std::ffi::{c_char, c_void, CStr};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

type Tick = extern "C" fn(*mut c_void);
type Register = extern "C" fn(Tick, *mut c_void);
type CanUnload = extern "C" fn() -> bool;
type Main = unsafe extern "C" fn(*const Api);
#[repr(C)]
#[derive(Clone, Copy)]
struct Api {
    size: u32,
    version: u32,
    log: extern "C" fn(*const c_char, *const c_char),
    on_tick: Register,
    // Preserve all opaque v4 callbacks unchanged, including data_dir.
    invoke_through_data_dir: [usize; 14],
    on_unload: Register,
    seconds_and_script_start: [usize; 2],
    bare_content: extern "C" fn(bool),
    want_text_and_typed: [usize; 2],
}
const _: () = {
    assert!(std::mem::size_of::<Api>() == 184);
    assert!(std::mem::offset_of!(Api, on_tick) == 16);
    assert!(std::mem::offset_of!(Api, on_unload) == 136);
    assert!(std::mem::offset_of!(Api, bare_content) == 160);
};

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *const c_void;
}

static HOST: OnceLock<Api> = OnceLock::new();
static CAN_UNLOAD: OnceLock<CanUnload> = OnceLock::new();
static OPEN: AtomicBool = AtomicBool::new(false);
static BARE: AtomicBool = AtomicBool::new(false);
static FIRST: Mutex<Option<Instant>> = Mutex::new(None);

fn note(text: &CStr) {
    if let Some(api) = HOST.get() {
        (api.log)(c"tequila-v7".as_ptr(), text.as_ptr());
    }
}

extern "C" fn bare(on: bool) {
    BARE.store(on, Ordering::Release);
    if let Some(api) = HOST.get() {
        (api.bare_content)(on);
    }
}

fn ready() -> bool {
    if OPEN.load(Ordering::Acquire) {
        return true;
    }
    let signal = std::env::var("TEQUILA_FMP_V7_WORLD").ok();
    // In Free Roam the client's own scripts bring the world up.
    if !BARE.load(Ordering::Acquire) {
        match signal.as_deref() {
            Some("loading") => return false,
            Some("drawn") => {
                let mut first = FIRST.lock().unwrap_or_else(|e| e.into_inner());
                if first.get_or_insert_with(Instant::now).elapsed() < Duration::from_millis(750) {
                    return false;
                }
            }
            _ => {}
        }
    }
    if !OPEN.swap(true, Ordering::AcqRel) {
        note(c"client ticks enabled");
    }
    true
}

struct Callback(Tick, *mut c_void);

extern "C" fn forward(ctx: *mut c_void) {
    if ready() {
        // SAFETY: this registration stays live until the host calls retire
        // between ticks. Pass the original opaque context back unchanged.
        let callback = unsafe { &*ctx.cast::<Callback>() };
        (callback.0)(callback.1);
    }
}

extern "C" fn retire(ctx: *mut c_void) {
    // SAFETY: registered once with this Box. The host stops ticks before unload.
    unsafe { drop(Box::from_raw(ctx.cast::<Callback>())) };
}

extern "C" fn register(tick: Tick, user: *mut c_void) {
    if let Some(api) = HOST.get() {
        let ctx = Box::into_raw(Box::new(Callback(tick, user))).cast();
        (api.on_unload)(retire, ctx);
        (api.on_tick)(forward, ctx);
    }
}

#[no_mangle]
pub extern "C" fn larp_mod_can_unload() -> bool {
    CAN_UNLOAD.get().is_none_or(|f| f())
}

/// SAFETY: the standalone host supplies a v4 table for the life of the module.
#[no_mangle]
pub unsafe extern "C" fn larp_mod_main(ptr: *const u32) {
    // Check the header before reading the rest of the table.
    if ptr.is_null() || unsafe { *ptr != 184 || *ptr.add(1) != 4 } {
        return;
    }
    let mut api = unsafe { *ptr.cast::<Api>() };
    if HOST.set(api).is_err() {
        return;
    }
    let Some(dir) = std::env::var_os("TEQUILA_FMP_PAIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    else {
        return note(c"missing Tequila client directory");
    };
    let path = dir.join("sixm.dll");
    // The host sets LARP_MODS to its scan folder. The client must see its
    // normal location for its own settings and update checks. Windows only.
    std::env::set_var("LARP_MODS", &dir);
    std::env::set_var("SIXM_CLIENT_DLL", &path);
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let start = Instant::now();
    let module = loop {
        // SAFETY: absolute, terminated path. Tequila retains this module
        // for the process lifetime, as it does for other enabled mods.
        let handle = unsafe { GetModuleHandleW(wide.as_ptr()) };
        if !handle.is_null() {
            break handle;
        }
        if start.elapsed() >= Duration::from_secs(3) {
            return note(c"original sixm.dll not loaded by Tequila");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    // SAFETY: the two named FasterMP API exports have the v4 signatures.
    let entry = unsafe { GetProcAddress(module, c"larp_mod_main".as_ptr()) };
    if entry.is_null() || entry == larp_mod_main as *const c_void {
        return note(c"original client entry unavailable");
    }
    let unload = unsafe { GetProcAddress(module, c"larp_mod_can_unload".as_ptr()) };
    if !unload.is_null() {
        let _ = CAN_UNLOAD.set(unsafe { std::mem::transmute::<*const c_void, CanUnload>(unload) });
    }
    // A private copy only. Neither upstream module nor the host table is written.
    api.on_tick = register;
    api.bare_content = bare;
    let main = unsafe { std::mem::transmute::<*const c_void, Main>(entry) };
    note(c"original client ready, Tequila managing startup");
    unsafe { main(Box::leak(Box::new(api))) };
}
