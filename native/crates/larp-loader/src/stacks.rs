//! Where every thread is: `LARP_STACKS=<seconds>[,<seconds>...]` logs
//! each thread's unwound stack as `module+rva` that many seconds after
//! [`dump_stacks_on_schedule`], to find what a title waits on.

use std::ffi::c_void;
use std::io::Write;

use windows_sys::Wdk::System::Threading::{
    NtQueryInformationThread, ThreadBasicInformation, ThreadQuerySetWin32StartAddress,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LocalFree, NTSTATUS, STATUS_NO_MORE_ENTRIES, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, CONTEXT_FULL_AMD64, GetThreadContext, RtlLookupFunctionEntry,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, GetThreadDescription, GetThreadId,
    OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION,
    THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME, THREAD_SYNCHRONIZE, WaitForSingleObject,
};

use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;

use crate::crash::{MAX_FRAMES, locate, unwind_into, within_limits};

/// Reads `LARP_STACKS` and, if set, starts a thread that logs every
/// thread's stack at each listed time (seconds from now).
pub fn dump_stacks_on_schedule() {
    let Ok(list) = std::env::var("LARP_STACKS") else {
        return;
    };
    let mut times: Vec<f64> = list
        .split(',')
        .filter_map(|t| t.trim().parse().ok())
        .collect();
    times.sort_by(f64::total_cmp);
    let start = std::time::Instant::now();
    std::thread::spawn(move || {
        for t in times {
            let at = std::time::Duration::from_secs_f64(t.max(0.0));
            std::thread::sleep(at.saturating_sub(start.elapsed()));
            dump_stacks();
        }
    });
}

/// `THREAD_BASIC_INFORMATION` (ntddk).
#[repr(C)]
struct BasicInfo {
    exit_status: i32,
    teb: *const usize,
    client_id: [usize; 2],
    affinity: usize,
    priority: i32,
    base_priority: i32,
}

/// `GetThreadContext` wants a 16-byte aligned context.
#[repr(C, align(16))]
struct Aligned(CONTEXT);

/// A thread of this process, open to be looked at more than once.
pub struct Thread {
    id: u32,
    handle: HANDLE,
    /// Its environment block, there as long as the thread is.
    teb: *const usize,
}

impl Thread {
    /// All but the calling one. (Those that end in the meantime are left out.)
    pub fn others() -> Vec<Thread> {
        within_limits();
        ids_of_others().into_iter().filter_map(Thread::open).collect()
    }

    fn open(id: u32) -> Option<Thread> {
        let access = THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION;
        // SAFETY: opens a thread of our own process.
        let handle = unsafe { OpenThread(access, 0, id) };
        if handle.is_null() {
            return None;
        }
        let mut thread = Thread { id, handle, teb: std::ptr::null() };
        thread.teb = thread.basic()?.teb;
        (!thread.teb.is_null()).then_some(thread)
    }

    /// The system's number for it.
    pub fn id(&self) -> u32 {
        self.id
    }

    /// What it was named, if it was.
    pub fn name(&self) -> String {
        name_of(self.handle)
    }

    /// How much it has worked since it began, in cycles of the processor. (It is not stopped for that.)
    pub fn cycles(&self) -> u64 {
        let mut cycles = 0;
        // SAFETY: a thread that is open for queries; writes our own number.
        unsafe { QueryThreadCycleTime(self.handle, &mut cycles) };
        cycles
    }

    /// Where it is, and the return addresses of those that called, the innermost first. It is stopped for as long as that takes, some ten
    /// microseconds. Nothing: it has ended.
    pub fn stack(&self, frames: &mut Vec<u64>) {
        frames.clear();
        // (Nothing may allocate while it is stopped: it may be the one that has the heap's lock.)
        frames.reserve(MAX_FRAMES);
        // SAFETY: zeroed is a valid CONTEXT.
        let mut context = Aligned(unsafe { std::mem::zeroed() });
        context.0.ContextFlags = CONTEXT_FULL_AMD64;
        // SAFETY: stops, reads and lets go on a thread that is not this one; between the two nothing allocates or takes a lock the thread could
        // have besides the unwinder's own. One that is stopped has not ended, so its block is there: the base of its stack at +8, its limit
        // (which moves as the stack grows) at +0x10.
        unsafe {
            if SuspendThread(self.handle) == u32::MAX {
                return;
            }
            if GetThreadContext(self.handle, &mut context.0) != 0 {
                let (high, low) = (self.teb.add(1).read_volatile(), self.teb.add(2).read_volatile());
                unwind_into(context.0, low, high, frames);
            }
            ResumeThread(self.handle);
        }
    }

    /// The beginning of the function `address` lies in (or of the part of it that has unwind data of its own); itself if nobody knows.
    pub fn function(address: u64) -> u64 {
        let mut image = 0;
        // SAFETY: looks up the entry of the function table that covers the address; what is found stays with its module.
        unsafe {
            let entry = RtlLookupFunctionEntry(address, &mut image, std::ptr::null_mut());
            if entry.is_null() { address } else { image + u64::from((*entry).BeginAddress) }
        }
    }

    fn basic(&self) -> Option<BasicInfo> {
        let mut info = BasicInfo {
            exit_status: 0,
            teb: std::ptr::null(),
            client_id: [0; 2],
            affinity: 0,
            priority: 0,
            base_priority: 0,
        };
        // SAFETY: writes `info`, whose layout and size are the system's.
        let status = unsafe {
            NtQueryInformationThread(
                self.handle,
                ThreadBasicInformation,
                (&raw mut info).cast(),
                size_of::<BasicInfo>() as u32,
                std::ptr::null_mut(),
            )
        };
        (status == 0).then_some(info)
    }
}

impl Drop for Thread {
    fn drop(&mut self) {
        // SAFETY: we opened it.
        unsafe { CloseHandle(self.handle) };
    }
}

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    /// Opens the thread behind `thread` in the list of `process` (null: its first).
    fn NtGetNextThread(
        process: HANDLE,
        thread: HANDLE,
        access: u32,
        attributes: u32,
        flags: u32,
        next: *mut HANDLE,
    ) -> NTSTATUS;
}

/// The numbers of this process's other threads.
///
/// The process itself is asked, not a snapshot. That one has the threads of every process on the PC, and each step through it maps and unmaps a view
/// in this one, for which everybody who needs memory waits. The renderer looks twice every five seconds (`driver::look`, `driver::aside`): with 5100
/// threads on a PC that took 140 to 340 ms in play, with frames of 50 to 200 ms in it. This takes a fifth of a millisecond for 150 threads.
fn ids_of_others() -> Vec<u32> {
    const TRIES: usize = 20;
    (0..TRIES).find_map(|_| ids_from_process()).unwrap_or_else(ids_from_snapshot)
}

/// Nothing: Windows does not say, or the list was cut short. (It ends where the thread it goes on from has ended in the meantime.)
fn ids_from_process() -> Option<Vec<u32>> {
    const ACCESS: u32 = THREAD_QUERY_LIMITED_INFORMATION | THREAD_SYNCHRONIZE;
    // SAFETY: a plain query.
    let me = unsafe { GetCurrentThreadId() };
    let (mut ids, mut last) = (Vec::with_capacity(256), std::ptr::null_mut());
    loop {
        let mut next = std::ptr::null_mut();
        // SAFETY: goes from a thread that is open to the next one, which is open then; the former is closed behind that, once.
        let (status, ended) = unsafe {
            let status = NtGetNextThread(GetCurrentProcess(), last, ACCESS, 0, 0, &mut next);
            let ended = status != 0 && !last.is_null() && WaitForSingleObject(last, 0) != WAIT_TIMEOUT;
            if !last.is_null() {
                CloseHandle(last);
            }
            (status, ended)
        };
        if status != 0 {
            return (status == STATUS_NO_MORE_ENTRIES && !ended).then_some(ids);
        }
        // SAFETY: it is open.
        let id = unsafe { GetThreadId(next) };
        if id != 0 && id != me {
            ids.push(id);
        }
        last = next;
    }
}

fn ids_from_snapshot() -> Vec<u32> {
    // SAFETY: plain queries and a snapshot of this process's threads.
    let (me, process, snapshot) = unsafe {
        (
            GetCurrentThreadId(),
            GetCurrentProcessId(),
            CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0),
        )
    };
    let mut ids = Vec::new();
    if snapshot == INVALID_HANDLE_VALUE {
        return ids;
    }
    // SAFETY: zeroed is a valid THREADENTRY32; its size is set before use.
    let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<THREADENTRY32>() as u32;
    // SAFETY: `snapshot` is open; `entry` is sized.
    let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == process && entry.th32ThreadID != me {
            ids.push(entry.th32ThreadID);
        }
        // SAFETY: as above.
        more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
    }
    // SAFETY: we opened it.
    unsafe { CloseHandle(snapshot) };
    ids
}

/// Says where every other thread is, as warnings: those are in the log's file at once, and what the program writes to stderr by itself is in no
/// player's report. (Where no log takes warnings, stderr has it.)
pub fn dump_stacks() {
    if tracing::enabled!(tracing::Level::WARN) {
        tell_stacks(|text| tracing::warn!("{text}"));
    } else {
        let mut stderr = std::io::stderr();
        tell_stacks(|text| {
            let _ = writeln!(stderr, "{text}");
        });
    }
}

/// How many threads there are, and then each of them at once: the program may end before the last one.
fn tell_stacks(mut say: impl FnMut(&str)) {
    let threads = Thread::others();
    say(&format!("larp: stacks of {} threads", threads.len()));
    let mut frames = Vec::new();
    for thread in threads {
        // (It runs again when this comes back. Whoever writes the log may wait for it.)
        thread.stack(&mut frames);
        let (priority, base) = thread.basic().map_or((0, 0), |b| (b.priority, b.base_priority));
        let head = format!(
            "  thread {} \"{}\" start {} priority {priority} (base {base})",
            thread.id,
            thread.name(),
            locate(start_of(thread.handle))
        );
        say(&with_frames(head, frames.iter().map(|&pc| locate(pc as usize))));
    }
}

/// A line for the thread, and one for each of its frames.
fn with_frames(mut text: String, frames: impl Iterator<Item = String>) -> String {
    for (i, frame) in frames.enumerate() {
        text += &format!("\n    #{i:<2} {frame}");
    }
    text
}

fn start_of(thread: HANDLE) -> usize {
    let mut start = 0usize;
    // SAFETY: writes one pointer-sized start address.
    unsafe {
        NtQueryInformationThread(
            thread,
            ThreadQuerySetWin32StartAddress,
            (&raw mut start).cast(),
            size_of::<usize>() as u32,
            std::ptr::null_mut(),
        )
    };
    start
}

fn name_of(thread: HANDLE) -> String {
    let mut name = std::ptr::null_mut();
    // SAFETY: the system allocates the string; we free it with LocalFree.
    unsafe {
        if GetThreadDescription(thread, &mut name) < 0 || name.is_null() {
            return String::new();
        }
        let len = (0..).take_while(|&i| *name.add(i) != 0).count();
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(name, len));
        LocalFree(name.cast::<c_void>());
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

    static AT: AtomicU32 = AtomicU32::new(0);

    #[inline(never)]
    fn stands_here(go_on: &std::sync::mpsc::Receiver<()>) -> u32 {
        // SAFETY: a plain query.
        AT.store(unsafe { GetCurrentThreadId() }, SeqCst);
        go_on.recv().unwrap();
        AT.fetch_add(1, SeqCst)
    }

    #[test]
    fn a_thread_is_looked_at_and_goes_on() {
        let (go_on, waits) = std::sync::mpsc::channel();
        let one = std::thread::Builder::new().name("the one that waits".into()).spawn(move || stands_here(&waits)).unwrap();
        while AT.load(SeqCst) == 0 {
            std::thread::yield_now();
        }
        let id = AT.load(SeqCst);
        let all = Thread::others();
        // SAFETY: a plain query.
        assert!(all.iter().all(|t| t.id() != unsafe { GetCurrentThreadId() }));
        let thread = all.into_iter().find(|t| t.id() == id).expect("it is among them");
        assert_eq!(thread.name(), "the one that waits");
        let (mut frames, here) = (Vec::new(), Thread::function(stands_here as *const () as u64));
        let found = |frames: &[u64]| frames.iter().skip(1).any(|&pc| Thread::function(pc) == here);
        // (It may still be on its way into the wait.)
        for _ in 0..1000 {
            thread.stack(&mut frames);
            if found(&frames) {
                break;
            }
            std::thread::yield_now();
        }
        assert!(found(&frames), "{:?}", frames.iter().map(|&pc| locate(pc as usize)).collect::<Vec<_>>());
        go_on.send(()).unwrap();
        assert_eq!(one.join().unwrap(), id);
        // One that has ended has no stack any more.
        thread.stack(&mut frames);
        assert!(frames.is_empty());
        assert_eq!(Thread::function(0x10), 0x10);
    }

    /// Keeps what is said, as the log's file does.
    struct Log(std::sync::Arc<std::sync::Mutex<Vec<(tracing::Level, String)>>>);

    impl tracing::Subscriber for Log {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            struct Message(String);
            impl tracing::field::Visit for Message {
                fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                    if field.name() == "message" {
                        self.0 = format!("{value:?}");
                    }
                }
            }
            let mut message = Message(String::new());
            event.record(&mut message);
            self.0.lock().unwrap().push((*event.metadata().level(), message.0));
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    #[test]
    fn the_stacks_of_a_game_that_hangs_are_in_the_log() {
        let (go_on, waits) = std::sync::mpsc::channel::<()>();
        let (here, there) = std::sync::mpsc::channel();
        let one = std::thread::Builder::new().name("the one that hangs".into()).spawn(move || {
            here.send(()).unwrap();
            waits.recv().unwrap();
        });
        there.recv().unwrap();
        let said = std::sync::Arc::default();
        tracing::subscriber::with_default(Log(std::sync::Arc::clone(&said)), dump_stacks);
        go_on.send(()).unwrap();
        one.unwrap().join().unwrap();
        let said = said.lock().unwrap();
        // Warnings: those don't wait for the thread that writes the log.
        assert!(said.iter().all(|(level, _)| *level == tracing::Level::WARN));
        let (first, threads) = said.split_first().expect("how many there are");
        assert_eq!(first.1, format!("larp: stacks of {} threads", threads.len()));
        let hangs = threads.iter().find(|(_, text)| text.contains("\"the one that hangs\" start ")).expect("it is among them");
        let frames: Vec<&str> = hangs.1.lines().skip(1).collect();
        assert!(frames.len() > 2, "{}", hangs.1);
        assert!(frames.iter().enumerate().all(|(i, line)| line.starts_with(&format!("    #{i:<2} "))), "{}", hangs.1);
    }

    #[test]
    fn a_thread_and_its_frames_are_a_line_each() {
        let frames = ["ntdll.dll+0x1", "tequila.exe+0x2"].map(str::to_owned);
        assert_eq!(with_frames("  thread 7".into(), frames.into_iter()), "  thread 7\n    #0  ntdll.dll+0x1\n    #1  tequila.exe+0x2");
        assert_eq!(with_frames("  thread 8".into(), std::iter::empty()), "  thread 8");
    }

    #[test]
    fn the_process_knows_all_of_its_threads() {
        use std::sync::atomic::{AtomicBool, AtomicUsize};
        const STAY: usize = 40;
        static HERE: AtomicUsize = AtomicUsize::new(0);
        let (over, stop) = (&AtomicBool::new(false), &std::sync::Barrier::new(STAY + 1));
        let mine = &std::sync::Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..STAY {
                s.spawn(move || {
                    // SAFETY: a plain query.
                    mine.lock().unwrap().push(unsafe { GetCurrentThreadId() });
                    HERE.fetch_add(1, SeqCst);
                    stop.wait();
                });
            }
            // Others begin and end all the time.
            s.spawn(move || while !over.load(SeqCst) {
                std::thread::spawn(|| ()).join().unwrap();
            });
            while HERE.load(SeqCst) < STAY {
                std::thread::yield_now();
            }
            let mine = mine.lock().unwrap().clone();
            let looks = (0..2000).filter_map(|_| ids_from_process());
            let whole = looks.map(|ids| assert!(mine.iter().all(|id| ids.contains(id)), "{ids:?}")).count();
            let snapshot = ids_from_snapshot();
            over.store(true, SeqCst);
            stop.wait();
            assert!(whole > 1000, "{whole}");
            assert!(mine.iter().all(|id| snapshot.contains(id)));
        });
    }
}
