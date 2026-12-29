//! Options that call the title's own code directly, where no script function
//! does the job: the story wallet and the title's cheat vehicles. Every place
//! is the one 1.0.2.1 has, and is used only once its code bytes match
//! ([`check`]); a place that doesn't match leaves its options doing nothing.
//! Pointers read out of the title's memory go through `ReadProcessMemory`, so
//! a bad one only fails.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::{Ctx, N, Thread, call, ent};

/// The local player's ped (a global the title's code reads everywhere).
const PLAYER_PED: usize = 0xab5_6e38;
/// `(ped id) -> inventory owner`; the story wallet is at +0x198 of it.
const INVENTORY_OWNER: usize = 0x50a_b0d0;
const INVENTORY_OWNER_CODE: &str = "48 83 EC 28 E8 ?? ?? ?? ?? 48 85 C0 74 09 48 8B 40 18 48 83 C4 28 C3";
const WALLET_AT: usize = 0x198;
/// `(wallet, &transaction, kind, amount, reason, &flag)`: a transaction id
/// other than the "none" one back means the money went in.
const ADD_CASH: usize = 0x11f_c930;
const ADD_CASH_CODE: &str = "4D 85 C9 0F 8F ?? ?? ?? ?? 8B 05 41 04 94 09 89 02 C3";
const NO_TRANSACTION: usize = 0xab3_cd80;
const CASH_KIND: u32 = 0x7c40_7083;
const CASH_REASON: u32 = 0xbc94_03c8;
/// The weapon inventory's add (`(weapons, &transaction, &desc, &callbacks)`; the weapons are
/// the inventory's at +0x190). The desc: 1 at +0x28 and +0x2c, the weapon id at +0x64, the
/// inventory it goes to at +0x6c (0: where the title puts it, which is on the character,
/// on the wheel, with its ammo), the reason at +0x70, the slot hash at +0x78 and 2 at +0x7c.
const WEAPON_ADD: usize = 0x2ee_4c60;
const WEAPON_ADD_CODE: &str = "41 57 41 56 41 55 41 54 56 57 55 53 48 81 EC D8 00 00 00";
/// Its ammo add: `(weapons, &transaction, weapon id, amount i64, reason)`, the ammo the weapon
/// takes; the title caps the amount at what the weapon can carry.
const AMMO_ADD: usize = 0x2ee_4ff0;
const AMMO_ADD_CODE: &str = "41 56 56 57 53 48 83 EC 38 48 89 CB 44 89 C1 4C 89 CE";
/// The ammo given with a weapon: more than any carries, so each is filled.
const AMMO: i64 = 999;
/// The reason the title's loadouts give with (`joaat("LoadOut")`).
const LOADOUT_REASON: u32 = 0x0665_32dd;
/// A character's inventory from its id (`[ped + 0x9c]`), as the title's own give finds it.
const INVENTORY_OF: usize = 0x4dd_470;
const INVENTORY_OF_CODE: &str = "48 83 EC 28 E8 17 00 00 00 48 85 C0 74 09 48 8B 40 18 48 83 C4 28 C3";
const WEAPONS_AT: usize = 0x190;
/// The reason the title adds a weapon with, and its slot hash.
const WEAPON_REASON: u32 = 0xbc94_03c8;
const WEAPON_SLOT: u32 = 0xa121_2100;
/// The cheat dispatcher; its handler table is found from it (`lea rcx, [table]`
/// 27 bytes in).
const CHEAT_DISPATCH: usize = 0x301_35f0;
const CHEAT_DISPATCH_CODE: &str =
    "8B 01 48 8D 48 F0 48 83 F9 03 73 0C 48 8D 0D ?? ?? ?? ?? 80 34 08 01 C3 48 8D 0D ?? ?? ?? ?? 48 FF 24 C1";
/// A vehicle cheat's handler: `sub rsp, 28h; mov rcx, <model key>; call <spawn>`.
const VEHICLE_CHEAT_CODE: &str = "48 83 EC 28 48 B9 ?? ?? ?? ?? ?? ?? ?? ?? E8";
/// The spawn function's start, and the calls in it this module makes itself, at their
/// offsets: the model's index from its key, a load request of the model, whether the
/// request's model is in, and the request's release. The spawn function gives up when the
/// model is not in yet, so the model is asked for and held here until it is.
const SPAWN_CODE: &str = "56 48 81 EC E0 07 00 00";
const SPAWN_CALLS: [usize; 4] = [0x22, 0x81, 0x89, 0x251];
/// The index the lookup leaves for a key it doesn't know.
const NO_INDEX: u32 = 0x3f_ffff;
/// How long a model is waited for.
const LOAD_WAIT: Duration = Duration::from_secs(10);
/// How long a spawned vehicle is looked for near the player.
const SPAWN_LOOK: Duration = Duration::from_secs(10);
const SPAWN_REACH: f32 = 30.0;
/// GET_CLOSEST_VEHICLE's flags as the title's scripts pass them (0 faults).
const CLOSEST_FLAGS: u64 = 70;

/// The amounts the cash actions add.
pub(super) const CASH: [(&str, u64); 3] = [("add_cash_10k", 10_000), ("add_cash_100k", 100_000), ("add_cash_1m", 1_000_000)];

static CHECKED: AtomicBool = AtomicBool::new(false);
static CASH_OK: AtomicBool = AtomicBool::new(false);
static WEAPONS_OK: AtomicBool = AtomicBool::new(false);
static CHEATS_OK: AtomicBool = AtomicBool::new(false);

/// A vehicle asked for: its model held until it is in, then looked for until it shows up
/// near the player.
pub(super) struct Spawning {
    key: u64,
    /// The model's load request (the title writes a small handle in it), while it loads.
    request: Option<Box<[u64; 4]>>,
    /// The vehicle the player was in and the one nearest them when it was made: a vehicle
    /// other than these that turns up is the new one, whatever its model reads.
    before: (Option<[u64; 2]>, Option<[u64; 2]>),
    logged: bool,
    until: Instant,
    next: Instant,
}

/// The spawn function and the four it calls (`SPAWN_CALLS`' order).
#[derive(Clone, Copy)]
struct Spawner {
    spawn: usize,
    index_of: usize,
    request: usize,
    loaded: usize,
    release: usize,
}

pub(super) fn base() -> usize {
    crate::scripthook::base()
}

/// Reads `T` from the title's memory; `None` when it can't be read.
pub(super) fn read<T: Copy + Default>(at: usize) -> Option<T> {
    if at < 0x10000 {
        return None;
    }
    let mut v = T::default();
    let mut got = 0usize;
    // SAFETY: a read of our own process; a bad address only fails.
    let ok = unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory(
            windows_sys::Win32::System::Threading::GetCurrentProcess(),
            at as *const _,
            (&raw mut v).cast(),
            size_of::<T>(),
            &mut got,
        )
    };
    (ok != 0 && got == size_of::<T>()).then_some(v)
}

pub(super) fn plausible(p: usize) -> bool {
    (0x10000..0x7fff_ffff_0000).contains(&p) && p.is_multiple_of(8)
}

/// Whether the image has `pattern` (hex bytes, `??` any) at `rva`.
pub(super) fn code_at(rva: usize, pattern: &str) -> bool {
    let b = base();
    b != 0
        && pattern.split_whitespace().enumerate().all(|(i, t)| {
            t == "??" || (u8::from_str_radix(t, 16).ok().is_some_and(|want| read::<u8>(b + rva + i) == Some(want)))
        })
}

/// Checks every place once the update is hooked.
fn check() {
    if CHECKED.load(Ordering::Relaxed) || base() == 0 {
        return;
    }
    CHECKED.store(true, Ordering::Relaxed);
    CASH_OK.store(code_at(ADD_CASH, ADD_CASH_CODE) && code_at(INVENTORY_OWNER, INVENTORY_OWNER_CODE), Ordering::Relaxed);
    WEAPONS_OK.store(
        code_at(WEAPON_ADD, WEAPON_ADD_CODE) && code_at(AMMO_ADD, AMMO_ADD_CODE) && code_at(INVENTORY_OF, INVENTORY_OF_CODE),
        Ordering::Relaxed,
    );
    CHEATS_OK.store(code_at(CHEAT_DISPATCH, CHEAT_DISPATCH_CODE) && spawner().is_some(), Ordering::Relaxed);
    tracing::info!(cash = CASH_OK.load(Ordering::Relaxed), vehicles = CHEATS_OK.load(Ordering::Relaxed), "trainer: direct options");
}

/// The spawn function the vehicle cheats all call (`None` unless at least two handlers
/// agree on it and its code is as 1.0.2.1 has it), and the functions it calls.
fn spawner() -> Option<Spawner> {
    let b = base();
    let disp = b + CHEAT_DISPATCH;
    let table = (disp + 31).wrapping_add_signed(read::<i32>(disp + 27)? as isize);
    let size = crate::scripthook::image_size(b);
    let (mut target, mut n) = (0usize, 0usize);
    for i in 0..16 {
        let h = read::<usize>(table + i * 8)?;
        if h < b || h + 19 > b + size || !code_at(h - b, VEHICLE_CHEAT_CODE) {
            continue;
        }
        let to = (h + 19).wrapping_add_signed(read::<i32>(h + 15)? as isize);
        if target != 0 && to != target {
            return None;
        }
        target = to;
        n += 1;
    }
    if n < 2 || target < b || target >= b + size || !code_at(target - b, SPAWN_CODE) {
        return None;
    }
    let mut calls = [0usize; 4];
    for (to, at) in calls.iter_mut().zip(SPAWN_CALLS) {
        let site = target + at;
        if read::<u8>(site)? != 0xe8 {
            return None;
        }
        *to = (site + 5).wrapping_add_signed(read::<i32>(site + 1)? as isize);
        if *to < b || *to >= b + size {
            return None;
        }
    }
    Some(Spawner { spawn: target, index_of: calls[0], request: calls[1], loaded: calls[2], release: calls[3] })
}

/// Asks for a vehicle of model `key` (one of `super::vehicles::CLASSES`): its model is
/// asked to load, and the vehicle made once it is in ([`frame`]).
pub(super) fn spawn(t: &mut Thread, key: u64) -> &'static str {
    check();
    let Some(sp) = CHEATS_OK.load(Ordering::Relaxed).then(spawner).flatten() else { return "trainer.done.not_matched" };
    if let Some(old) = t.spawning.take() {
        release(sp, old.request);
    }
    super::set_spawn_stage(None);
    // The tracker types looked for meanwhile, if they aren't known yet.
    super::tracker::keys_known();
    let mut index = NO_INDEX;
    // SAFETY: the functions the title's own spawn calls, found through its checked code,
    // called as it calls them; on the script thread.
    let index_of: extern "system" fn(u64, *mut u32, u64) = unsafe { std::mem::transmute(sp.index_of) };
    index_of(key, &mut index, 0);
    if !index & NO_INDEX == 0 {
        return "trainer.done.no_model";
    }
    let mut request = Box::new([0u64; 4]);
    // SAFETY: as above.
    let ask: extern "system" fn(*mut u64, u32) -> usize = unsafe { std::mem::transmute(sp.request) };
    ask(request.as_mut_ptr(), index);
    let now = Instant::now();
    t.spawning = Some(Spawning { key, request: Some(request), before: (None, None), logged: false, until: now + LOAD_WAIT, next: now });
    super::set_spawn_stage(Some(super::SpawnStage::Loading));
    "trainer.done.spawning"
}

/// The vehicle nearest the player (within [`SPAWN_REACH`]).
pub(super) fn nearest(c: &Ctx) -> Option<[u64; 2]> {
    let at = ent(N::GetEntityCoords, c.ped, &[0])?;
    closest_to([at[0], at[1]], SPAWN_REACH)
}

/// Where the title's spawn may have put a vehicle, as offsets from the player (right,
/// forward, up): searched when the vehicle nearest the player is one that was there before.
const AROUND: [[f32; 3]; 6] = [[0.0, 5.0, 0.0], [0.0, 10.0, 0.0], [4.0, 4.0, 0.0], [-4.0, 4.0, 0.0], [0.0, -5.0, 0.0], [0.0, 5.0, 4.0]];
/// The reach of each [`AROUND`] search.
const AROUND_REACH: f32 = 6.0;

/// The vehicle nearest a point (a packed vector, as GET_ENTITY_COORDS gives it).
fn closest_to(at: [u64; 2], reach: f32) -> Option<[u64; 2]> {
    guard_closest_filter();
    IN_CLOSEST.with(|f| f.set(true));
    let r = call(N::GetClosestVehicle, &[at[0], at[1], super::f(reach), 0, CLOSEST_FLAGS]);
    IN_CLOSEST.with(|f| f.set(false));
    let r = r?;
    (r[0] != 0).then_some([r[0], r[1]])
}

/// A read in GET_CLOSEST_VEHICLE's per-vehicle filter (1.0.2.1) of a
/// vehicle's model info, looked up by its id with no null check. A vehicle
/// whose id no longer resolves (one being taken away) faulted there, and
/// with it the game, as the trainer looked for the vehicle nearest the
/// player before a spawn. Only while [`closest_to`] runs on this thread, a
/// fault at that instruction ends the filter at its own "not this vehicle"
/// exit instead.
struct Unchecked {
    /// The faulting instruction and the code from it on.
    fault: usize,
    code: &'static str,
    /// The filter's "no" exit, in the same frame as the fault.
    reject: usize,
    reject_code: &'static str,
    /// The register the lookup's result is in, null at the fault.
    info: fn(&windows_sys::Win32::System::Diagnostics::Debug::CONTEXT) -> u64,
}

const UNCHECKED: [Unchecked; 2] = [
    // Of the vehicle itself (a player's log, 2026-12-16: read of 0x650):
    // `mov rax, [rax+0x650]`, `movsxd rcx, [rax+0x10]`; the exit
    // `xor edi, edi; mov eax, edi; add rsp, 0x28; pop ...`.
    Unchecked {
        fault: 0x4be_bb60,
        code: "48 8B 80 50 06 00 00 48 63 48 10",
        reject: 0x4be_bbb1,
        reject_code: "31 FF 89 F8 48 83 C4 28 5B 5D 5F 5E C3",
        info: |c| c.Rax,
    },
    // Before the walk over its seats (a player's log, 2026-12-17: read of
    // 0x8): `mov rcx, [r14+8]; call ...; cmp ebx, eax`; the exit
    // `xor ebp, ebp; mov eax, ebp; add rsp, 0x78; pop ...`.
    Unchecked {
        fault: 0x4aa_d563,
        code: "49 8B 4E 08 E8 14 8D 30 00 39 C3 0F 83",
        reject: 0x4aa_d5e9,
        reject_code: "31 ED 89 E8 48 83 C4 78 5B 5D 5F 5E 41 5C 41 5D 41 5E 41 5F C3",
        info: |c| c.R14,
    },
];
/// Which of [`UNCHECKED`] this image has, as 1.0.2.1 has them (a bit each).
static UNCHECKED_OK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Where a fault at `rva` resumes, if it is one of [`UNCHECKED`] that `ok`
/// has the bit of, with its lookup's result null.
fn rejected_at(ok: u32, rva: usize, ctx: &windows_sys::Win32::System::Diagnostics::Debug::CONTEXT) -> Option<usize> {
    let (i, u) = UNCHECKED.iter().enumerate().find(|(_, u)| u.fault == rva)?;
    (ok & 1 << i != 0 && (u.info)(ctx) == 0).then_some(u.reject)
}

thread_local! {
    static IN_CLOSEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn guard_closest_filter() {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
    };
    unsafe extern "system" fn skip_vehicle(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes the exception being dispatched and its context.
        let (r, ctx) = unsafe { (&*(*info).ExceptionRecord, &mut *(*info).ContextRecord) };
        let b = base();
        if b == 0
            || r.ExceptionCode != EXCEPTION_ACCESS_VIOLATION as NTSTATUS
            || !IN_CLOSEST.try_with(|f| f.get()).unwrap_or(false)
        {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let rva = (r.ExceptionAddress as usize).wrapping_sub(b);
        let Some(reject) = rejected_at(UNCHECKED_OK.load(Ordering::Relaxed), rva, ctx) else {
            return EXCEPTION_CONTINUE_SEARCH;
        };
        let n = SKIPPED.fetch_add(1, Ordering::Relaxed) + 1;
        if n <= 4 {
            tracing::warn!(n, at = format_args!("{rva:#x}"), "trainer: a vehicle near the player has no model info; left out of the nearest-vehicle search");
        }
        ctx.Rip = (b + reject) as u64;
        EXCEPTION_CONTINUE_EXECUTION
    }
    static SKIPPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let ok = UNCHECKED.iter().enumerate().filter(|(_, u)| code_at(u.fault, u.code) && code_at(u.reject, u.reject_code));
        let ok = ok.fold(0, |all, (i, _)| all | 1 << i);
        UNCHECKED_OK.store(ok, Ordering::Relaxed);
        if ok != 0 {
            // SAFETY: a handler that only acts on a fault at a checked
            // instruction, during the trainer's own call on this thread, and
            // resumes at the same function's exit with the frame as it is there.
            unsafe { AddVectoredExceptionHandler(1, Some(skip_vehicle)) };
        }
    });
}

fn release(sp: Spawner, request: Option<Box<[u64; 4]>>) {
    if let Some(mut r) = request {
        // SAFETY: as in `spawn`.
        let let_go: extern "system" fn(*mut u64) = unsafe { std::mem::transmute(sp.release) };
        let_go(r.as_mut_ptr());
    }
}

/// Adds `amount` to the played character's story wallet.
fn add_cash(amount: u64) -> &'static str {
    let b = base();
    let Some(ped) = read::<usize>(b + PLAYER_PED).filter(|&p| plausible(p)) else { return "trainer.done.not_done" };
    let Some(id) = read::<u32>(ped + 0x9c).filter(|id| id & 0x1ffff != 0x1ffff) else { return "trainer.done.not_done" };
    // SAFETY: checked by its code bytes; on the script thread, as the title calls it.
    let owner_of: extern "system" fn(u32) -> usize = unsafe { std::mem::transmute(b + INVENTORY_OWNER) };
    let owner = owner_of(id);
    if !plausible(owner) {
        return "trainer.done.no_wallet";
    }
    let Some(wallet) = read::<usize>(owner + WALLET_AT).filter(|&w| plausible(w)) else { return "trainer.done.no_wallet" };
    let Some(none) = read::<u32>(b + NO_TRANSACTION) else { return "trainer.done.not_done" };
    let (mut done, mut flag) = (none, 0u8);
    // SAFETY: as above.
    let add: extern "system" fn(usize, *mut u32, u32, u64, u32, *mut u8) = unsafe { std::mem::transmute(b + ADD_CASH) };
    add(wallet, &mut done, CASH_KIND, amount, CASH_REASON, &mut flag);
    if done == none { "trainer.done.wallet_refused" } else { "trainer.done.cash_added" }
}

/// Gives weapon `id` (one of `super::weapons::CLASSES`) to the played character, with its
/// ammo: added to their weapon inventory as the title adds one.
pub(super) fn give_weapon(id: u32) -> &'static str {
    check();
    if !WEAPONS_OK.load(Ordering::Relaxed) {
        return "trainer.done.not_matched";
    }
    match add_weapon(id) {
        Some(true) => "trainer.done.weapon_given",
        Some(false) => "trainer.done.weapon_refused",
        None => "trainer.done.not_done",
    }
}

/// Adds weapon `id` to the player's weapon inventory; `None` when there is no player or
/// inventory to add it to, else whether the title took it.
fn add_weapon(id: u32) -> Option<bool> {
    let b = base();
    let ped = read::<usize>(b + PLAYER_PED).filter(|&p| plausible(p))?;
    let pid = read::<u32>(ped + 0x9c).filter(|id| id & 0x1ffff != 0x1ffff)?;
    let none = read::<u32>(b + NO_TRANSACTION)?;
    // SAFETY: checked by its code bytes; the title's own give calls it with the ped's id.
    let inventory_of: extern "system" fn(u32) -> usize = unsafe { std::mem::transmute(b + INVENTORY_OF) };
    let inventory = inventory_of(pid);
    if !plausible(inventory) {
        return None;
    }
    #[repr(C, align(16))]
    struct Desc([u8; 0x90]);
    #[repr(C, align(16))]
    struct Callbacks([u8; 0x110]);
    let mut desc = Desc([0; 0x90]);
    for (at, v) in [(0x28, 1), (0x2c, 1), (0x64, id), (0x70, WEAPON_REASON), (0x78, WEAPON_SLOT), (0x7c, 2)] {
        desc.0[at..at + 4].copy_from_slice(&u32::to_le_bytes(v));
    }
    // Empty callbacks: none is called.
    let callbacks = Callbacks([0; 0x110]);
    let mut transaction = none;
    // SAFETY: checked by its code bytes; on the script thread, with the arguments the title's
    // own callers pass.
    let add: extern "system" fn(usize, *mut u32, *const Desc, *const Callbacks) = unsafe { std::mem::transmute(b + WEAPON_ADD) };
    add(inventory + WEAPONS_AT, &mut transaction, &desc, &callbacks);
    let given = transaction != none;
    // Its ammo, filled (a full weapon takes none).
    // SAFETY: checked by its code bytes; on the script thread, on the same weapons.
    let add_ammo: extern "system" fn(usize, *mut u32, u32, i64, u32) = unsafe { std::mem::transmute(b + AMMO_ADD) };
    let mut transaction = none;
    add_ammo(inventory + WEAPONS_AT, &mut transaction, id, AMMO, LOADOUT_REASON);
    let ammo = transaction != none;
    tracing::info!(weapon = format_args!("{id:#x}"), given, ammo, "trainer: weapon given");
    Some(given || ammo)
}

/// How far the road may be for a spawned vehicle to be put on it (else it stays in front).
const ROAD_NEAR: f32 = 60.0;

/// Remove tracker asked for while the trackers were still being looked for.
static UNTRACK_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How long the trackers of a vehicle just spawned are tried to be taken off.
const UNTRACK_FOR: Duration = Duration::from_secs(60);

/// Each update after a spawn: its trackers off, once the player is in it and the tracker
/// types are known.
pub(super) fn untrack(t: &mut Thread, now: Instant) {
    if UNTRACK_ASKED.swap(false, std::sync::atomic::Ordering::Relaxed) {
        t.untrack = Some((now + UNTRACK_FOR, now));
    }
    let Some((until, next)) = t.untrack else { return };
    if now < next {
        return;
    }
    t.untrack = Some((until, now + Duration::from_millis(500)));
    match super::tracker::remove() {
        super::tracker::Removed::Later | super::tracker::Removed::NoVehicle if now < until => {}
        r => {
            t.untrack = None;
            if let super::tracker::Removed::Done(n) = r {
                tracing::info!(n, "trainer: the vehicle's trackers taken off");
                super::note("trainer.done.tracker_removed".to_owned());
            }
        }
    }
}

/// An action of this module; `None` when `key` isn't one of them.
pub(super) fn run(key: &str) -> Option<&'static str> {
    if key == "remove_tracker" {
        return Some(match super::tracker::remove() {
            super::tracker::Removed::Done(_) => "trainer.done.tracker_removed",
            // Taken off once the trackers are found (the update keeps trying, as after a spawn).
            super::tracker::Removed::Later => {
                UNTRACK_ASKED.store(true, std::sync::atomic::Ordering::Relaxed);
                "trainer.done.tracker_looking"
            }
            super::tracker::Removed::None => "trainer.done.no_tracker",
            super::tracker::Removed::NoVehicle => "trainer.done.no_vehicle",
            super::tracker::Removed::NotMatched => "trainer.done.not_matched",
        });
    }
    if let Some(&(_, amount)) = CASH.iter().find(|(k, _)| *k == key) {
        check();
        return Some(if CASH_OK.load(Ordering::Relaxed) { add_cash(amount) } else { "trainer.done.not_matched" });
    }
    None
}

/// Each update while a vehicle is asked for: once it is near the player, it
/// is made theirs (not stolen, nothing reported) and they are put in it.
pub(super) fn frame(t: &mut Thread, c: &Ctx, now: Instant) {
    let Some(s) = t.spawning.as_mut() else { return };
    if now < s.next {
        return;
    }
    s.next = now + Duration::from_millis(300);
    if s.request.is_some() {
        let Some(sp) = spawner() else {
            t.spawning = None;
            return;
        };
        let request = s.request.as_mut().map_or(std::ptr::null_mut(), |r| r.as_mut_ptr());
        // SAFETY: as in `spawn`.
        let loaded: extern "system" fn(*mut u64) -> u8 = unsafe { std::mem::transmute(sp.loaded) };
        if loaded(request) == 0 {
            if now >= s.until {
                let r = s.request.take();
                t.spawning = None;
                release(sp, r);
                super::set_spawn_stage(None);
                tracing::info!("trainer: the vehicle's model did not load in time");
                super::note("trainer.done.no_load".to_owned());
            }
            return;
        }
        // In: the title's own spawn now makes it in front of the player.
        // SAFETY: as in `spawn`.
        let make: extern "system" fn(u64) = unsafe { std::mem::transmute(sp.spawn) };
        s.before = (c.veh, nearest(c));
        make(s.key);
        let r = s.request.take();
        release(sp, r);
        s.until = now + SPAWN_LOOK;
        super::set_spawn_stage(Some(super::SpawnStage::Placing));
        tracing::info!("trainer: the vehicle's model is in; spawned");
        return;
    }
    let model = |v: [u64; 2]| ent(N::GetEntityModel, v, &[]).map_or(0, |r| r[0]);
    let near = nearest(c);
    if !s.logged {
        s.logged = true;
        tracing::info!(
            key = format_args!("{:#x}", s.key),
            in_model = format_args!("{:#x}", c.veh.map_or(0, model)),
            near_model = format_args!("{:#x}", near.map_or(0, model)),
            new_seat = c.veh.is_some() && c.veh != s.before.0,
            new_near = near.is_some() && near != s.before.1,
            "trainer: looking for the spawned vehicle"
        );
    }
    // Of its model first; else new since it was made (the vehicle the player is in, then
    // the nearest). Never one that was there before the spawn: a saved car of the same
    // model parked nearest was taken for the new one, moved under the player, and the new
    // one left in the air (a player, 2026-12-17).
    let old = |v: &[u64; 2]| Some(*v) == s.before.0 || Some(*v) == s.before.1;
    let found = [c.veh, near]
        .into_iter()
        .flatten()
        .find(|v| model(*v) == s.key && !old(v))
        // The nearest is one that was there before (a saved car of the same model, driven
        // just before): search around the player for a new one of the model.
        .or_else(|| {
            AROUND.iter().find_map(|o| {
                let at = ent(N::GetOffsetFromEntityInWorldCoords, c.ped, &super::v3(*o))?;
                closest_to([at[0], at[1]], AROUND_REACH).filter(|v| model(*v) == s.key && !old(v))
            })
        })
        .or_else(|| c.veh.filter(|v| Some(*v) != s.before.0))
        .or_else(|| near.filter(|v| Some(*v) != s.before.1));
    let Some(v) = found else {
        if now >= s.until {
            t.spawning = None;
            super::set_spawn_stage(None);
            tracing::info!("trainer: the spawned vehicle was not found near the player");
            super::note("trainer.done.spawn_not_found".to_owned());
        }
        return;
    };
    // The title's spawn leaves it up in the air, its physics asleep: on the road nearest the
    // player (when one is near), on its wheels, woken, and nudged down so that it lands.
    if let Some(home) = super::more::coords(c.ped)
        && let Some(n) = super::more::road_node(home)
        && (n[0] - home[0]).hypot(n[1] - home[1]) < ROAD_NEAR
    {
        super::put(v, [n[0], n[1], n[2] + 0.5]);
    }
    ent(N::SetVehicleOnGroundProperly, v, &[0, 0, 0]);
    ent(N::FreezeEntityPosition, v, &[0]);
    let down = super::v3([0.0, 0.0, -1.5]);
    ent(N::SetEntityVelocity, v, &[down[0], down[1]]);
    ent(N::SetVehicleIsStolen, v, &[0]);
    ent(N::SetVehicleHasBeenOwnedByPlayer, v, &[1]);
    ent(N::SetVehicleInfluencesWantedLevel, v, &[0]);
    call(N::CancelAllPoliceReports, &[]);
    if c.veh != Some(v) {
        call(N::SetPedIntoVehicle, &[c.ped[0], c.ped[1], v[0], v[1], u64::MAX]);
    }
    t.spawning = None;
    t.untrack = Some((now + UNTRACK_FOR, now));
    super::set_spawn_stage(None);
    tracing::info!("trainer: the spawned vehicle is the player's");
    super::note("trainer.done.spawned".to_owned());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every script function and every place of 1.0.2.1's that the trainer uses is in the game's program where the tables say.
    #[test]
    #[ignore = "needs the game's program (TEQUILA_TEST_PROGRAM)"]
    fn every_place_is_the_programs() {
        let file = std::fs::read(std::env::var("TEQUILA_TEST_PROGRAM").unwrap()).unwrap();
        let info = larp_pe::ImageInfo::parse(&file).unwrap();
        let mut image = vec![0u8; info.size_of_image as usize];
        image[..0x1000].copy_from_slice(&file[..0x1000]);
        for section in &info.sections {
            let (from, len) = (section.file_offset as usize, section.file_size.min(section.virtual_size) as usize);
            let len = len.min(file.len().saturating_sub(from));
            if len > 0 {
                image[section.rva as usize..][..len].copy_from_slice(&file[from..][..len]);
            }
        }
        let base = image.as_ptr() as usize;
        assert!(crate::scripthook::begins_as_known(&image));
        // The table of the cheats' handlers has addresses, which go with where the program is.
        let to = i32::from_le_bytes(image[CHEAT_DISPATCH + 27..][..4].try_into().unwrap());
        let table = (CHEAT_DISPATCH + 31).wrapping_add_signed(to as isize);
        for row in image[table..][..8 * 64].chunks_exact_mut(8) {
            let at = u64::from_le_bytes((&*row).try_into().unwrap()).wrapping_sub(info.image_base);
            if at < u64::from(info.size_of_image) {
                row.copy_from_slice(&(base as u64 + at).to_le_bytes());
            }
        }
        crate::scripthook::pretend(base);
        let missing: Vec<_> = super::super::TABLE.iter().filter(|n| !crate::scripthook::check(std::slice::from_ref(n))).collect();
        assert!(missing.is_empty(), "{missing:x?}");
        check();
        let found = [&CASH_OK, &WEAPONS_OK, &CHEATS_OK].map(|ok| ok.load(Ordering::Relaxed));
        assert_eq!(found, [true; 3], "the wallet, the weapons, the vehicles");
        assert!(UNCHECKED.iter().all(|u| code_at(u.fault, u.code) && code_at(u.reject, u.reject_code)));
        assert!(super::super::WIND_VECTOR_CODE.iter().all(|&(rva, code)| code_at(rva, code)));
        assert!(crate::engine::cutscene_bars::is_in(&image));
        // Nothing ran, so the title has no table of a cutscene's states yet, and is not asked for one.
        assert_eq!(super::super::cutscene_states_at(&image[super::super::CUTSCENE_STATES..][..32], super::super::CUTSCENE_STATES), Some(0xa9e_cae0));
        assert!(!super::super::cutscenes_set_up());
        assert_eq!(super::super::call(super::super::N::IsCutscenePlaying, &[]), None);
    }

    #[test]
    fn only_a_null_lookup_at_a_checked_place_is_stepped_over() {
        use windows_sys::Win32::System::Diagnostics::Debug::CONTEXT;
        let ctx = |rax, r14| CONTEXT { Rax: rax, R14: r14, ..Default::default() };
        let at = super::rejected_at;
        assert_eq!(at(3, 0x4be_bb60, &ctx(0, 9)), Some(0x4be_bbb1));
        assert_eq!(at(3, 0x4aa_d563, &ctx(9, 0)), Some(0x4aa_d5e9));
        // The lookup gave something: another fault, left alone.
        assert_eq!(at(3, 0x4be_bb60, &ctx(9, 0)), None);
        assert_eq!(at(3, 0x4aa_d563, &ctx(0, 9)), None);
        // Code that isn't 1.0.2.1's, or another place.
        assert_eq!(at(1, 0x4aa_d563, &ctx(9, 0)), None);
        assert_eq!(at(2, 0x4be_bb60, &ctx(0, 9)), None);
        assert_eq!(at(3, 0x4aa_d567, &ctx(0, 0)), None);
    }

    #[test]
    fn the_actions_are_named_and_counted() {
        assert_eq!(super::CASH.len(), 3);
        assert!(super::plausible(0x1_4000_0000) && !super::plausible(0x1_4000_0001) && !super::plausible(8));
    }
}
