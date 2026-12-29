//! Newly appended keys need their own tier-zero streaming references. Replacement
//! keys already have owners. Keep one handle per batch for the manager's lifetime.
//! ABI and capacity checks adapted from VISE's vise-textures (see LICENSE-VISE).
use super::POOLS;
use crate::scripthook;
use std::sync::{Mutex, Once};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::{Diagnostics::Debug::ReadProcessMemory, Threading::GetCurrentProcess};

const FIND: usize = 0x4F6_6960;
const REQUEST: usize = 0x2E_AEB0;
const LOADED: usize = 0x4E3_EE00;
const MANAGER: usize = 0x98C_C208;
const NODES: usize = 0x98C_C210;
const ENTRIES: usize = 0x98D_26A0;
const QUEUE: usize = 0x98C_C258;
const INVALID: u32 = 0x8000_0000;

#[repr(C)]
struct Keys {
    data: *const u64,
    count: u32,
}

type Find = unsafe extern "system" fn(u64) -> *const ();
type Request = unsafe extern "system" fn(*mut u32, *const Keys, u8, u8, u8);
type Loaded = unsafe extern "system" fn(u32) -> u8;

fn read<const N: usize>(address: usize) -> Option<[u8; N]> {
    let mut buf = [0; N];
    let mut got = 0;
    // SAFETY: reads only our own process into a buffer of exactly N bytes.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), address as *const _, buf.as_mut_ptr().cast(), N, &mut got) };
    (ok != 0 && got == N).then_some(buf)
}

fn word(address: usize) -> usize {
    read(address).map(usize::from_le_bytes).unwrap_or_default()
}

fn known(find: [u8; 23], request: [u8; 8], loaded: [u8; 8]) -> bool {
    let tls = &find[5..14];
    let redirected = tls[0] == 0xe8 && tls[5..] == [0x0f, 0x1f, 0x40, 0];
    find[..5] == [0x56, 0x48, 0x83, 0xec, 0x20]
        && (redirected || tls == [0x65, 0x48, 0x8b, 4, 0x25, 0x58, 0, 0, 0])
        && find[14..] == [0x48, 0x89, 0xce, 0x48, 0x8b, 0, 0x83, 0xb8, 0x20]
        && u64::from_le_bytes(request) == 0x8348_5355_5756_5641
        && u64::from_le_bytes(loaded) == 0x4804_A8D4_C105_8B48
}

fn capacity(pool: usize, needed: usize) -> bool {
    if pool == 0 {
        return false;
    }
    let Some(pair) = pool.checked_add(8).and_then(read::<16>) else {
        return false;
    };
    let limit = super::number(&pair, 4) as usize;
    let used = super::number(&pair, 8) as usize;
    limit.saturating_sub(used) >= needed
}

fn room(base: usize, owner: usize, count: usize) -> bool {
    let queue = base + QUEUE;
    word(base + 0x98C_C2C8) != 0
        && word(base + 0x98C_C2D8) != 0
        && word(queue + 8) != 0
        && word(queue + 32) != 0
        && read(queue)
            .map(usize::from_le_bytes)
            .is_some_and(|head| (head >> 32) & 0xffff != 0xffff)
        && capacity(owner, 1)
        && capacity(word(base + NODES), count)
        && capacity(word(base + ENTRIES), count)
}

#[derive(Default)]
struct State {
    checked: Option<bool>,
    last: Option<Instant>,
    owner: usize,
    handles: std::collections::BTreeMap<(&'static str, usize), (u32, bool)>,
}

impl State {
    fn select(&mut self, owner: usize) {
        if self.owner != owner {
            // Handles belong to the old instance. Never poll or release them on a new one.
            self.handles.clear();
            self.owner = owner;
        }
    }
}

pub(super) fn schedule() {
    static ONCE: Once = Once::new();
    if scripthook::hooked() {
        ONCE.call_once(|| scripthook::each_update(tick));
    }
}

fn tick() {
    static STATE: Mutex<Option<State>> = Mutex::new(None);
    let Some(pools) = POOLS.get() else { return };
    let Ok(mut guard) = STATE.try_lock() else { return };
    let state = guard.get_or_insert_with(State::default);
    if state.checked == Some(false) || state.last.is_some_and(|t| t.elapsed() < Duration::from_millis(250)) {
        return;
    }
    state.last = Some(Instant::now());
    let base = scripthook::base();
    if base == 0 {
        return;
    }
    if state.checked.is_none() {
        let valid = matches!((read(base+FIND), read(base+REQUEST), read(base+LOADED)), (Some(f),Some(r),Some(l)) if known(f,r,l));
        state.checked = Some(valid);
        if !valid {
            tracing::warn!("Native textures: unknown texture set API, skipping base mip requests");
            return;
        }
    }
    let owner = word(base + MANAGER);
    state.select(owner);
    if owner == 0 {
        return;
    }
    // SAFETY: the script hook is build gated to 1.0.2.1, the three entry points
    // above match that build's ABI and this callback runs after script update.
    let (find, request, loaded) = unsafe {
        (
            std::mem::transmute::<usize, Find>(base + FIND),
            std::mem::transmute::<usize, Request>(base + REQUEST),
            std::mem::transmute::<usize, Loaded>(base + LOADED),
        )
    };
    for (name, pool) in pools {
        let Some(Some(view)) = pool.view.get() else { continue };
        for (index, batch) in view.additions.chunks(256).enumerate() {
            let (handle, resident) = state.handles.entry((name.as_str(), index)).or_insert((INVALID, false));
            if *resident {
                continue;
            }
            if *handle & 0x1fff_ffff != 0 {
                // SAFETY: this is a live reference from the current manager.
                if unsafe { loaded(*handle) } != 0 {
                    *resident = true;
                    tracing::info!(pool=%name, count=batch.len(), "Native textures: added base mips resident");
                }
                continue;
            }
            if !room(base, owner, batch.len()) {
                continue;
            }
            let mut ids = [0u64; 256];
            for (slot, item) in ids.iter_mut().zip(batch) {
                *slot = item.2;
            }
            // SAFETY: lookup takes a key by value. Wait for directory publication
            // so the set cannot accidentally acquire the fallback texture.
            if ids[..batch.len()].iter().any(|&id| unsafe { find(id) }.is_null()) {
                continue;
            }
            let range = Keys {
                data: ids.as_ptr(),
                count: batch.len() as u32,
            };
            // SAFETY: the game copies the bounded key range synchronously. Space
            // for the set and each key was checked above. Only request tier zero.
            unsafe {
                request(handle, &range, 0, 0, 0);
            }
            if *handle & 0x1fff_ffff != 0 {
                tracing::info!(pool=%name, count=batch.len(), "Native textures: requested added base mips");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changing_manager_discards_handles_and_capacity_is_bounded() {
        let mut state = State::default();
        state.select(1);
        state.handles.insert(("test", 0), (9, true));
        state.select(1);
        assert_eq!(state.handles.len(), 1);
        state.select(2);
        assert!(state.handles.is_empty());
        let pool = [0u64, 10 << 32, 8];
        assert!(capacity(pool.as_ptr() as usize, 2));
        assert!(!capacity(pool.as_ptr() as usize, 3));
        assert!(!capacity(0, 1));
    }

    #[test]
    #[ignore = "requires TEQUILA_TEST_PROGRAM"]
    fn verifies_texture_api_and_redirected_tls() {
        let bytes = std::fs::read(std::env::var_os("TEQUILA_TEST_PROGRAM").unwrap()).unwrap();
        let image = larp_pe::ImageInfo::parse(&bytes).unwrap();
        let at = |rva: usize| &bytes[image.rva_to_file_offset(rva as u32).unwrap() as usize..];
        let mut f: [u8; 23] = at(FIND)[..23].try_into().unwrap();
        let r = at(REQUEST)[..8].try_into().unwrap();
        let l = at(LOADED)[..8].try_into().unwrap();
        assert!(known(f, r, l));
        f[5] = 0xe8;
        f[10..14].copy_from_slice(&[0x0f, 0x1f, 0x40, 0]);
        assert!(known(f, r, l));
        f[2] ^= 1;
        assert!(!known(f, r, l));
    }
}
