//! Off-thread destruction for owners the renderer is already free to drop.
//! The producer still decides when all CPU borrows and GPU work are over.
//! Adapted from VK v0.9.2, renderopt.rs and heaps.rs (GPL-3.0-or-later).
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};
use std::thread::{self, JoinHandle};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

const BATCHES: usize = 128;
const BYTES: u64 = 256 << 20;

struct Batch {
    owner: Owner,
    bytes: u64,
}

enum Owner {
    Buffers(Vec<ID3D12Resource>),
    Other(Box<dyn Send>),
}

#[derive(Default)]
struct Backlog {
    waiting: VecDeque<Batch>,
    bytes: u64,
    sent: u64,
    done: u64,
    closed: bool,
}

impl Backlog {
    fn full(&self, bytes: u64) -> bool {
        self.closed || self.sent - self.done >= BATCHES as u64 || self.bytes > BYTES || bytes > BYTES - self.bytes
    }

    fn push(&mut self, owner: Owner, bytes: u64) {
        self.waiting.push_back(Batch { owner, bytes });
        self.bytes += bytes;
        self.sent += 1;
    }
}

#[derive(Default)]
struct Queue {
    backlog: Mutex<Backlog>,
    wake: Condvar,
    drained: Condvar,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, Backlog> {
        self.backlog.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn run(&self) {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        // SAFETY: changes only this worker's priority.
        unsafe { let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL); }
        let mut q = self.lock();
        loop {
            let Some(batch) = q.waiting.pop_front() else {
                if q.closed {
                    return;
                }
                q = self.wake.wait(q).unwrap_or_else(|e| e.into_inner());
                continue;
            };
            drop(q);
            // Driver destruction and its callbacks must never run under our lock.
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match batch.owner {
                Owner::Buffers(buffers) => drop(buffers),
                Owner::Other(other) => drop(other),
            })).is_err() {
                tracing::warn!("PC renderer: a D3D12 release panicked");
            }
            q = self.lock();
            q.bytes -= batch.bytes;
            q.done += 1;
            self.drained.notify_all();
        }
    }
}

/// The worker owns only its queue. The last renderer owner closes it and
/// joins the thread, even when there are still batches in flight.
pub(super) struct Reaper {
    queue: Arc<Queue>,
    worker: Option<JoinHandle<()>>,
}

impl Reaper {
    pub(super) fn enabled() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| super::dlss_inputs::says("LARP_PC_DEFER_DROP"))
    }

    pub(super) fn shared() -> Option<Arc<Self>> {
        static CURRENT: Mutex<Weak<Reaper>> = Mutex::new(Weak::new());
        if !Self::enabled() {
            return None;
        }
        let mut current = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(live) = current.upgrade() {
            return Some(live);
        }
        let live = Arc::new(Self::start()?);
        *current = Arc::downgrade(&live);
        Some(live)
    }

    fn start() -> Option<Self> {
        let queue = Arc::<Queue>::default();
        let run = queue.clone();
        let worker = thread::Builder::new().name("pc-d3d12-drop".into()).spawn(move || run.run())
            .inspect_err(|why| tracing::warn!(%why, "PC renderer: cannot start the D3D12 release thread")).ok()?;
        Some(Self { queue, worker: Some(worker) })
    }

    /// No waiting for space. Both limits include the batch being destroyed.
    /// A busy worker returns ownership so a frame can retry on its next sweep.
    pub(super) fn offer<T: Send + 'static>(&self, owner: T, bytes: u64) -> Result<(), T> {
        let mut q = self.queue.lock();
        if q.full(bytes) {
            return Err(owner);
        }
        q.push(Owner::Other(Box::new(owner)), bytes);
        drop(q);
        self.queue.wake.notify_one();
        Ok(())
    }

    /// Only committed scratch buffers. Charge shared references in full,
    /// without probing COM reference counts. Return any refused ownership.
    pub(super) fn buffers(&self, buffers: Vec<ID3D12Resource>) -> Vec<ID3D12Resource> {
        // SAFETY: all inputs are live buffers, whose Width is in bytes.
        let size = |buffer: &ID3D12Resource| unsafe { buffer.GetDesc().Width };
        let bytes = buffers.iter().map(size).sum::<u64>();
        if bytes <= BYTES {
            return self.offer_buffers(buffers, bytes).err().unwrap_or_default();
        }
        // Large groups must be able to make progress across multiple sweeps.
        let mut back = Vec::new();
        for buffer in buffers {
            let bytes = size(&buffer);
            if let Err(mut refused) = self.offer_buffers(vec![buffer], bytes) {
                back.append(&mut refused);
            }
        }
        back
    }

    /// A burst of small scratch buffers can span many counted frames while
    /// the worker is in one expensive release. Coalesce adjacent handoffs.
    fn offer_buffers(&self, mut buffers: Vec<ID3D12Resource>, bytes: u64) -> Result<(), Vec<ID3D12Resource>> {
        let mut q = self.queue.lock();
        if !q.closed && bytes <= BYTES.saturating_sub(q.bytes)
            && let Some(Batch { owner: Owner::Buffers(last), bytes: size }) = q.waiting.back_mut()
            && last.len() + buffers.len() <= 256
        {
            last.append(&mut buffers);
            *size += bytes;
            q.bytes += bytes;
            return Ok(());
        }
        // A single indivisible buffer over budget may occupy the worker alone.
        let exclusive = !q.closed && q.sent == q.done && buffers.len() == 1;
        if q.full(bytes) && !exclusive {
            return Err(buffers);
        }
        q.push(Owner::Buffers(buffers), bytes);
        drop(q);
        self.queue.wake.notify_one();
        Ok(())
    }

    /// Teardown only. Subsequent work from another owner cannot delay this barrier.
    pub(super) fn flush(&self) {
        if self.worker.as_ref().is_some_and(|w| w.thread().id() == thread::current().id()) {
            return;
        }
        let mut q = self.queue.lock();
        let end = q.sent;
        while q.done < end {
            q = self.queue.drained.wait(q).unwrap_or_else(|e| e.into_inner());
        }
    }

    #[cfg(test)]
    pub(super) fn thread(&self) -> &thread::Thread {
        self.worker.as_ref().unwrap().thread()
    }
}

impl Drop for Reaper {
    fn drop(&mut self) {
        self.queue.lock().closed = true;
        self.queue.wake.notify_one();
        if let Some(worker) = self.worker.take()
            && worker.thread().id() != thread::current().id()
            && worker.join().is_err()
        {
            tracing::warn!("PC renderer: the D3D12 release thread panicked");
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::thread::ThreadId;
    use std::time::Duration;
    use windows::Win32::Graphics::Direct3D::ID3DDestructionNotifier;
    use windows::core::Interface;

    pub(in crate::render) fn watch(resource: &ID3D12Resource) -> Receiver<ThreadId> {
        unsafe extern "system" fn gone(data: *mut std::ffi::c_void) {
            // SAFETY: the callback owns this box and never borrows the test's stack.
            let send = unsafe { Box::from_raw(data.cast::<Sender<ThreadId>>()) };
            let _ = send.send(thread::current().id());
        }
        let (send, seen) = channel();
        let notifier = resource.cast::<ID3DDestructionNotifier>().unwrap();
        let data = Box::into_raw(Box::new(send));
        // SAFETY: the resource is still owned by the caller through registration.
        unsafe { notifier.RegisterDestructionCallback(Some(gone), data.cast()) }.unwrap();
        seen
    }

    struct Probe(usize, Sender<(usize, ThreadId)>, Option<Receiver<()>>);
    impl Drop for Probe {
        fn drop(&mut self) {
            let _ = self.1.send((self.0, thread::current().id()));
            if let Some(wait) = self.2.take() {
                let _ = wait.recv_timeout(Duration::from_secs(10));
            }
        }
    }

    pub(in crate::render) fn blocked() -> (Arc<Reaper>, Sender<()>) {
        let reaper = Arc::new(Reaper::start().unwrap());
        let (send, seen) = channel();
        let (open, gate) = channel();
        assert!(reaper.offer(Probe(0, send, Some(gate)), BYTES).is_ok());
        assert_eq!(seen.recv_timeout(Duration::from_secs(5)).unwrap().1, reaper.thread().id());
        (reaper, open)
    }

    #[test]
    fn limits_include_destruction_and_shutdown_joins_with_work_pending() {
        let reaper = Reaper::start().unwrap();
        let worker = reaper.thread().id();
        let (send, seen) = channel();
        let (open, gate) = channel();
        assert!(reaper.offer(Probe(0, send.clone(), Some(gate)), BYTES).is_ok());
        assert_eq!(seen.recv_timeout(Duration::from_secs(5)).unwrap(), (0, worker));
        assert_eq!(reaper.offer(42, 1), Err(42));
        for n in 1..BATCHES {
            assert!(reaper.offer(Probe(n, send.clone(), None), 0).is_ok());
        }
        let refused = reaper.offer(Probe(BATCHES, send, None), 0).unwrap_err();
        assert!(seen.try_recv().is_err());
        open.send(()).unwrap();
        drop(reaper);
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), (1..BATCHES).map(|n| (n, worker)).collect::<Vec<_>>());
        drop(refused);
        assert_eq!(seen.recv().unwrap(), (BATCHES, thread::current().id()));
        assert!(seen.recv().is_err());
    }

    #[test]
    fn concurrent_producers_release_once_and_flush_restores_the_budget() {
        let reaper = Reaper::start().unwrap();
        let (send, seen) = channel();
        thread::scope(|scope| {
            for i in 0..4 {
                let (send, reaper) = (send.clone(), &reaper);
                scope.spawn(move || {
                    for n in 0..32 {
                        assert!(reaper.offer(Probe(i * 32 + n, send.clone(), None), BYTES / 128).is_ok());
                    }
                });
            }
        });
        reaper.flush();
        let mut all = seen.try_iter().collect::<Vec<_>>();
        all.sort_by_key(|p| p.0);
        assert_eq!(all, (0..128).map(|n| (n, reaper.thread().id())).collect::<Vec<_>>());
        assert!(reaper.offer((), BYTES).is_ok());
    }
}
