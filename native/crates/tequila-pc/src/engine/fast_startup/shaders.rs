//! Native replaces the engine's regular file reader. The separate positional
//! reader at +314200 still calls ReadFile. Both can use the same snapshot.
use super::*;
use std::fs::File;
use std::io::Read;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{CompareObjectHandles, GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_SEQUENTIAL_SCAN, FILE_SHARE_DELETE, FILE_SHARE_READ, GetFinalPathNameByHandleW, ReOpenFile,
};

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

pub(super) fn hook() -> Hook {
    Hook {
        rva: 0x31_4200,
        entry: &[
            0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x58,
        ],
        to: read as *const () as usize,
        original: &ORIGINAL,
    }
}

struct Archive {
    original: OwnedHandle,
    data: Vec<u8>,
    reads: u64,
}

impl Archive {
    fn load(handle: HANDLE, attempted: &mut bool) -> Option<Self> {
        if *attempted {
            return None;
        }
        let mut path = [0u16; 1024];
        // SAFETY: the engine owns the handle throughout this read.
        let n = unsafe { GetFinalPathNameByHandleW(handle, path.as_mut_ptr(), path.len() as u32, 0) } as usize;
        let name = path.get(..n)?.rsplit(|&c| c == u16::from(b'\\')).next()?;
        if !String::from_utf16_lossy(name).eq_ignore_ascii_case("shaders.rpf") {
            return None;
        }
        // A failed allocation or I/O must not retry a full archive on every read.
        *attempted = true;
        // Reopen the actual file, with a private cursor and buffered reads.
        // Hold a duplicate for identity checks even if the handle is recycled.
        let original = unsafe { BorrowedHandle::borrow_raw(handle) }.try_clone_to_owned().ok()?;
        let raw = unsafe {
            ReOpenFile(
                handle,
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_DELETE,
                FILE_FLAG_SEQUENTIAL_SCAN,
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return None;
        }
        // SAFETY: our new handle, closed on every return.
        let mut file = unsafe { File::from_raw_handle(raw) };
        let size = usize::try_from(file.metadata().ok()?.len()).ok()?;
        if !(1..=512 << 20).contains(&size) {
            return None;
        }
        let mut data = Vec::new();
        data.try_reserve_exact(size).ok()?;
        data.resize(size, 0);
        file.read_exact(&mut data).ok()?;
        Some(Self {
            original,
            data,
            reads: 0,
        })
    }

    fn part(&mut self, handle: HANDLE, offset: u64, n: usize) -> Option<&[u8]> {
        // SAFETY: Windows compares kernel objects, not handle numbers or paths.
        if unsafe { CompareObjectHandles(handle, self.original.as_raw_handle()) } == 0 {
            return None;
        }
        let start = usize::try_from(offset).ok()?;
        let data = self.data.get(start..start.checked_add(n)?)?;
        self.reads += 1;
        Some(data)
    }
}

struct Cache {
    attempted: bool,
    archive: Option<Archive>,
}

static CACHE: Mutex<Cache> = Mutex::new(Cache {
    attempted: false,
    archive: None,
});

pub(crate) fn copy(handle: HANDLE, offset: u64, out: &mut [u8]) -> bool {
    with_bytes(handle, offset, out.len(), |data| out.copy_from_slice(data))
}

fn with_bytes(handle: HANDLE, offset: u64, n: usize, copy: impl FnOnce(&[u8])) -> bool {
    if !active() || n == 0 || n > 1 << 20 || handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return false;
    }
    let Ok(mut cache) = CACHE.try_lock() else {
        return false;
    };
    if !active() {
        return false;
    }
    if cache.archive.is_none() {
        cache.archive = Archive::load(handle, &mut cache.attempted);
    }
    let Some(data) = cache.archive.as_mut().and_then(|archive| archive.part(handle, offset, n)) else {
        return false;
    };
    copy(data);
    true
}

pub(super) fn finish() {
    if let Ok(mut cache) = CACHE.lock()
        && let Some(archive) = cache.archive.take()
    {
        tracing::info!(reads = archive.reads, "fast startup: released shaders.rpf");
    }
}

extern "system" fn read(this: usize, file: HANDLE, offset: u64, out: *mut u8, n: u32) -> u32 {
    // SAFETY: the verified positional reader owns n bytes at out for the call.
    unsafe {
        if active()
            && !out.is_null()
            && (1..=1 << 20).contains(&n)
            && with_bytes(file, offset, n as usize, |data| {
                std::ptr::copy_nonoverlapping(data.as_ptr(), out, data.len())
            })
        {
            return n;
        }
        type ReadAt = extern "system" fn(usize, HANDLE, u64, *mut u8, u32) -> u32;
        std::mem::transmute::<usize, ReadAt>(ORIGINAL.load(Acquire))(this, file, offset, out, n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positional_reads_preserve_the_cursor_and_check_handle_identity_and_bounds() {
        use std::io::{Seek, SeekFrom};
        let dir = std::env::temp_dir().join(format!("tequila-archive-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("SHADERS.rpf");
        let other = dir.join("other-shaders.rpf");
        std::fs::write(&path, b"0123456789").unwrap();
        std::fs::write(&other, b"not this").unwrap();
        {
            let mut file = File::open(&path).unwrap();
            let different = File::open(&other).unwrap();
            file.seek(SeekFrom::Start(5)).unwrap();
            let handle = file.as_raw_handle();
            let mut attempted = false;
            assert!(Archive::load(different.as_raw_handle(), &mut attempted).is_none());
            assert!(!attempted);
            let mut archive = Archive::load(handle, &mut attempted).unwrap();
            assert!(Archive::load(handle, &mut attempted).is_none());
            assert_eq!(archive.part(handle, 4, 6), Some(&b"456789"[..]));
            assert_eq!(archive.part(handle, 1, 3), Some(&b"123"[..]));
            assert_eq!(archive.part(handle, u64::MAX, 3), None);
            assert_eq!(archive.part(handle, 9, 2), None);
            assert_eq!(archive.part(different.as_raw_handle(), 0, 2), None);
            assert_eq!(archive.reads, 2);
            assert_eq!(file.stream_position().unwrap(), 5);
        }
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(other).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
