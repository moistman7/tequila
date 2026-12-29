//! Desktop COPY queue for mods using upload footprints, on the title's virtual device.
//! Only whole, single-slice color and block-compressed mips and a trailing buffer copy are supported.
//! The CPU fills title memory in its native layout; Files owns GPU staging as usual.
use super::super::{files_tiles, resources, sizes};
use super::{
    DONE, Head, LIST, MEMORIES, Memory, Method, QUEUE, Table, given, lock, object, one_of,
};
use std::sync::Mutex;
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12GraphicsCommandList};
use windows::core::{GUID, Interface};

const INVALID: i32 = 0x8007_0057_u32 as i32;
const COPY: u32 = 3;
#[derive(Clone, Copy)]
#[repr(C)]
struct Location {
    resource: usize,
    kind: u32,
    offset: u64,
    format: u32,
    width: u32,
    height: u32,
    depth: u32,
    pitch: u32,
}
const _: () = assert!(size_of::<Location>() == 48);
#[derive(Clone, Copy)]
enum Op {
    Texture(usize, u32, Location),
    Buffer(usize, u64, usize, u64, u64),
}
#[derive(Default)]
struct Recording {
    ops: Vec<Op>,
    closed: bool,
    invalid: bool,
}
#[repr(C)]
struct CopyList {
    head: Head,
    commands: Mutex<Recording>,
}
#[repr(C)]
struct CopyQueue(Head);
static LIST_TABLE: Table<160> = Table({
    let mut f = object::<CopyList, 160>(none!(LIST: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15));
    f[8] = kind as Method;
    f[9] = close as Method;
    f[15] = buffer as Method;
    f[16] = texture as Method;
    f
});
static COPY_TABLE: Table<40> = Table({
    let mut f = object::<CopyQueue, 40>(none!(QUEUE: 0 1 2 3));
    f[10] = execute as Method;
    f
});
pub(in crate::render) fn queue(iid: usize) -> Option<usize> {
    // SAFETY: this is the interface argument of the desktop device method.
    if iid == 0 || unsafe { (iid as *const GUID).read_unaligned() } != ID3D12CommandQueue::IID {
        return None;
    }
    Some(given(CopyQueue(Head::new(&COPY_TABLE))))
}
pub(in crate::render) fn list(kind: u32, memory: usize, iid: usize) -> Option<usize> {
    // SAFETY: the allocator and requested interface are supplied by the caller.
    if kind != COPY
        || iid == 0
        || unsafe {
            (iid as *const GUID).read_unaligned() != ID3D12GraphicsCommandList::IID
                || one_of::<Memory, 20>(memory, &MEMORIES).is_none()
        }
    {
        return None;
    }
    Some(given(CopyList {
        head: Head::new(&LIST_TABLE),
        commands: Mutex::default(),
    }))
}
extern "system" fn kind(_: &CopyList) -> u32 {
    COPY
}
extern "system" fn close(this: &CopyList) -> i32 {
    let mut c = lock(&this.commands);
    if c.closed || c.invalid {
        return INVALID;
    }
    c.closed = true;
    DONE
}
extern "system" fn buffer(this: &CopyList, d: usize, at: u64, s: usize, from: u64, n: u64) {
    let mut c = lock(&this.commands);
    if c.closed {
        c.invalid = true;
        return;
    }
    c.ops.push(Op::Buffer(d, at, s, from, n));
}
extern "system" fn texture(
    this: &CopyList,
    to: *const Location,
    x: u32,
    y: u32,
    z: u32,
    from: *const Location,
    area: usize,
) {
    let mut c = lock(&this.commands);
    if c.closed || to.is_null() || from.is_null() || x | y | z != 0 || area != 0 {
        c.invalid = true;
        return;
    }
    // SAFETY: pointers to D3D12_TEXTURE_COPY_LOCATION for this call. Read only the active union fields.
    unsafe {
        let dst = (*to).resource;
        let mip = std::ptr::addr_of!((*to).offset).cast::<u32>().read();
        if (*to).kind != 0 || (*from).kind != 1 {
            c.invalid = true;
            return;
        }
        c.ops.push(Op::Texture(dst, mip, from.read()));
    }
}
fn range(base: u64, length: u64, offset: u64, count: u64) -> Option<usize> {
    if base == 0 || count == 0 || offset.checked_add(count)? > length {
        return None;
    }
    base.checked_add(length)?;
    usize::try_from(base.checked_add(offset)?).ok()
}
// Footprints for BC formats are expressed in texels, tiled layouts in blocks.
fn block(format: u32) -> Option<u32> {
    match format {
        71 | 72 | 74 | 75 | 77 | 78 | 80 | 81 | 83 | 84 | 95 | 96 | 98 | 99 => Some(4),
        2 | 10 | 11 | 16 | 24 | 26 | 28 | 29 | 34 | 35 | 41 | 49 | 54 | 56 | 61 | 87 | 88 | 91
        | 93 => Some(1),
        _ => None,
    }
}
fn copy_region(
    out: &mut [u8],
    desc: &[u32; 14],
    mip: u32,
    src: Location,
    input: &[u8],
) -> Option<()> {
    if desc[0] != 3
        || desc[7] & 0xffff != 1
        || desc[9] != 1
        || desc[8] != src.format
        || src.depth != 1
    {
        return None;
    }
    let l = files_tiles::layout(desc)?;
    let m = l.mips.get(mip as usize)?;
    let unit = block(src.format)?;
    if src.width.div_ceil(unit) != m.width
        || src.height.div_ceil(unit) != m.height
        || src.pitch < m.width * l.desc.element_bytes
        || src.pitch % 256 != 0
    {
        return None;
    }
    l.tile(
        out,
        mip,
        0,
        input,
        src.pitch as usize,
        (src.pitch as usize).checked_mul(m.height as usize)?,
    )
    .ok()
}
fn apply(op: Op) -> Option<()> {
    use resources::What::{Buffer, Texture};
    match op {
        Op::Buffer(d, at, s, from, n) => {
            let Buffer {
                address: a,
                bytes: na,
            } = resources::owned(s, 2)?
            else {
                return None;
            };
            let Buffer {
                address: b,
                bytes: nb,
            } = resources::owned(d, 3)?
            else {
                return None;
            };
            let from = range(a, na, from, n)?;
            let to = range(b, nb, at, n)?;
            // SAFETY: live committed upload and readback allocations. The caller retains them until submission completes.
            unsafe {
                std::ptr::copy(from as *const u8, to as *mut u8, n as usize);
            }
        }
        Op::Texture(dest, mip, src) => {
            let Buffer { address, bytes } = resources::owned(src.resource, 2)? else {
                return None;
            };
            let Texture { desc, address: out } = resources::owned(dest, 1)? else {
                return None;
            };
            if desc[12] != 0 || src.height == 0 || src.width == 0 {
                return None;
            }
            let n = u64::from(src.pitch)
                .checked_mul(u64::from(src.height.div_ceil(block(src.format)?)))?;
            let at = range(address, bytes, src.offset, n)?;
            let size = sizes::of(&desc)?.bytes;
            if size > isize::MAX as u64 || n > isize::MAX as u64 {
                return None;
            }
            // SAFETY: different private, committed allocations. The texture is not published until submission returns.
            unsafe {
                let input = std::slice::from_raw_parts(at as *const u8, n as usize);
                let target = std::slice::from_raw_parts_mut(out as *mut u8, size as usize);
                copy_region(target, &desc, mip, src, input)?;
            }
        }
    }
    Some(())
}
extern "system" fn execute(_: &CopyQueue, n: u32, lists: *const usize) {
    if lists.is_null() {
        return;
    }
    for i in 0..n as usize {
        // SAFETY: caller supplies an array of live command lists.
        let Some(list) = (unsafe { one_of::<CopyList, 160>(lists.add(i).read(), &LIST_TABLE) })
        else {
            return;
        };
        let c = lock(&list.commands);
        if !c.closed || c.invalid {
            return;
        }
        let mut dirty = std::collections::BTreeSet::new();
        for &op in &c.ops {
            if let Op::Buffer(..) = op {
                for &tex in &dirty {
                    resources::publish(tex);
                }
                dirty.clear();
            }
            if apply(op).is_none() {
                tracing::warn!("PC renderer: invalid COPY upload, stopping before completion");
                return;
            }
            if let Op::Texture(tex, ..) = op {
                dirty.insert(tex);
            }
        }
        for tex in dirty {
            resources::publish(tex);
        }
        tracing::info!(
            "PC renderer: completed {} virtual COPY operations",
            c.ops.len()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn roundtrip(w: u32, mips: u32, fmt: u32, source: &[u8]) {
        let desc = [3, 0, 0, 0, w, 0, w, 1 | (mips << 16), fmt, 1, 0, 0, 0, 0];
        let layout = files_tiles::layout(&desc).expect("supported format");
        let mut dest = vec![0; sizes::of(&desc).unwrap().bytes as usize];
        let mut offset = 0;
        for level in 0..mips {
            let m = &layout.mips[level as usize];
            let row = (m.width * layout.desc.element_bytes) as usize;
            let rows = m.height as usize;
            let pitch = row.next_multiple_of(256);
            let mut input = vec![0xcc; pitch * rows];
            for line in input.chunks_exact_mut(pitch) {
                line[..row].copy_from_slice(&source[offset..offset + row]);
                offset += row;
            }
            let loc = Location {
                resource: 0,
                kind: 1,
                offset: 0,
                format: fmt,
                width: m.width * block(fmt).unwrap(),
                height: m.height * block(fmt).unwrap(),
                depth: 1,
                pitch: pitch as u32,
            };
            assert!(copy_region(&mut dest, &desc, mips, loc, &input).is_none());
            assert!(copy_region(&mut dest, &desc, level, loc, &input[..row - 1]).is_none());
            copy_region(&mut dest, &desc, level, loc, &input).unwrap();
        }
        assert_eq!(offset, source.len());
        let mut actual = vec![];
        for (i, m) in layout.mips.iter().enumerate() {
            let row = (m.width * layout.desc.element_bytes) as usize;
            let bytes = row * m.height as usize;
            let mut linear = vec![0; bytes];
            layout
                .detile(&dest, i as u32, 0, &mut linear, row, bytes)
                .unwrap();
            actual.extend(linear);
        }
        assert!(actual == source);
    }
    #[test]
    fn eg150_footprints() {
        for (w, n, f, size) in [
            (64, 1, 28, 16384),
            (64, 1, 87, 16384),
            (64, 1, 61, 4096),
            (64, 1, 49, 8192),
            (64, 1, 10, 32768),
            (64, 1, 77, 4096),
            (64, 1, 80, 2048),
            (64, 1, 98, 4096),
            (256, 7, 71, 43688),
            (512, 8, 71, 174760),
            (1024, 9, 72, 699048),
            (512, 8, 83, 349520),
            (1024, 9, 83, 1398096),
        ] {
            let original: Vec<_> = (0..size).map(|i| (i ^ (i >> 8)) as u8).collect();
            roundtrip(w, n, f, &original);
        }
        assert_eq!(range(10, 32, 28, 4), Some(38));
        assert_eq!(range(10, 32, 29, 4), None);
        assert_eq!(range(10, 32, u64::MAX, 4), None);
    }
    #[test]
    #[ignore = "requires local original Enhanced Gore 1.5.0 guts.tex"]
    fn eg150_local_images() {
        let b = std::fs::read(std::env::var_os("EG150_TEX").unwrap()).unwrap();
        let u = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        assert_eq!(&b[..4], b"GTX1");
        assert_eq!(u(4), 36);
        let mut at = 8;
        let mut mips = 0;
        for _ in 0..36 {
            assert_eq!(u(at), u(at + 4));
            let end = at + 20 + u(at + 16) as usize;
            roundtrip(u(at), u(at + 8), u(at + 12), &b[at + 20..end]);
            mips += u(at + 8);
            at = end;
        }
        assert_eq!(mips, 301);
        assert_eq!(at, b.len());
    }
}
