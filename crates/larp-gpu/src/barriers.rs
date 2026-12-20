//! The title's barrier groups and the layer's own waits on host lists.
//!
//! The title records its orderings as barrier groups only (`BarrierX`,
//! `crate::list` `barrier_groups`): PC `D3D12_BARRIER_GROUP`s of buffer and
//! texture barriers, the values PC sync, access and layout constants.
//! Each call becomes a batch (adjacent independent batches may share
//! a host `Barrier` call): its buffer
//! entries as global barriers, one per entry with its four values
//! unchanged (those that order nothing on the host, SyncBefore or
//! SyncAfter NONE, are dropped), and its texture entries as texture
//! barriers on the host textures ([`Read::texture`]). A buffer barrier's
//! resource has no host counterpart: a title buffer's bytes are served by
//! whichever host buffer holds their address (its host copy,
//! `crate::shadow`; the graphics heap's one buffer, `crate::heapfeed`; a
//! piece's buffer, `crate::pieces`), so no one host
//! resource stands for it. The layer's own waits become global barriers
//! that name what follows them ([`Wait`]).
//!
//! # Textures
//!
//! A title texture's host texture is in the layout the title's records
//! state, subresource by subresource, at every point of the order in which
//! the lists are submitted. The title makes that true by itself: it creates
//! the texture with its initial layout (the host texture is made in it,
//! `crate::resource` `hosted`, at its first use or at the first barrier
//! that names it, so that none is recorded without it), records a barrier
//! wherever a use needs another layout, and states a list's first use of a
//! texture in a list of its own that it submits ahead.
//! The layer changes no title texture's
//! layout for a use that mirrors a title command (a draw's targets, a
//! table's views, a copy, a clear, a resolve): the title recorded the
//! layout each needs. A host texture named by enhanced barriers is named by
//! no legacy `ResourceBarrier` (the specification allows the two on one
//! texture only through the common state): a legacy transition of the
//! title's is recorded as the texture barrier it stands for
//! ([`title_transition`]), its other legacy barriers of a texture name no
//! resource (`crate::list` `host_barrier`). The layer's own textures (a
//! depth texture's twins, an object at a loaded handle,
//! `crate::resource::HostTexture::rest`) keep legacy states, and an entry
//! of the title's that names one is not passed.
//!
//! An entry is translated by itself, so the layout before one entry is the
//! layout after the entry before it without the layer keeping any
//! ([`side`]):
//! - SHADER_RESOURCE becomes GENERIC_READ, and an access SHADER_RESOURCE
//!   in a read layout also has COPY_SOURCE, its sync COPY: a texture the
//!   title's shaders read is one the layer's copies read too (frame
//!   generation's copies of the upscaler's inputs, a cast view's copy),
//!   with no barrier of the layer's. A list cannot bracket such a read: it
//!   does not know the layout a texture has at its start.
//! - Layout 31, the back buffer handed to the display (state 22), becomes
//!   the common layout with any access: the layer reads the frame from it
//!   there (`crate::host` `present`).
//! - UNORDERED_ACCESS on a depth texture becomes the common layout with
//!   any access. The host gives a depth texture no unordered access: the
//!   shaders write its colour twin (`crate::resource::Twin`), and the
//!   common layout holds the reads and writes of the copies between the
//!   two, which stand at these entries: behind one that enters the layout
//!   the depth texture is copied to the twin, ahead of one that leaves it
//!   the twin to the depth texture ([`Read::twins`]). The entry's sync
//!   and access are also passed as a global barrier, which orders the
//!   twin's writes and reads: the texture barrier does not name the twin.
//!   A pure shader UAV wait can instead name both legacy twin resources.
//! - Everything else, the subresource range and the flags, is the title's.
//!
//! What the layer records of its own on a title texture outside these: at
//! a submission, ahead of or behind its lists (uploads, the copy back of
//! written textures, the capture, the present), bracketed from and to the
//! layout each subresource has there ([`bracket`]), which each list's
//! entries are applied to when the list is submitted
//! (`crate::host::HostList::layouts_submitted`).
//!
//! An indirect record is ordered before its fetch by the title's barriers
//! alone, passed through, wherever they stand on the one host queue, and by
//! its waits for memory values, which need no barrier: the write a queue
//! waits for ends its `ExecuteCommandLists` call
//! (`crate::host::Host::send_groups`), the waiter's list is sent after it,
//! and D3D12 finishes and flushes a call's work at its completion
//! (DirectX-Specs `D3D12EnhancedBarriers.md`). The layer orders only what it
//! writes itself, the clamp's scratch ([`Wait::ClampAfter`]).
//!
//! With diagnostics each call and each wait of the layer's own is a line of
//! the frame dump's ops file, and the diagnostics report counts them.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_GROUP, D3D12_BARRIER_GROUP_0, D3D12_BARRIER_TYPE_BUFFER, D3D12_BARRIER_TYPE_GLOBAL,
    D3D12_BARRIER_TYPE_TEXTURE, D3D12_BUFFER_BARRIER, D3D12_GLOBAL_BARRIER, D3D12_TEXTURE_BARRIER,
    ID3D12GraphicsCommandList, ID3D12GraphicsCommandList7, ID3D12Resource,
};
use windows::core::Interface;

use crate::host::HostList;

// D3D12_BARRIER_SYNC bits.
pub(crate) const SYNC_NONE: u32 = 0;
pub(crate) const SYNC_ALL: u32 = 0x1;
const SYNC_DRAW: u32 = 0x2;
const SYNC_INDEX_INPUT: u32 = 0x4;
const SYNC_VERTEX_SHADING: u32 = 0x8;
const SYNC_PIXEL_SHADING: u32 = 0x10;
const SYNC_DEPTH_STENCIL: u32 = 0x20;
const SYNC_RENDER_TARGET: u32 = 0x40;
const SYNC_SPLIT: u32 = 0x8000_0000;
pub(crate) const SYNC_COMPUTE_SHADING: u32 = 0x80;
pub(crate) const SYNC_COPY: u32 = 0x200;
const SYNC_RESOLVE: u32 = 0x400;
const SYNC_CLEAR_UAV: u32 = 0x8000;
pub(crate) const SYNC_EXECUTE_INDIRECT: u32 = 0x800;
pub(crate) const SYNC_ALL_SHADING: u32 = 0x1000;
// D3D12_BARRIER_ACCESS bits.
pub(crate) const ACCESS_COMMON: u32 = 0;
const ACCESS_CONSTANT_BUFFER: u32 = 0x2;
const ACCESS_RENDER_TARGET: u32 = 0x8;
pub(crate) const ACCESS_UNORDERED_ACCESS: u32 = 0x10;
const ACCESS_DEPTH_STENCIL_WRITE: u32 = 0x20;
const ACCESS_DEPTH_STENCIL_READ: u32 = 0x40;
pub(crate) const ACCESS_SHADER_RESOURCE: u32 = 0x80;
pub(crate) const ACCESS_INDIRECT_ARGUMENT: u32 = 0x200;
pub(crate) const ACCESS_COPY_DEST: u32 = 0x400;
pub(crate) const ACCESS_COPY_SOURCE: u32 = 0x800;
const ACCESS_RESOLVE_DEST: u32 = 0x1000;
const ACCESS_RESOLVE_SOURCE: u32 = 0x2000;
const ACCESS_NO_ACCESS: u32 = 0x8000_0000;
// D3D12_BARRIER_LAYOUT values; 31 is the console's for a back buffer handed
// to the display.
pub(crate) const LAYOUT_UNDEFINED: u32 = u32::MAX;
pub(crate) const LAYOUT_COMMON: u32 = 0;
const LAYOUT_GENERIC_READ: u32 = 1;
const LAYOUT_RENDER_TARGET: u32 = 2;
pub(crate) const LAYOUT_UNORDERED_ACCESS: u32 = 3;
const LAYOUT_DEPTH_STENCIL_WRITE: u32 = 4;
const LAYOUT_DEPTH_STENCIL_READ: u32 = 5;
const LAYOUT_SHADER_RESOURCE: u32 = 6;
pub(crate) const LAYOUT_COPY_SOURCE: u32 = 7;
pub(crate) const LAYOUT_COPY_DEST: u32 = 8;
const LAYOUT_RESOLVE_SOURCE: u32 = 9;
const LAYOUT_RESOLVE_DEST: u32 = 10;
const LAYOUT_SHADING_RATE_SOURCE: u32 = 11;
const LAYOUT_DIRECT_GENERIC_READ: u32 = 19;
const LAYOUT_DISPLAYED: u32 = 31;

/// The sync bits the title's sync mapping gives (`gctx_state_code_to_barrier_sync`
/// 0x144E3A780; the title's global barrier ORs pending ones): ALL,
/// INDEX_INPUT, VERTEX_SHADING, PIXEL_SHADING, DEPTH_STENCIL, RENDER_TARGET,
/// COMPUTE_SHADING, COPY, RESOLVE, EXECUTE_INDIRECT, ALL_SHADING.
const SYNC_IMAGE: u32 = 0x1 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40 | 0x80 | 0x200 | 0x400 | 0x800 | 0x1000;
/// The access bits its access mapping gives (`gctx_state_code_to_barrier_access`
/// 0x144E3A820); NO_ACCESS only alone.
const ACCESS_IMAGE: u32 =
    0x1 | 0x2 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40 | 0x80 | 0x200 | 0x400 | 0x800 | 0x1000 | 0x2000 | 0x10000;

/// The accesses each texture layout allows, for the layouts no other
/// contains (the specification's "Layout Access Compatibility", a direct
/// queue's): COMMON (SHADER_RESOURCE, COPY_DEST, COPY_SOURCE,
/// UNORDERED_ACCESS), GENERIC_READ (SHADER_RESOURCE, COPY_SOURCE,
/// DEPTH_STENCIL_READ, RESOLVE_SOURCE, SHADING_RATE_SOURCE), RENDER_TARGET,
/// DEPTH_STENCIL_WRITE (with DEPTH_STENCIL_READ), RESOLVE_DEST. The other
/// access bits are a buffer's, which has no layout.
const LAYOUTS: [u32; 5] = [0x80 | 0x400 | 0x800 | 0x10, 0x80 | 0x800 | 0x40 | 0x2000 | 0x10000, 0x8, 0x20 | 0x40, 0x1000];

/// The most groups a title call has (its batch holds 256), and records of
/// one kind (1,024).
const MOST_GROUPS: u32 = 256;
const MOST_RECORDS: u32 = 1024;

const GROUP_TEXTURE: u32 = 1;
const GROUP_BUFFER: u32 = 2;

/// `D3D12_BARRIER_GROUP` as the title builds it.
#[repr(C)]
struct Group {
    kind: u32,
    count: u32,
    records: *const u8,
}

/// `D3D12_BUFFER_BARRIER`.
#[repr(C)]
struct BufferRecord {
    sync: [u32; 2],
    access: [u32; 2],
    resource: usize,
    offset: u64,
    size: u64,
}

/// `D3D12_TEXTURE_BARRIER`, with its `D3D12_BARRIER_SUBRESOURCE_RANGE`
/// (first mip, mips, first slice, slices, first plane, planes).
#[repr(C)]
struct TextureRecord {
    sync: [u32; 2],
    access: [u32; 2],
    layout: [u32; 2],
    resource: usize,
    sub: [u32; 6],
    flags: u32,
    _pad: u32,
}
/// A texture barrier's first mip level when it names every subresource.
const ALL_SUBRESOURCES: u32 = u32::MAX;
const _: () = assert!(size_of::<Group>() == 16);
const _: () = assert!(size_of::<BufferRecord>() == 40);
const _: () = assert!(size_of::<TextureRecord>() == 64);
const _: () = assert!(size_of::<Global>() == size_of::<D3D12_GLOBAL_BARRIER>());
const _: () = assert!(size_of::<Buffer>() == size_of::<D3D12_BUFFER_BARRIER>());
const _: () = assert!(size_of::<Buffer>() == size_of::<BufferRecord>());
const _: () = assert!(size_of::<Texture>() == size_of::<D3D12_TEXTURE_BARRIER>());
const _: () = assert!(size_of::<Texture>() == size_of::<TextureRecord>());

/// A buffer barrier on a host buffer (`D3D12_BUFFER_BARRIER`'s layout):
/// sync and access before and after, the buffer (borrowed: whoever records
/// the barrier holds it), offset 0, and size `u64::MAX` (whole resource, as
/// D3D12 Enhanced Barriers requires for buffer barriers).
#[repr(C)]
#[derive(Clone, Copy)]
struct Buffer {
    sync: [u32; 2],
    access: [u32; 2],
    resource: *mut core::ffi::c_void,
    offset: u64,
    size: u64,
}

/// A texture barrier on a host texture (`D3D12_TEXTURE_BARRIER`'s layout):
/// sync, access and layout before and after, the texture (borrowed: whoever
/// records the barrier holds it), the subresource range (an index with no
/// mip count, all of them for `u32::MAX`; or first mip, mips, first slice,
/// slices, first plane, planes) and the flags (1: discard).
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Texture {
    pub(crate) sync: [u32; 2],
    pub(crate) access: [u32; 2],
    pub(crate) layout: [u32; 2],
    resource: *mut core::ffi::c_void,
    pub(crate) sub: [u32; 6],
    flags: u32,
}

/// Every subresource of a texture, as a barrier's range.
pub(crate) const WHOLE: [u32; 6] = [ALL_SUBRESOURCES, 0, 0, 0, 0, 0];

/// The title layouts in which the title writes a texture (target,
/// unordered access, depth write, copy and resolve destination, including
/// queue-specific variants): a list whose entry takes a texture to one names it
/// as written for the order between the host queues
/// (`crate::host::HostList::stated`).
fn written_layout(layout: u32) -> bool {
    matches!(layout, 2 | 3 | 4 | 8 | 10 | 20 | 23 | 26 | 29)
}

/// One side of a title texture entry on the host: the layout, access and
/// sync of the title's `(layout, access, sync)` (the module's notes say why
/// each). `depth_unordered`: the texture is a depth texture the title also
/// asks unordered access for.
fn side(layout: u32, access: u32, sync: u32, depth_unordered: bool) -> (u32, u32, u32) {
    // (ALL names every stage: no other bit goes with it. NONE goes with no
    // access.)
    let with_copy = |sync: u32| if sync & SYNC_ALL != 0 || sync == SYNC_NONE { sync } else { sync | SYNC_COPY };
    let (layout, access, sync) = match layout {
        LAYOUT_DISPLAYED => (LAYOUT_COMMON, ACCESS_COMMON, SYNC_ALL),
        // Queue-specific unordered access (20: direct, 26: compute) is the
        // twin's as much as the generic layout. Adapted from tequila-smooth
        // Wave 12E, after NEAT v0.2.0 0b50429, GPL-3.0-or-later.
        LAYOUT_UNORDERED_ACCESS | 20 | 26 if depth_unordered => {
            if access == ACCESS_NO_ACCESS {
                (LAYOUT_COMMON, access, sync)
            } else {
                (LAYOUT_COMMON, ACCESS_COMMON, with_copy(sync))
            }
        }
        LAYOUT_SHADER_RESOURCE | LAYOUT_GENERIC_READ | LAYOUT_DIRECT_GENERIC_READ => {
            let layout = if layout == LAYOUT_SHADER_RESOURCE { LAYOUT_GENERIC_READ } else { layout };
            if access != ACCESS_NO_ACCESS && access & ACCESS_SHADER_RESOURCE != 0 {
                (layout, access | ACCESS_COPY_SOURCE, with_copy(sync))
            } else {
                (layout, access, sync)
            }
        }
        _ => (layout, access, sync),
    };
    // A title's scope the enhanced barriers do not take (#2389): NONE goes
    // with NO_ACCESS only and ALL stands alone. Widened to ALL, which waits
    // for more, never for less.
    let sync = if sync & SYNC_ALL != 0 || (sync == SYNC_NONE && access != ACCESS_NO_ACCESS) { SYNC_ALL } else { sync };
    (layout, access, sync)
}

/// The layout a title texture's host texture is made in for the layout the
/// title creates it with ([`side`]'s; a texture the title creates in no
/// layout, a member of its alias pool, in the common one: the first
/// barrier that names it leaves UNDEFINED, which any layout may be left
/// as).
pub(crate) fn made_in(layout: u32, depth_unordered: bool) -> u32 {
    match side(layout, ACCESS_COMMON, SYNC_ALL, depth_unordered).0 {
        LAYOUT_UNDEFINED => LAYOUT_COMMON,
        layout => layout,
    }
}

/// A legacy resource state the title creates a texture in, as the layout
/// the enhanced barriers specification gives a texture created in it.
pub(crate) fn state_layout(state: u32) -> u32 {
    match crate::host::texture_state(state) {
        0 => LAYOUT_COMMON,
        0x4 => LAYOUT_RENDER_TARGET,
        0x8 => LAYOUT_UNORDERED_ACCESS,
        0x10 => LAYOUT_DEPTH_STENCIL_WRITE,
        0x20 => LAYOUT_DEPTH_STENCIL_READ,
        0x40 | 0x80 | 0xc0 => LAYOUT_SHADER_RESOURCE,
        0x400 => LAYOUT_COPY_DEST,
        0x800 => LAYOUT_COPY_SOURCE,
        0x1000 => LAYOUT_RESOLVE_DEST,
        0x2000 => LAYOUT_RESOLVE_SOURCE,
        0x100_0000 => LAYOUT_SHADING_RATE_SOURCE,
        // Several read states together: with the depth read, the direct
        // queue's (every host queue is one), which holds it.
        state if state & 0x20 != 0 => LAYOUT_DIRECT_GENERIC_READ,
        _ => LAYOUT_GENERIC_READ,
    }
}

/// Shader and copy accesses allowed by a texture layout on its owning queue.
/// Only queue-specific COMMON layouts permit UAVs on ordinary textures.
fn texture_access_mask(layout: u32) -> u32 {
    const COMMON: u32 = ACCESS_SHADER_RESOURCE | ACCESS_COPY_DEST | ACCESS_COPY_SOURCE;
    match layout {
        LAYOUT_COMMON => COMMON,
        18 | 24 => COMMON | ACCESS_UNORDERED_ACCESS,
        LAYOUT_GENERIC_READ | 19 | 25 => ACCESS_SHADER_RESOURCE | ACCESS_COPY_SOURCE,
        LAYOUT_UNORDERED_ACCESS | 20 | 26 => ACCESS_UNORDERED_ACCESS,
        LAYOUT_SHADER_RESOURCE | 21 | 27 => ACCESS_SHADER_RESOURCE,
        LAYOUT_COPY_SOURCE | 22 | 28 => ACCESS_COPY_SOURCE,
        LAYOUT_COPY_DEST | 23 | 29 => ACCESS_COPY_DEST,
        _ => 0,
    }
}

/// Whether a shader or copy access requires no layout change.
pub(crate) fn holds(layout: u32, access: u32) -> bool {
    access != ACCESS_COMMON && texture_access_mask(layout) & access == access
}

/// Whether `D3D12_BARRIER_SUBRESOURCE_RANGE` `sub` covers flattened
/// `subresource` on a texture of `shape = [mips, slices, planes]`.
pub(crate) fn subresource_in_range(shape: [u32; 3], sub: [u32; 6], subresource: u32) -> bool {
    let [mips, slices, planes] = shape;
    let Some(total) = mips.checked_mul(slices).and_then(|n| n.checked_mul(planes)) else {
        return false;
    };
    if subresource >= total {
        return false;
    }
    if sub[1] == 0 {
        return sub[0] == u32::MAX || sub[0] == subresource;
    }
    let mip = subresource % mips;
    let slice = (subresource / mips) % slices;
    let plane = subresource / (mips * slices);
    mip >= sub[0]
        && mip < sub[0].saturating_add(sub[1])
        && slice >= sub[2]
        && slice < sub[2].saturating_add(sub[3])
        && plane >= sub[4]
        && plane < sub[4].saturating_add(sub[5])
}

/// Resolves the current host layout of flattened `subresource` starting from
/// `initial` and applying barrier `(sub, layout)` entries in recording order.
pub(crate) fn resolve_subresource_layout(
    shape: [u32; 3],
    initial: u32,
    entries: impl IntoIterator<Item = ([u32; 6], u32)>,
    subresource: u32,
) -> Option<u32> {
    let [mips, slices, planes] = shape;
    let total = mips.checked_mul(slices)?.checked_mul(planes)?;
    if subresource >= total {
        return None;
    }
    let mut layout = initial;
    for (sub, stated) in entries {
        if subresource_in_range(shape, sub, subresource) {
            layout = stated;
        }
    }
    Some(layout)
}

const FIRST: [u32; 6] = [0; 6];

/// Only copyback::behind reads just subresource zero. Its bracket calls
/// are synchronous on the submit thread. Keep their policy and the layout
/// evidence for Host::submit local to that call, even on unwind.
struct Copyback {
    first_only: bool,
    compute: Option<bool>,
    unreached: Vec<usize>,
}

thread_local! {
    static COPYBACK: std::cell::RefCell<Option<Copyback>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn copyback_scope(compute: bool, record: impl FnOnce()) -> Vec<usize> {
    static FIRST_ONLY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static SCHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let sched = crate::queues::async_compute() && *SCHED.get_or_init(|| crate::optimization("LARP_ASYNC_SCHED_OPT"));
    let policy = Copyback {
        first_only: *FIRST_ONLY.get_or_init(|| crate::optimization("LARP_COPYBACK_OPT")),
        compute: sched.then_some(compute),
        unreached: Vec::new(),
    };
    struct Restore(Option<Copyback>);
    impl Drop for Restore {
        fn drop(&mut self) {
            COPYBACK.set(self.0.take());
        }
    }
    let _restore = Restore(COPYBACK.replace(Some(policy)));
    record();
    COPYBACK.take().unwrap().unreached
}

/// A layout exclusive to the submitting queue cannot have an untracked
/// heap reader on the other queue. Unknown and shared layouts still wait.
fn other_queue_cannot_reach(layout: u32, compute_list: bool) -> bool {
    if compute_list {
        // COMPUTE_QUEUE_COMMON .. _COPY_DEST.
        (24..=29).contains(&layout)
    } else {
        matches!(
            layout,
            LAYOUT_RENDER_TARGET
                | LAYOUT_DEPTH_STENCIL_WRITE
                | LAYOUT_RESOLVE_SOURCE
                | LAYOUT_RESOLVE_DEST
                | LAYOUT_SHADING_RATE_SOURCE
                | 18..=23
        )
    }
}

/// The texture barriers that take host texture `texture` of a title
/// texture, at a submission (ahead of or behind its lists: the layouts it
/// has are those of the lists submitted, `HostTexture::layouts`), to a
/// layout in which a list of the layer's may use it with `access`
/// ([`ACCESS_COPY_SOURCE`], [`ACCESS_COPY_DEST`] or, for a shader of the
/// layer's that reads it, [`ACCESS_SHADER_RESOURCE`]), and those that take
/// it back: none for a subresource whose layout holds the access. One in
/// no layout (the title's last barrier left it UNDEFINED) is taken from
/// and back to UNDEFINED with no access, as the specification asks.
pub(crate) fn bracket(texture: &crate::resource::HostTexture, access: u32) -> (Vec<Texture>, Vec<Texture>) {
    let mut there = Vec::new();
    let mut back = Vec::new();
    let first = access == ACCESS_COPY_SOURCE && COPYBACK.with_borrow(|c| c.as_ref().is_some_and(|c| c.first_only));
    if first && let Some(layout) = texture.layout_of(0) {
        // holds() already includes the compute queue's own copy layouts.
        if let Some([to, from]) = bracket_range(texture.texture.as_raw(), FIRST, layout, access) {
            there.push(to);
            back.push(from);
            #[cfg(feature = "diagnostics")]
            stats::add(stats::BRACKETS, 1);
        }
    } else {
        append_bracket(texture, access, &mut there, &mut back);
    }
    if access == ACCESS_COPY_SOURCE && !there.is_empty() {
        COPYBACK.with_borrow_mut(|c| {
            if let Some(c) = c
                && let Some(compute) = c.compute
                && there.iter().all(|b| other_queue_cannot_reach(b.layout[0], compute))
            {
                c.unreached.push(std::ptr::from_ref(texture) as usize);
            }
        });
    }
    (there, back)
}

/// Adapted from @frizzynero's Whiskey v0.1.2. Runtime recording only.
/// Opt-in (default off, matching VODKA 0.7.7 and LMB 0.6.3 conservative sync
/// defaults to prevent FG flicker and rare barrier-removal artifacts).
/// Keep the experiment outside the pipeline manifest's LARP_/VKD3D_ inputs.
pub(crate) fn scoped_barriers() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("VODKA_SCOPED_BARRIERS").is_ok_and(|v| {
            matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes")
        })
    })
}

/// Append only the required layout transitions. In particular, layouts()
/// includes untouched subresources. A synthetic COMMON -> COMMON wait
/// would impose SyncAfter ALL on the title's next barrier for each of them.
pub(crate) fn append_bracket(
    texture: &crate::resource::HostTexture,
    access: u32,
    there: &mut Vec<Texture>,
    back: &mut Vec<Texture>,
) {
    #[cfg(feature = "diagnostics")]
    let start = there.len();
    for (sub, layout) in texture.layouts() {
        if let Some([to, from]) = bracket_range(texture.texture.as_raw(), sub, layout, access) {
            there.push(to);
            back.push(from);
        }
    }
    #[cfg(feature = "diagnostics")]
    stats::add(stats::BRACKETS, (there.len() - start) as u64);
}

fn bracket_range(resource: *mut core::ffi::c_void, sub: [u32; 6], layout: u32, access: u32) -> Option<[Texture; 2]> {
    (!holds(layout, access)).then(|| around_resource(resource, sub, layout, access))
}

/// Coalesced uploads use a global copy wait. Actual scoped layout returns
/// need their own ExecuteCommandLists boundary because the next title
/// SyncBefore is unknown, even if it appears on a different command list.
pub(crate) fn can_prepend_upload(back: &[Texture], scoped: bool) -> bool {
    !scoped || back.is_empty()
}

fn resting_scope(layout: u32, scoped: bool) -> (u32, u32) {
    match layout {
        LAYOUT_UNDEFINED => (SYNC_NONE, ACCESS_NO_ACCESS),
        _ if !scoped => (SYNC_ALL, ACCESS_COMMON),
        LAYOUT_RENDER_TARGET => (SYNC_RENDER_TARGET, ACCESS_RENDER_TARGET),
        LAYOUT_UNORDERED_ACCESS | 20 | 26 => (SYNC_ALL_SHADING | SYNC_CLEAR_UAV, ACCESS_UNORDERED_ACCESS),
        LAYOUT_DEPTH_STENCIL_WRITE => (SYNC_DEPTH_STENCIL, ACCESS_DEPTH_STENCIL_WRITE | ACCESS_DEPTH_STENCIL_READ),
        LAYOUT_DEPTH_STENCIL_READ => (SYNC_DEPTH_STENCIL, ACCESS_DEPTH_STENCIL_READ),
        LAYOUT_SHADER_RESOURCE | 21 | 27 => (SYNC_ALL_SHADING, ACCESS_SHADER_RESOURCE),
        LAYOUT_COPY_SOURCE | 22 | 28 => (SYNC_COPY, ACCESS_COPY_SOURCE),
        LAYOUT_COPY_DEST | 23 | 29 => (SYNC_COPY, ACCESS_COPY_DEST),
        LAYOUT_RESOLVE_SOURCE => (SYNC_RESOLVE, ACCESS_RESOLVE_SOURCE),
        LAYOUT_RESOLVE_DEST => (SYNC_RESOLVE, ACCESS_RESOLVE_DEST),
        _ => (SYNC_ALL, ACCESS_COMMON),
    }
}

/// The two barriers that take the subresources `sub` of `texture` from
/// `layout` to the layout of `access` ([`ACCESS_COPY_SOURCE`],
/// [`ACCESS_COPY_DEST`] or [`ACCESS_SHADER_RESOURCE`]) and back.
pub(crate) fn around(texture: &ID3D12Resource, sub: [u32; 6], layout: u32, access: u32) -> [Texture; 2] {
    around_resource(texture.as_raw(), sub, layout, access)
}

fn around_resource(resource: *mut core::ffi::c_void, sub: [u32; 6], layout: u32, access: u32) -> [Texture; 2] {
    let (to, used) = match access {
        ACCESS_COPY_DEST => (LAYOUT_COPY_DEST, SYNC_COPY),
        ACCESS_SHADER_RESOURCE => (LAYOUT_SHADER_RESOURCE, SYNC_ALL_SHADING),
        _ => (LAYOUT_COPY_SOURCE, SYNC_COPY),
    };
    let (sync, held) = resting_scope(layout, scoped_barriers());
    // A layout doesn't tell us the preceding barrier's SyncAfter. The
    // incoming sync must cover it even if the only legal access is narrow.
    let before = if layout == LAYOUT_UNDEFINED { SYNC_NONE } else { SYNC_ALL };
    [
        Texture { sync: [before, used], access: [held, access], layout: [layout, to], resource, sub, flags: 0 },
        Texture { sync: [used, sync], access: [access, held], layout: [to, layout], resource, sub, flags: 0 },
    ]
}

/// Transitions all subresources of a `LAYOUT_SHADER_RESOURCE` texture into
/// `LAYOUT_UNORDERED_ACCESS` for compute writes and back to `LAYOUT_SHADER_RESOURCE`.
pub(crate) fn srv_to_uav_around(texture: &ID3D12Resource) -> [Texture; 2] {
    use windows::core::Interface;
    let resource = texture.as_raw();
    let sub = [u32::MAX, 0, 0, 0, 0, 0];
    [
        Texture {
            sync: [SYNC_ALL_SHADING, SYNC_COMPUTE_SHADING],
            access: [ACCESS_SHADER_RESOURCE, ACCESS_UNORDERED_ACCESS],
            layout: [LAYOUT_SHADER_RESOURCE, LAYOUT_UNORDERED_ACCESS],
            resource,
            sub,
            flags: 0,
        },
        Texture {
            sync: [SYNC_COMPUTE_SHADING, SYNC_ALL_SHADING],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
            layout: [LAYOUT_UNORDERED_ACCESS, LAYOUT_SHADER_RESOURCE],
            resource,
            sub,
            flags: 0,
        },
    ]
}

/// Diagnostics (the pass recorder's and the capture's copies inside a
/// title list): the two barriers around a copy out of the first
/// subresource of title texture `texture` where a command of the title's
/// in the list just used it with legacy state `last`
/// (`crate::host::HostList::last_use`), by the layout that use needs: a
/// target's, an unordered access view's, a written depth plane's. None
/// where the layout holds the copy's read: any use that reads the texture
/// through a shader's view ([`side`]), and unordered access to a depth
/// texture, which is its twin's. (Not told apart: a depth view that
/// writes the stencil plane alone, which has the depth plane in a read
/// layout; a depth view that writes no plane and is not sampled, whose
/// layout, DEPTH_STENCIL_READ, does not hold the copy's read.)
#[cfg(feature = "diagnostics")]
pub(crate) fn read_first(texture: &ID3D12Resource, last: u32, depth: bool) -> Option<[Texture; 2]> {
    let layout = match last {
        0x4 => LAYOUT_RENDER_TARGET,
        0x8 if !depth => LAYOUT_UNORDERED_ACCESS,
        0x10 => LAYOUT_DEPTH_STENCIL_WRITE,
        _ => return None,
    };
    Some(around(texture, [0, 0, 0, 0, 0, 0], layout, ACCESS_COPY_SOURCE))
}

/// One `Barrier` call of the texture barriers `barriers` into `list`, a
/// list of the layer's own (nothing for none).
pub(crate) fn record_textures(list: &ID3D12GraphicsCommandList, barriers: &[Texture]) {
    if barriers.is_empty() {
        return;
    }
    match list.cast::<ID3D12GraphicsCommandList7>() {
        Ok(list7) => {
            // Helper lists have no HostList or saved title batch.
            let compute = crate::queues::async_compute()
                && unsafe { list7.GetType() } == windows::Win32::Graphics::Direct3D12::D3D12_COMMAND_LIST_TYPE_COMPUTE;
            if compute {
                let textures: Vec<_> = barriers.iter().map(sanitize_compute_texture).collect();
                record(&list7, &[], &textures);
            } else {
                record(&list7, &[], barriers);
            }
        }
        Err(e) => crate::host::fail(format_args!("a host list is no ID3D12GraphicsCommandList7 ({e})")),
    }
}

/// The barriers that take the whole of a depth texture from the common
/// layout to DEPTH_STENCIL_WRITE and back: around the pass that draws a
/// depth plane's twin into the plane (`crate::host::HostList::twin_out`),
/// where an entry takes the whole texture out of UNORDERED_ACCESS.
pub(crate) fn depth_written(texture: &crate::resource::HostTexture) -> [Texture; 2] {
    use windows::core::Interface;
    let resource = texture.texture.as_raw();
    let (common, write) = (LAYOUT_COMMON, LAYOUT_DEPTH_STENCIL_WRITE);
    [
        Texture {
            sync: [SYNC_ALL, SYNC_DEPTH_STENCIL],
            access: [ACCESS_COMMON, ACCESS_DEPTH_STENCIL_WRITE],
            layout: [common, write],
            resource,
            sub: WHOLE,
            flags: 0,
        },
        Texture {
            sync: [SYNC_DEPTH_STENCIL, SYNC_ALL],
            access: [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_COMMON],
            layout: [write, common],
            resource,
            sub: WHOLE,
            flags: 0,
        },
    ]
}

/// `LARP_TWIN_FAST` (opt-in, default off; `=1` / `on` enables): where the
/// title's own barrier that takes a whole depth texture out of UNORDERED_ACCESS
/// follows the pass that draws its depth plane's twin into the plane, in the
/// same `Barrier` call, the pass leaves the texture in DEPTH_STENCIL_WRITE and
/// the title's barrier starts from there ([`plane_pass_exit_entry`],
/// [`fold_plane_pass_exit`]). Kept opt-in to match VODKA 0.7.7 / LMB 0.6.3
/// conservative barrier defaults; barrier-exact `LARP_TWIN_BATCH_BARRIERS` and
/// `LARP_TWIN_COALESCE` remain on by default.
fn twin_fast() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("LARP_TWIN_FAST").is_ok_and(|v| {
            matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes")
        })
    })
}

/// The place in `textures` (one title `Barrier` call's texture barriers)
/// of the barrier that a depth plane pass on `resource` may end into
/// ([`twin_fast`]): the only barrier of the call that names `resource`,
/// whole (a pass draws every subresource), from the common layout (where
/// the pass's own barriers leave the texture without this), keeping the
/// texture's contents (no discard, not from or to UNDEFINED) and not half
/// of a split barrier (whose other half must state the same layouts).
/// None where any of that fails: the pass then ends in the common layout.
fn plane_pass_exit_entry(textures: &[Texture], resource: *mut core::ffi::c_void) -> Option<usize> {
    let mut found = None;
    for (i, t) in textures.iter().enumerate() {
        if t.resource != resource {
            continue;
        }
        if found.is_some()
            || t.sub != WHOLE
            || t.layout[0] != LAYOUT_COMMON
            || t.layout[1] == LAYOUT_UNDEFINED
            || t.discards_contents()
            || t.sync.iter().any(|&s| s & SYNC_SPLIT != 0)
        {
            return None;
        }
        found = Some(i);
    }
    found
}

/// The barrier [`plane_pass_exit_entry`] found, made to start where the
/// pass leaves the texture: DEPTH_STENCIL_WRITE, behind the pass's depth
/// writes (what [`depth_written`]'s second barrier waits for). Its after
/// side stays the title's. What the title's own before side ordered (the
/// shaders' unordered access, which is the twins') the call's global
/// barrier for the twins orders, and the pass's first barrier waited for
/// all earlier work before the pass began.
fn fold_plane_pass_exit(texture: &mut Texture) {
    texture.sync[0] = SYNC_DEPTH_STENCIL;
    texture.access[0] = ACCESS_DEPTH_STENCIL_WRITE;
    texture.layout[0] = LAYOUT_DEPTH_STENCIL_WRITE;
}

/// A global barrier: sync before and after, access before and after
/// (`D3D12_GLOBAL_BARRIER`'s layout).
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Global {
    pub(crate) sync: [u32; 2],
    pub(crate) access: [u32; 2],
}

/// What a group of an unknown type or an entry with a value outside the
/// title's mappings becomes: everything before, everything after.
pub(crate) const FULL: Global = Global { sync: [SYNC_ALL, SYNC_ALL], access: [ACCESS_COMMON, ACCESS_COMMON] };

impl Global {
    /// Whether what follows it reads indirect arguments behind it: SyncAfter
    /// covers execute-indirect and AccessAfter names indirect arguments or
    /// any access (the test vkd3d-proton makes,
    /// `d3d12_barrier_invalidates_indirect_arguments`).
    pub(crate) fn orders_indirect(&self) -> bool {
        self.sync[1] & (SYNC_ALL | SYNC_EXECUTE_INDIRECT) != 0
            && (self.access[1] == ACCESS_COMMON || self.access[1] & ACCESS_INDIRECT_ARGUMENT != 0)
    }

    /// Whether D3D12 takes its access pair in a global barrier. A global
    /// barrier changes no texture's layout, so it "may not be used in
    /// transitions that otherwise would require a layout change"
    /// (Microsoft's D3D12EnhancedBarriers.md, "Global Barriers"; the debug
    /// layer's id 1331, and the list does not close): the accesses a
    /// texture can be given, before and after together, must be ones a
    /// single layout allows ([`LAYOUTS`]; that this is the runtime's test
    /// is read from its two refusals, DEPTH_STENCIL_WRITE to
    /// SHADER_RESOURCE and the rule for COMMON, not from the
    /// specification). Any access before (COMMON) goes with any after
    /// alone, and NO_ACCESS is no global barrier's.
    fn global_takes(&self) -> bool {
        let [before, after] = self.access;
        if before == ACCESS_COMMON || after == ACCESS_COMMON {
            return after == ACCESS_COMMON && before != ACCESS_NO_ACCESS;
        }
        if before == ACCESS_NO_ACCESS || after == ACCESS_NO_ACCESS {
            return false;
        }
        let textures = (before | after) & LAYOUTS.iter().fold(0, |all, l| all | l);
        LAYOUTS.iter().any(|layout| textures & !layout == 0)
    }

    /// Whether its values are in the image of the title's mappings.
    fn known(&self) -> bool {
        let access = |a: u32| a == ACCESS_NO_ACCESS || a & !ACCESS_IMAGE == 0;
        self.sync.iter().all(|&s| s & !SYNC_IMAGE == 0) && self.access.iter().all(|&a| access(a))
    }

    #[cfg(feature = "diagnostics")]
    pub(crate) fn text(&self) -> String {
        format!(
            "sync {}>{} access {}>{}",
            sync_name(self.sync[0]),
            sync_name(self.sync[1]),
            access_name(self.access[0]),
            access_name(self.access[1])
        )
    }
}

#[cfg(feature = "diagnostics")]
const SYNC_NAMES: [(u32, &str); 19] = [
    (0x1, "ALL"),
    (0x2, "DRAW"),
    (0x4, "INDEX_INPUT"),
    (0x8, "VERTEX_SHADING"),
    (0x10, "PIXEL_SHADING"),
    (0x20, "DEPTH_STENCIL"),
    (0x40, "RENDER_TARGET"),
    (0x80, "COMPUTE_SHADING"),
    (0x100, "RAYTRACING"),
    (0x200, "COPY"),
    (0x400, "RESOLVE"),
    (0x800, "EXECUTE_INDIRECT"),
    (0x1000, "ALL_SHADING"),
    (0x2000, "NON_PIXEL_SHADING"),
    (0x4000, "EMIT_RTAS_POSTBUILD_INFO"),
    (0x8000, "CLEAR_UAV"),
    (0x80_0000, "BUILD_RTAS"),
    (0x100_0000, "COPY_RTAS"),
    (0x8000_0000, "SPLIT"),
];

#[cfg(feature = "diagnostics")]
const ACCESS_NAMES: [(u32, &str); 18] = [
    (0x1, "VERTEX_BUFFER"),
    (0x2, "CONSTANT_BUFFER"),
    (0x4, "INDEX_BUFFER"),
    (0x8, "RENDER_TARGET"),
    (0x10, "UNORDERED_ACCESS"),
    (0x20, "DEPTH_STENCIL_WRITE"),
    (0x40, "DEPTH_STENCIL_READ"),
    (0x80, "SHADER_RESOURCE"),
    (0x100, "STREAM_OUTPUT"),
    (0x200, "INDIRECT_ARGUMENT"),
    (0x400, "COPY_DEST"),
    (0x800, "COPY_SOURCE"),
    (0x1000, "RESOLVE_DEST"),
    (0x2000, "RESOLVE_SOURCE"),
    (0x4000, "RTAS_READ"),
    (0x8000, "RTAS_WRITE"),
    (0x1_0000, "SHADING_RATE_SOURCE"),
    (0x8000_0000, "NO_ACCESS"),
];

/// The names of the bits of `value`, joined by `|`; bits without a name in
/// hex; `zero` for none.
#[cfg(feature = "diagnostics")]
fn bit_names(value: u32, names: &[(u32, &str)], zero: &str) -> String {
    if value == 0 {
        return zero.to_owned();
    }
    let mut text = String::new();
    let mut left = value;
    for &(bit, name) in names {
        if value & bit != 0 {
            if !text.is_empty() {
                text.push('|');
            }
            text.push_str(name);
            left &= !bit;
        }
    }
    if left != 0 {
        if !text.is_empty() {
            text.push('|');
        }
        text.push_str(&format!("{left:#x}"));
    }
    text
}

#[cfg(feature = "diagnostics")]
fn sync_name(sync: u32) -> String {
    bit_names(sync, &SYNC_NAMES, "NONE")
}

#[cfg(feature = "diagnostics")]
fn access_name(access: u32) -> String {
    bit_names(access, &ACCESS_NAMES, "COMMON")
}

#[cfg(feature = "diagnostics")]
fn layout_name(layout: u32) -> String {
    if layout == u32::MAX { "UNDEFINED".to_owned() } else { layout.to_string() }
}

/// What a title call states, read.
#[derive(Default)]
pub(crate) struct Read {
    /// Entries kept, as global barriers, in the title's order.
    pub(crate) kept: Vec<Global>,
    /// Entries dropped: SyncBefore NONE; SyncAfter NONE (SyncBefore not).
    pub(crate) dropped: [u32; 2],
    /// Whether a kept entry orders execute-indirect after it
    /// ([`Global::orders_indirect`]).
    pub(crate) orders_indirect: bool,
    /// Kept entries given the clamp's read ([`Read::widen`]).
    widened: u32,
    /// Kept entries given any access ([`Read::host_access`]).
    any_access: u32,
    /// The call's texture entries as barriers on the host textures, in the
    /// title's order ([`Read::texture`]), and the host textures they
    /// borrow.
    textures: Vec<Texture>,
    // Reuse both halves of a discard-zero bracket on this recording thread.
    zero_first: Vec<Texture>,
    zero_then: Vec<Texture>,
    copies: Vec<std::sync::Arc<crate::resource::HostTexture>>,
    /// What each of `textures` says of its texture to the list
    /// (`crate::host::HostList::stated`): its place in `copies`, and
    /// whether the entry goes to a layout the title writes it in.
    says: Vec<(usize, bool)>,
    /// The entries that take a depth texture with a colour twin into
    /// UNORDERED_ACCESS (true) or out of it: the texture's place in
    /// `copies`, its twin and the entry's subresource range. The twin is
    /// given what the depth texture holds behind the first kind, the depth
    /// texture what the twin holds ahead of the second (not where the
    /// other layout is UNDEFINED: nothing is held).
    twins: Vec<(bool, usize, std::sync::Arc<crate::resource::Twin>, [u32; 6])>,
    /// Pure UAV dependencies on the legacy colour and optional plane twin.
    twin_waits: Vec<std::sync::Arc<crate::resource::Twin>>,
    /// When enabled, every entry naming a depth texture with a twin, in the title's
    /// order ([`TwinStep`]): what the call does to the list's twin ledger.
    twin_steps: Vec<TwinStep>,
    /// For each of `twins`: its copy into the twin is left out, the list's
    /// twin ledger proving the twin already holds what it would copy
    /// ([`TwinLedger::step`], `LARP_TWIN_LEDGER`).
    twin_skip: Vec<bool>,
    /// For each of `twins`: whether `HostList::twin_out` actually executed the
    /// colour twin copy into the depth texture (`TwinOut::colour_copied`),
    /// never set when gated out by `LARP_TWIN_ASKED_GATE` or skipped.
    twin_copied: Vec<bool>,
    /// The host textures of the call's entries that drop their contents
    /// ([`Texture::discards_contents`]), each once: whose depth/twin sync
    /// proofs the call ends ([`twin_discard_scope`]).
    discarded: Vec<usize>,
    /// Some texture of `discarded` lives in the alias pool's shared memory
    /// ([`alias_pooled`]).
    discarded_pooled: bool,
    /// Texture entries whose texture has no host texture (the host refused
    /// it): not passed.
    refused: u32,
    /// Diagnostics: resource and index in `textures` for whole-texture
    /// barriers, in recording order, and resources named by a range.
    #[cfg(feature = "diagnostics")]
    told: Vec<(usize, usize)>,
    #[cfg(feature = "diagnostics")]
    ranged_named: Vec<usize>,
    /// Diagnostic entries waiting to be counted after host lookups finish.
    #[cfg(feature = "diagnostics")]
    entries: Vec<(Global, Option<usize>)>,
}

/// The groups of a title call `(count, groups)`, read into `read` (emptied
/// first). A group of an unknown type or with a record count outside
/// 1..=1024, a call of more than 256 groups, and an entry with a value
/// outside the title's mappings, become [`FULL`] (counted).
pub(crate) fn read(count: u32, groups: *const u8, read: &mut Read) {
    read.kept.clear();
    read.dropped = [0; 2];
    read.orders_indirect = false;
    read.widened = 0;
    read.any_access = 0;
    read.textures.clear();
    read.copies.clear();
    read.says.clear();
    read.twins.clear();
    read.twin_waits.clear();
    read.twin_steps.clear();
    read.twin_skip.clear();
    read.discarded.clear();
    read.discarded_pooled = false;
    read.refused = 0;
    #[cfg(feature = "diagnostics")]
    {
        read.told.clear();
        read.ranged_named.clear();
        read.entries.clear();
    }
    if groups.is_null() || count > MOST_GROUPS {
        #[cfg(feature = "diagnostics")]
        stats::add(stats::UNKNOWN_GROUPS, 1);
        read.keep(FULL);
    } else {
        // SAFETY: the title passes `count` groups.
        let groups = unsafe { std::slice::from_raw_parts(groups.cast::<Group>(), count as usize) };
        for group in groups {
            if group.records.is_null() || group.count == 0 || group.count > MOST_RECORDS {
                #[cfg(feature = "diagnostics")]
                stats::add(stats::UNKNOWN_GROUPS, 1);
                read.keep(FULL);
                continue;
            }
            match group.kind {
                GROUP_BUFFER => {
                    // SAFETY: the group holds `count` buffer barriers.
                    let records = unsafe {
                        std::slice::from_raw_parts(group.records.cast::<BufferRecord>(), group.count as usize)
                    };
                    #[cfg(feature = "diagnostics")]
                    stats::add(stats::BUFFER_ENTRIES, u64::from(group.count));
                    for r in records {
                        let g = Global { sync: r.sync, access: r.access };
                        #[cfg(feature = "diagnostics")]
                        read.entries.push((g, Some(r.resource)));
                        read.take(g);
                    }
                }
                GROUP_TEXTURE => {
                    // SAFETY: the group holds `count` texture barriers.
                    let records = unsafe {
                        std::slice::from_raw_parts(group.records.cast::<TextureRecord>(), group.count as usize)
                    };
                    #[cfg(feature = "diagnostics")]
                    stats::add(stats::TEXTURE_ENTRIES, u64::from(group.count));
                    for r in records {
                        #[cfg(feature = "diagnostics")]
                        read.entries.push((Global { sync: r.sync, access: r.access }, None));
                        read.texture(r);
                    }
                }
                _ => {
                    #[cfg(feature = "diagnostics")]
                    stats::add(stats::UNKNOWN_GROUPS, 1);
                    read.keep(FULL);
                }
            }
        }
    }
    #[cfg(feature = "diagnostics")]
    {
        stats::entries(&read.entries);
        stats::add(stats::PASSED, read.kept.len() as u64);
        stats::add(stats::DROPPED_BEFORE, u64::from(read.dropped[0]));
        stats::add(stats::DROPPED_AFTER, u64::from(read.dropped[1]));
        stats::add(stats::CALLS, 1);
        stats::add(stats::TEXTURES_PASSED, read.textures.len() as u64);
        stats::add(stats::TEXTURES_REFUSED, u64::from(read.refused));
        if read.kept.is_empty() && read.textures.is_empty() {
            stats::add(stats::EMPTY_CALLS, 1);
        }
        if read.orders_indirect {
            stats::add(stats::CALLS_ORDERING_INDIRECT, 1);
        }
    }
}

/// `D3D12_BARRIER_FLAG_DISCARD`: prior texture contents are discarded across
/// the layout transition.
const BARRIER_FLAG_DISCARD: u32 = 1;

impl Texture {
    fn discards_contents(&self) -> bool {
        self.flags & BARRIER_FLAG_DISCARD != 0 || self.layout.contains(&LAYOUT_UNDEFINED)
    }

    fn ordering_boundary(&self) -> bool {
        self.flags != 0 || self.layout.contains(&LAYOUT_UNDEFINED)
            || self.access.contains(&ACCESS_NO_ACCESS) || self.sync.iter().any(|s| s & SYNC_SPLIT != 0)
    }
}

/// Queue-specific UAV / COMMON enhanced-barrier layout values that may touch a
/// depth texture's colour twin alongside generic `UNORDERED_ACCESS` / `COMMON`.
fn layout_touches_twin(layout: u32) -> bool {
    matches!(
        layout,
        LAYOUT_COMMON | LAYOUT_UNORDERED_ACCESS | 18 | 20 | 24 | 26
    )
}

/// `LARP_TWIN_SCOPED`: pure UAV waits on a depth texture's colour twin as
/// legacy resource UAV barriers instead of a global wait. On by default
/// (crisp 4K water, glass and shadows with zero artifacts across 25+
/// open-world runs); `LARP_TWIN_SCOPED=0|off|false|no` turns it off, and
/// unset it also follows the wider `VODKA_SCOPED_BARRIERS` opt-out
/// ([`scoped_barriers`], itself on by default). Both direct and compute
/// lists support legacy UAV barriers on the layer's own UAV textures. Never
/// use them to transition the title depth.
fn scoped_twins() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| twin_scoped_for(std::env::var("LARP_TWIN_SCOPED").ok().as_deref(), scoped_barriers))
}

/// [`scoped_twins`] for the variable's value (`None`: unset), with
/// `barriers` the wider scoped-barrier switch asked only when unset.
fn twin_scoped_for(value: Option<&str>, barriers: impl FnOnce() -> bool) -> bool {
    match value {
        None => barriers(),
        Some(v) => !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"),
    }
}

/// A legacy resource UAV wait cannot replace a layout change, a split,
/// or the wider ordering implied by COMMON or non-shading stages.
fn pure_twin_wait(r: &TextureRecord) -> bool {
    const SHADING: u32 = SYNC_VERTEX_SHADING | SYNC_PIXEL_SHADING | SYNC_COMPUTE_SHADING | SYNC_ALL_SHADING;
    r.flags == 0
        && r.layout == [LAYOUT_UNORDERED_ACCESS; 2]
        && r.access == [ACCESS_UNORDERED_ACCESS; 2]
        && r.sync.iter().all(|&s| s != SYNC_NONE && s & !SHADING == 0)
}

/// Pure decision helper for a depth-twin texture barrier: returns
/// `(emit_global, twin_copy)` where `twin_copy` is `Some(true)` for `twin_in`
/// (`depth -> twin`), `Some(false)` for `twin_out` (`twin -> depth`), or `None`.
///
/// The queue-specific unordered access layouts (20: direct, 26: compute)
/// count as `LAYOUT_UNORDERED_ACCESS`: entering one copies the depth into
/// its twin, leaving one copies the twin back. Adapted from tequila-smooth
/// Wave 12E, after NEAT v0.2.0 (clemthohere/NEAT-Xbox-compatibility-layer
/// 0b50429), GPL-3.0-or-later.
fn twin_barrier_actions(from: u32, to: u32, flags: u32) -> (bool, Option<bool>) {
    let is_uav = unordered_layout;
    let emit_global = layout_touches_twin(from) || layout_touches_twin(to);
    let discarded = (flags & BARRIER_FLAG_DISCARD) != 0;
    let copy = if is_uav(to) && !discarded && !is_uav(from) && from != LAYOUT_UNDEFINED {
        Some(true)
    } else if is_uav(from) && !discarded && !is_uav(to) && to != LAYOUT_UNDEFINED {
        Some(false)
    } else {
        None
    };
    (emit_global, copy)
}

/// Whether `layout` is an unordered access layout: the generic one or a
/// queue's own (20: direct, 26: compute).
pub(crate) fn unordered_layout(layout: u32) -> bool {
    matches!(layout, LAYOUT_UNORDERED_ACCESS | 20 | 26)
}

/// Drops every global another covers ([`global_subsumes`]), in place:
/// split halves and `NO_ACCESS` entries never cover anything. Adapted from
/// larp-more-better v0.7.0 (`subsume_globals`) via tequila-smooth Wave 13F,
/// GPL-3.0-or-later.
fn subsume_globals(globals: &mut [Global]) -> usize {
    if globals.len() <= 1 {
        return globals.len();
    }
    let mut out = 0;
    for read in 0..globals.len() {
        let g = globals[read];
        if globals[..out].iter().any(|&prev| global_subsumes(prev, g)) {
            continue;
        }
        let mut write = 0;
        for at in 0..out {
            let prev = globals[at];
            if !global_subsumes(g, prev) {
                globals[write] = prev;
                write += 1;
            }
        }
        globals[write] = g;
        out = write + 1;
    }
    out
}

fn global_subsumes(a: Global, b: Global) -> bool {
    !has_split(a)
        && !a.access.contains(&ACCESS_NO_ACCESS)
        && sync_covers(a.sync[0], b.sync[0])
        && sync_covers(a.sync[1], b.sync[1])
        && access_covers(a.access[0], b.access[0])
        && access_covers(a.access[1], b.access[1])
}

/// Whether an entry is one half of a split barrier (`SYNC_SPLIT` in either
/// sync slot). Split halves must keep identical access pairs and stay
/// paired (Microsoft's D3D12 Enhanced Barriers spec, "Split Barriers"), so
/// they are never merged, never used to cover another entry, and never
/// dropped by subsumption.
fn has_split(g: Global) -> bool {
    g.sync.iter().any(|&s| s & SYNC_SPLIT != 0)
}

/// Expands the aggregate sync scopes to the scopes they supersede
/// (Microsoft's D3D12 Enhanced Barriers spec, "Aggregate Synchronization
/// Scopes"): `DRAW` supersedes `INDEX_INPUT`, `VERTEX_SHADING`,
/// `PIXEL_SHADING`, `DEPTH_STENCIL` and `RENDER_TARGET`;
/// `ALL_SHADING` supersedes `VERTEX_SHADING`, `PIXEL_SHADING` and
/// `COMPUTE_SHADING`. Every other bit (including `SPLIT`) is kept as-is,
/// so an aggregate made only of its constituents does not claim the
/// aggregate bit itself: coverage stays conservative.
///
/// Adapted from OceanDrive `58d4718b8b` (the same-sync merge and
/// subsumption pass in `victory-gpu`'s `barriers.rs`).
fn expand_sync(s: u32) -> u32 {
    let mut bits = s;
    if s & SYNC_DRAW != 0 {
        bits |= SYNC_INDEX_INPUT | SYNC_VERTEX_SHADING | SYNC_PIXEL_SHADING | SYNC_DEPTH_STENCIL | SYNC_RENDER_TARGET;
    }
    if s & SYNC_ALL_SHADING != 0 {
        bits |= SYNC_VERTEX_SHADING | SYNC_PIXEL_SHADING | SYNC_COMPUTE_SHADING;
    }
    bits
}

/// Whether sync scope `a` covers every stage of sync scope `b`, with
/// aggregate scopes expanded on both sides ([`expand_sync`]). `ALL`
/// covers everything.
fn sync_covers(a: u32, b: u32) -> bool {
    a & SYNC_ALL != 0 || expand_sync(a) & expand_sync(b) == expand_sync(b)
}

/// Whether access mask `a` covers access mask `b` on one side of a
/// barrier. `ACCESS_COMMON` is a wildcard: as `AccessBefore` it implies
/// the set of all write accesses, and as `AccessAfter` the data must be
/// available for any layout-compatible access (Microsoft's spec), so it
/// covers any specific access -- but never `NO_ACCESS`, which means no
/// access at all and is covered only by itself. Only `COMMON` covers
/// `COMMON`, whose zero value would pass every bitwise subset test.
fn access_covers(a: u32, b: u32) -> bool {
    a == b
        || (a == ACCESS_COMMON && b != ACCESS_NO_ACCESS)
        || (a != ACCESS_NO_ACCESS && b != ACCESS_NO_ACCESS && b != ACCESS_COMMON && a & b == b)
}

/// The union of two access masks for a merged barrier, or `None` when
/// either is `NO_ACCESS`: a `NO_ACCESS` side flushes and invalidates
/// nothing, so unioning it with a real access would invent work the
/// entry never asked for. `COMMON` absorbs any specific access.
fn merge_access(a: u32, b: u32) -> Option<u32> {
    if a == ACCESS_NO_ACCESS || b == ACCESS_NO_ACCESS {
        return None;
    }
    Some(if a == ACCESS_COMMON || b == ACCESS_COMMON { ACCESS_COMMON } else { a | b })
}

/// The `LARP_BARRIER_MERGE=0` kill-switch setting for a raw env value:
/// only `0` (after trimming) disables the merge, anything else --
/// including an unset variable -- leaves it on, so an A/B run differs
/// only by that one variable.
fn barrier_merge_setting(value: Option<&str>) -> bool {
    !matches!(value.map(str::trim), Some("0"))
}

/// Whether the same-sync merge and subsumption in [`dedup_globals`] run
/// (default on; `LARP_BARRIER_MERGE=0` turns them off for A/B runs,
/// leaving only the exact-duplicate removal and `FULL` collapse).
fn barrier_merge_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| barrier_merge_setting(std::env::var("LARP_BARRIER_MERGE").ok().as_deref()))
}

/// Deduplicates, same-sync merges, and subsumption-prunes `Global` barriers
/// in place within a single call (see [`dedup_globals_with`]), collapses the
/// slice to `[FULL]` when `FULL` is already present.
fn dedup_globals(kept: &mut Vec<Global>) {
    dedup_globals_with(kept, barrier_merge_enabled());
}

/// [`dedup_globals`] with the merge and subsumption pass switched by
/// `merge_enabled` (the `LARP_BARRIER_MERGE` kill-switch). When it is
/// on, entries with identical sync masks first merge by unioning both
/// access slots -- only where neither side is `NO_ACCESS` and the
/// combined pair is still one D3D12 takes in a global barrier
/// ([`Global::global_takes`]) -- and an entry then drops when another
/// entry in the same call covers it on both sync and both access slots
/// ([`sync_covers`], [`access_covers`]). Split entries take no part in
/// either step. When it is off, only the exact-duplicate removal and
/// `FULL` collapse below run.
fn dedup_globals_with(kept: &mut Vec<Global>, merge_enabled: bool) {
    let n = compact_globals(kept, merge_enabled);
    kept.truncate(n);
}

fn compact_globals(kept: &mut [Global], merge_enabled: bool) -> usize {
    if kept.len() < 2 {
        return kept.len();
    }
    if merge_enabled {
        if kept.contains(&FULL) {
            // `FULL` covers every non-split entry; split halves keep
            // their pairing beside it.
            let mut n = 0;
            for i in 0..kept.len() {
                if has_split(kept[i]) {
                    kept[n] = kept[i];
                    n += 1;
                }
            }
            kept.copy_within(..n, 1);
            kept[0] = FULL;
            return n + 1;
        }
        // 1. Merge entries with identical sync masks when neither uses
        //    `NO_ACCESS` and the combined access pair still satisfies
        //    `Global::global_takes()`.
        let mut merged = 0;
        'next: for i in 0..kept.len() {
            let g = kept[i];
            if !has_split(g) {
                for prev in &mut kept[..merged] {
                    // Equal sync masks also imply the same split status.
                    if prev.sync == g.sync
                        && let (Some(a0), Some(a1)) =
                            (merge_access(prev.access[0], g.access[0]), merge_access(prev.access[1], g.access[1]))
                    {
                        let candidate = Global { sync: prev.sync, access: [a0, a1] };
                        if candidate.global_takes() {
                            *prev = candidate;
                            continue 'next;
                        }
                    }
                }
            }
            kept[merged] = g;
            merged += 1;
        }
        // 2. Drop entries covered on both sync and both access slots by
        //    another entry in the same call (mutually equivalent entries keep
        //    the earliest). Split entries are neither dropped nor coverers.
        let covers = |a: Global, b: Global| {
            sync_covers(a.sync[0], b.sync[0])
                && sync_covers(a.sync[1], b.sync[1])
                && access_covers(a.access[0], b.access[0])
                && access_covers(a.access[1], b.access[1])
        };
        let mut write = 0;
        // Coverage is transitive (subset of expanded masks, with
        // COMMON/ALL at the top). A removed earlier coverer is itself
        // covered by a survivor or a strictly broader later entry.
        for i in 0..merged {
            let g = kept[i];
            let covered = !has_split(g) && (
                kept[..write].iter().any(|&other| !has_split(other) && covers(other, g))
                || kept[i + 1..merged].iter().any(|&other| !has_split(other) && covers(other, g) && !covers(g, other))
            );
            if !covered {
                kept[write] = g;
                write += 1;
            }
        }
        return write;
    }
    if kept.contains(&FULL) {
        kept[0] = FULL;
        return 1;
    }
    let mut write = 0;
    for read in 0..kept.len() {
        let g = kept[read];
        if !kept[..write].contains(&g) {
            kept[write] = g;
            write += 1;
        }
    }
    write
}

impl Read {
    /// The kept entries that order execute-indirect after them also order
    /// the clamp's read of the record, a compute shader's (`crate::indirect`)
    /// that stands between them and the fetch: SyncAfter EXECUTE_INDIRECT gets
    /// COMPUTE_SHADING, AccessAfter INDIRECT_ARGUMENT gets SHADER_RESOURCE.
    /// (vkd3d-proton's mapping of the two has both already; D3D12 does not
    /// promise it.)
    fn widen(&mut self) {
        for g in &mut self.kept {
            let before = *g;
            if g.sync[1] & SYNC_EXECUTE_INDIRECT != 0 {
                g.sync[1] |= SYNC_COMPUTE_SHADING;
            }
            if g.access[1] & ACCESS_INDIRECT_ARGUMENT != 0 {
                g.access[1] |= ACCESS_SHADER_RESOURCE;
            }
            self.widened += u32::from(*g != before);
        }
    }

    /// The kept entries whose access pair D3D12 refuses in a global barrier
    /// ([`Global::global_takes`]: the title states them of one buffer)
    /// keep their syncs, which order, and name any access before and
    /// after.
    fn host_access(&mut self) {
        for g in &mut self.kept {
            if !g.global_takes() {
                g.access = [ACCESS_COMMON, ACCESS_COMMON];
                self.any_access += 1;
            }
        }
        #[cfg(feature = "diagnostics")]
        stats::add(stats::ANY_ACCESS, u64::from(self.any_access));
    }

    /// One texture entry of a group, as a barrier on the texture's host
    /// texture (made now if it is not: the module's notes), with what it
    /// says to the list and to the texture's twin.
    fn texture(&mut self, r: &TextureRecord) {
        use windows::core::Interface;
        let resource = r.resource as crate::object::This;
        let Some((copy, twin)) = (!resource.is_null()).then(|| crate::resource::host_side(resource)).flatten() else {
            self.refused += 1;
            return;
        };
        // A texture of the layer's own (an object at a loaded handle,
        // `crate::resource::HostTexture::rest`): its uses move it.
        if copy.rest().is_some() {
            return;
        }
        let depth_unordered = crate::resource::depth_and_unordered(resource);
        let resource = copy.texture.as_raw();
        let at = match self.copies.iter().position(|c| std::sync::Arc::ptr_eq(c, &copy)) {
            Some(at) => at,
            None => {
                self.copies.push(copy);
                self.copies.len() - 1
            }
        };
        if let Some(twin) = twin {
            let [from, to] = r.layout;
            let (emit_global, copy) = twin_barrier_actions(from, to, r.flags);
            // A lazy depth plane twin is made before shaders can write it:
            // here, where the title takes the depth texture into unordered
            // access, ahead of the copy into the twins, a scoped wait's
            // snapshot and every dispatch behind (whenever its views are
            // mirrored). Adapted from VODKA v0.8.0, GPL-3.0-or-later.
            if unordered_layout(to)
                && twin.has_plane()
                && twin.plane_if_made().is_none()
                && crate::descriptor::host::has_registered_depth_plane_uav(r.resource)
            {
                let _ = twin.plane_or_make();
            }
            if emit_global && scoped_twins() && pure_twin_wait(r) {
                self.twin_waits.push(twin.clone());
            } else if emit_global {
                // The shaders' unordered access is the twin's, a texture the
                // entry does not name: its sync and access also as a global
                // barrier when entering, leaving, or staying in a twin layout.
                self.take(Global { sync: r.sync, access: r.access });
            }
            // `HostList::twin_out` reports `TwinOut::colour_copied` directly,
            // and `HostList::twin_in` reports whether its copy executed, so
            // `TwinLedger` never assumes a gated-out or skipped copy ran.
            if ledger_enabled() {
                let depth = &self.copies[at];
                let range = direct_range(depth.shape(), r.sub);
                self.twin_steps.push(TwinStep {
                    depth: resource as usize,
                    colour: twin.colour.texture.as_raw() as usize,
                    eligible: range.is_some()
                        && twin.through.is_none()
                        && !twin.has_plane()
                        && twin.copies_keep_pair(r.sub)
                        && ledger_access(r)
                        && !alias_pooled(&depth.texture),
                    layout: r.layout,
                    sub: range.unwrap_or(r.sub),
                    flags: r.flags,
                    twin: copy.map(|into_twin| (into_twin, self.twins.len())),
                });
            }
            if let Some(into_twin) = copy {
                self.twins.push((into_twin, at, twin, r.sub));
            }
        }
        self.push_texture(at, resource, r, depth_unordered);
    }

    // Copies of one direction already run together on the same side
    // of the title barriers. Only join consecutive direct copies of the
    // same pair. Keep every original layout statement and wait, and keep
    // the original indices when the opt-in ledger needs them.
    fn batch_twin_copies(&mut self) {
        if self.twins.len() < 2 || !self.twin_steps.is_empty() || self.textures.iter().any(Texture::ordering_boundary) {
            return;
        }
        compact_twin_copies(&mut self.twins, |at, twin, other| {
            (std::sync::Arc::ptr_eq(twin, other) && twin.through.is_none() && !twin.has_plane())
                .then(|| self.copies[at].shape())
        });
    }

    fn push_texture(&mut self, at: usize, resource: *mut core::ffi::c_void, r: &TextureRecord, depth_unordered: bool) {
        let [before, after] = [0, 1].map(|i| side(r.layout[i], r.access[i], r.sync[i], depth_unordered));
        #[cfg(feature = "diagnostics")]
        if r.sub[1] != 0 || r.sub[0] != ALL_SUBRESOURCES {
            self.ranged_named.push(r.resource);
        } else {
            self.told.push((r.resource, self.textures.len()));
        }
        self.textures.push(Texture {
            sync: [before.2, after.2],
            access: [before.1, after.1],
            layout: [before.0, after.0],
            resource,
            sub: r.sub,
            flags: r.flags,
        });
        // Preserve the title's write intent even when a depth twin or a
        // graphics-only layout is represented by COMMON on the host.
        self.says.push((at, written_layout(r.layout[1])));
    }

    /// Finalize the reusable buffers before publishing any layout. The list,
    /// folded preludes and immediate recording all consume these same tuples.
    fn prepare_for_list(&mut self, compute: bool) {
        self.widen();
        self.host_access();
        dedup_globals(&mut self.kept);
        if compute {
            // A graphics-only read layout becomes writable COMMON on
            // compute. Its title spelling alone cannot preserve a proof.
            for step in &mut self.twin_steps {
                step.eligible &= step.layout.iter().all(|&layout| {
                    unordered_layout(layout) || twin_read_only_layout(compute_layout(layout))
                });
            }
            for global in &mut self.kept {
                *global = sanitize_compute_global(global);
            }
            for texture in &mut self.textures {
                *texture = sanitize_compute_texture(texture);
            }
        }
    }

    #[cfg(test)]
    fn statements(&self) -> impl Iterator<Item = (usize, &Texture, bool)> {
        self.textures.iter().zip(&self.says).map(|(texture, &(at, written))| (at, texture, written))
    }

    fn keep(&mut self, g: Global) {
        self.orders_indirect |= g.orders_indirect();
        self.kept.push(g);
    }

    /// One entry of a group: kept, dropped, or made [`FULL`].
    fn take(&mut self, g: Global) {
        if !g.known() {
            #[cfg(feature = "diagnostics")]
            stats::add(stats::UNKNOWN_VALUES, 1);
            self.keep(FULL);
        } else if g.sync[0] == SYNC_NONE {
            self.dropped[0] += 1;
        } else if g.sync[1] == SYNC_NONE {
            self.dropped[1] += 1;
        } else {
            self.keep(g);
        }
    }
}

/// The ops line of a title call `(count, groups)` that [`read`] read into
/// `read`: each entry in the title's order, then what was kept, and what the
/// host was given (`recorded`).
#[cfg(feature = "diagnostics")]
pub(crate) fn describe(count: u32, groups: *const u8, read: &Read, recorded: &str) -> String {
    let mut text = String::from("title barriers:");
    if groups.is_null() || count > MOST_GROUPS {
        text.push_str(&format!(" {count} groups at {groups:?}: not read"));
    } else {
        // SAFETY: as in `read`.
        let groups = unsafe { std::slice::from_raw_parts(groups.cast::<Group>(), count as usize) };
        let mut first = true;
        for group in groups {
            let mut entry = |s: String| {
                text.push_str(if first { " " } else { "; " });
                text.push_str(&s);
                first = false;
            };
            match group.kind {
                _ if group.records.is_null() || group.count == 0 || group.count > MOST_RECORDS => {
                    entry(format!("group of type {} with {} records: not read", group.kind, group.count))
                }
                GROUP_BUFFER => {
                    // SAFETY: as in `read`.
                    let records = unsafe {
                        std::slice::from_raw_parts(group.records.cast::<BufferRecord>(), group.count as usize)
                    };
                    for r in records {
                        let range = if (r.offset, r.size) == (0, u64::MAX) {
                            String::new()
                        } else {
                            format!(" range {:#x}+{:#x}", r.offset, r.size)
                        };
                        entry(format!(
                            "buffer {:#x}{range} {}",
                            r.resource,
                            Global { sync: r.sync, access: r.access }.text()
                        ));
                    }
                }
                GROUP_TEXTURE => {
                    // SAFETY: as in `read`.
                    let records = unsafe {
                        std::slice::from_raw_parts(group.records.cast::<TextureRecord>(), group.count as usize)
                    };
                    for r in records {
                        let s = r.sub;
                        entry(format!(
                            "texture {:#x} sub {}+{} {}+{} plane {}+{} {} layout {}>{} flags {:#x}",
                            r.resource,
                            s[0],
                            s[1],
                            s[2],
                            s[3],
                            s[4],
                            s[5],
                            Global { sync: r.sync, access: r.access }.text(),
                            layout_name(r.layout[0]),
                            layout_name(r.layout[1]),
                            r.flags
                        ));
                    }
                }
                kind => entry(format!("group of unknown type {kind} with {} records", group.count)),
            }
        }
    }
    let widened = if read.widened > 0 {
        format!(" ({} given COMPUTE_SHADING / SHADER_RESOURCE for the clamp's read)", read.widened)
    } else {
        String::new()
    };
    let widened = if read.any_access > 0 {
        format!("{widened} ({} given any access: pairs no global barrier takes)", read.any_access)
    } else {
        widened
    };
    text.push_str(&format!(
        " -> {} global{widened}, {} dropped (SyncBefore NONE {}, SyncAfter NONE {}){}; {recorded}",
        read.kept.len(),
        read.dropped[0] + read.dropped[1],
        read.dropped[0],
        read.dropped[1],
        if read.orders_indirect { ", orders execute-indirect" } else { "" },
    ));
    text
}

/// A wait of the layer's own: what follows it, and why.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wait {
    /// Before a copy on the card (`crate::list` `copy_owned`, the texture
    /// and buffer copies of memory the GPU owns).
    CopyBefore,
    /// Between the two copies through a list buffer of `copy_owned`.
    CopyBetween,
    /// After a copy on the card.
    CopyAfter,
    /// Before the byte dump's copies (`LARP_DUMP_DRAW_BYTES`).
    #[cfg(feature = "diagnostics")]
    Dump,
}

impl Wait {
    /// The global barrier it is: from the accesses that may have written
    /// what follows reads, to the access that follows.
    /// - After the clamp: its compute writes before; the fetch after.
    /// - Before a copy: earlier accesses, including copies and uploads
    ///   recorded outside this helper; the copy after, named by its sync.
    /// - Between the two copies through a list buffer: the first copy's
    ///   read of a range the second writes.
    /// - After a copy: its reads and writes before; anything after.
    /// - Before the dump's copies: anything before; the copies after.
    ///
    /// A global barrier whose access before is any (COMMON) has any after:
    /// D3D12 refuses another (the list does not close; vkd3d-proton takes
    /// it), so such a wait names what follows by its sync.
    fn global(self) -> Global {
        match self {
            Wait::CopyBefore => Global { sync: [SYNC_ALL, SYNC_COPY], access: [ACCESS_COMMON, ACCESS_COMMON] },
            Wait::CopyBetween => Global { sync: [SYNC_COPY, SYNC_COPY], access: [ACCESS_COPY_SOURCE, ACCESS_COPY_DEST] },
            Wait::CopyAfter => Global { sync: [SYNC_COPY, SYNC_ALL], access: [ACCESS_COPY_SOURCE | ACCESS_COPY_DEST, ACCESS_COMMON] },
            #[cfg(feature = "diagnostics")]
            Wait::Dump => Global { sync: [SYNC_ALL, SYNC_COPY], access: [ACCESS_COMMON, ACCESS_COMMON] },
        }
    }

    #[cfg(feature = "diagnostics")]
    fn name(self) -> &'static str {
        match self {
            Wait::CopyBefore => "before a copy on the card",
            Wait::CopyBetween => "between the copies through a list buffer",
            Wait::CopyAfter => "after a copy on the card",
            Wait::Dump => "before the dump's copies of the draw above",
        }
    }

    #[cfg(feature = "diagnostics")]
    fn site(self) -> usize {
        match self {
            Wait::CopyBefore => stats::SITE_COPY_BEFORE,
            Wait::CopyBetween => stats::SITE_COPY_BETWEEN,
            Wait::CopyAfter => stats::SITE_COPY_AFTER,
            Wait::Dump => stats::SITE_DUMP,
        }
    }
}

/// Records the wait after an indirect-argument clamp on `list`'s scratch
/// buffer `dst`, scoped strictly to `dst` instead of a global pipeline barrier
/// so unrelated GPU work is not stalled. Leaves the indirect epoch untouched.
pub(crate) fn clamp_after(list: &HostList, dst: &ID3D12Resource) {
    #[cfg(feature = "diagnostics")]
    {
        let global = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_EXECUTE_INDIRECT],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_INDIRECT_ARGUMENT],
        };
        list.note_op(|| format!("wait (ours, after a clamp): buffer {}", global.text()));
        recorded(list, stats::SITE_CLAMP_AFTER);
        crate::passes::by(stats::SITE_CLAMP_AFTER);
    }
    list.note_gpu_barrier_work();
    let barrier = Buffer {
        sync: [SYNC_COMPUTE_SHADING, SYNC_EXECUTE_INDIRECT],
        access: [ACCESS_UNORDERED_ACCESS, ACCESS_INDIRECT_ARGUMENT],
        resource: dst.as_raw(),
        offset: 0,
        size: u64::MAX,
    };
    record_buffers(list, &[barrier]);
}

fn record_buffers(list: &HostList, barriers: &[Buffer]) {
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_BUFFER,
        NumBarriers: barriers.len() as u32,
        Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: barriers.as_ptr().cast() },
    };
    // SAFETY: Buffer matches D3D12_BUFFER_BARRIER. Callers hold the
    // resources and the slice through this call on an open list.
    unsafe { list.list7.Barrier(&[group]) };
}

fn card_copy_barriers_before(
    compute: bool,
    src: Option<*mut core::ffi::c_void>,
    dst: *mut core::ffi::c_void,
    dst_was_readable: bool,
) -> ([Buffer; 2], usize) {
    let shader_sync = if compute { SYNC_COMPUTE_SHADING } else { SYNC_ALL_SHADING };
    // Graphics root/table descriptors use DATA_STATIC_WHILE_SET_AT_EXECUTE, which
    // requires SYNC_DRAW on direct lists in addition to shader/compute stages.
    let dst_read_sync = if compute { SYNC_COMPUTE_SHADING } else { SYNC_DRAW | SYNC_ALL_SHADING };
    // Scope source waits strictly to GPU buffer writers (UAV shaders, ClearUAV,
    // prior copies), never SYNC_ALL / ACCESS_COMMON, which drains graphics
    // RTV/DSV/OM/RT stages and flushes all caches on every snapshot copy.
    let writer_sync = shader_sync | SYNC_CLEAR_UAV | SYNC_COPY;
    let writer_access = ACCESS_UNORDERED_ACCESS | ACCESS_COPY_DEST;
    let mut barriers = [Buffer {
        sync: [0, 0],
        access: [0, 0],
        resource: std::ptr::null_mut(),
        offset: 0,
        size: u64::MAX,
    }; 2];
    let mut count = 0;
    if dst_was_readable {
        barriers[count] = Buffer {
            sync: [dst_read_sync, SYNC_COPY],
            access: [ACCESS_CONSTANT_BUFFER | ACCESS_SHADER_RESOURCE, ACCESS_COPY_DEST],
            resource: dst,
            offset: 0,
            size: u64::MAX,
        };
        count += 1;
    }
    if let Some(src) = src {
        barriers[count] = Buffer {
            sync: [writer_sync, SYNC_COPY],
            access: [writer_access, ACCESS_COPY_SOURCE],
            resource: src,
            offset: 0,
            size: u64::MAX,
        };
        count += 1;
    }
    (barriers, count)
}

fn card_copy_barriers_after(
    compute: bool,
    src: Option<*mut core::ffi::c_void>,
    dst: *mut core::ffi::c_void,
) -> ([Buffer; 2], usize) {
    let shader_sync = if compute { SYNC_COMPUTE_SHADING } else { SYNC_ALL_SHADING };
    let dst_read_sync = if compute { SYNC_COMPUTE_SHADING } else { SYNC_DRAW | SYNC_ALL_SHADING };
    // CopyBufferRegion only reads `src`; only subsequent GPU buffer writes need
    // WAR ordering after `SYNC_COPY`, never a full-GPU SYNC_ALL / ACCESS_COMMON stall.
    let writer_sync = shader_sync | SYNC_CLEAR_UAV | SYNC_COPY;
    let writer_access = ACCESS_UNORDERED_ACCESS | ACCESS_COPY_DEST;
    let mut barriers = [Buffer {
        sync: [SYNC_COPY, dst_read_sync],
        access: [ACCESS_COPY_DEST, ACCESS_CONSTANT_BUFFER | ACCESS_SHADER_RESOURCE],
        resource: dst,
        offset: 0,
        size: u64::MAX,
    }; 2];
    let mut count = 1;
    if let Some(src) = src {
        barriers[count] = Buffer {
            sync: [SYNC_COPY, writer_sync],
            access: [ACCESS_COPY_SOURCE, writer_access],
            resource: src,
            offset: 0,
            size: u64::MAX,
        };
        count += 1;
    }
    (barriers, count)
}

/// Scoped enhanced buffer barriers before copying a GPU shadow into the list's
/// private `card_constants` slab (`HostList::card_constants_at` /
/// `HostList::card_srv_padded`).
///
/// Legacy `D3D12_RESOURCE_BARRIER_TYPE_UAV` only synchronizes UAV <-> UAV and
/// does not establish `SYNC_COPY` / `ACCESS_COPY_SOURCE` visibility after a
/// compute UAV write or enhanced `ALL_SHADING` barrier. Leaving
/// `indirect_epoch` and `synced_twin` untouched preserves cached snapshots and
/// depth-twin sync proofs across private slab copies.
pub(crate) fn card_copy_before(
    list: &HostList,
    src: Option<&ID3D12Resource>,
    dst: &ID3D12Resource,
    dst_was_readable: bool,
) {
    let (barriers, count) = card_copy_barriers_before(
        list.compute,
        src.map(Interface::as_raw),
        dst.as_raw(),
        dst_was_readable,
    );
    if count > 0 {
        record_buffers(list, &barriers[..count]);
    }
}

/// Scoped enhanced buffer barriers after copying into the list's private
/// `card_constants` slab: makes the slab readable as a CBV/SRV and releases
/// the shadow source from `SYNC_COPY` before subsequent GPU writes.
pub(crate) fn card_copy_after(
    list: &HostList,
    src: Option<&ID3D12Resource>,
    dst: &ID3D12Resource,
) {
    let (barriers, count) = card_copy_barriers_after(
        list.compute,
        src.map(Interface::as_raw),
        dst.as_raw(),
    );
    record_buffers(list, &barriers[..count]);
}

/// Only the copy side is known. Keep ALL/COMMON on the other side so
/// earlier uploads and clears, and later indirect reads, stay ordered on
/// both queue types. A self copy still uses the original three global waits.
fn copy_scope(
    phase: Wait,
    src: *mut core::ffi::c_void,
    dst: Option<*mut core::ffi::c_void>,
) -> Option<([Buffer; 2], usize)> {
    if dst == Some(src) || !matches!(phase, Wait::CopyBefore | Wait::CopyAfter) {
        return None;
    }
    let barrier = |resource, access| {
        let mut b = Buffer {
            sync: [SYNC_ALL, SYNC_COPY], access: [ACCESS_COMMON, access],
            resource, offset: 0, size: u64::MAX,
        };
        if phase == Wait::CopyAfter {
            b.sync.reverse();
            b.access.reverse();
        }
        b
    };
    let read = barrier(src, ACCESS_COPY_SOURCE);
    Some(match dst {
        Some(dst) => ([read, barrier(dst, ACCESS_COPY_DEST)], 2),
        None => ([read, read], 1),
    })
}

pub(crate) fn wait_for_copy(list: &HostList, phase: Wait, src: &ID3D12Resource, dst: Option<&ID3D12Resource>) {
    if scoped_barriers()
        && let Some((barriers, count)) = copy_scope(phase, src.as_raw(), dst.map(Interface::as_raw))
    {
        #[cfg(feature = "diagnostics")]
        {
            list.note_op(|| format!("wait (ours, {}): {count} scoped buffer barriers", phase.name()));
            recorded(list, phase.site());
            crate::passes::by(phase.site());
        }
        list.note_gpu_barrier_work();
        list.bump_indirect_epoch();
        record_buffers(list, &barriers[..count]);
    } else {
        wait(list, phase);
    }
}

/// Records the wait `wait` of the layer's own into `list`: its global
/// barrier ([`Wait::global`]).
pub(crate) fn wait(list: &HostList, wait: Wait) {
    #[cfg(feature = "diagnostics")]
    {
        let line = || format!("wait (ours, {}): global {}", wait.name(), wait.global().text());
        if wait == Wait::Dump {
            // (Not the dump's draw's number for what follows.)
            crate::capture::keep_last_op(|| list.note_op(line));
        } else {
            list.note_op(line);
        }
        recorded(list, wait.site());
    }
    #[cfg(feature = "diagnostics")]
    crate::passes::by(wait.site());
    list.note_gpu_barrier_work();
    list.bump_indirect_epoch();
    let global = wait.global();
    let global = if list.compute { sanitize_compute_global(&global) } else { global };
    record(&list.list7, &[global], &[]);
}

/// Compute-to-compute UAV barrier (`SYNC_COMPUTE_SHADING` + `ACCESS_UNORDERED_ACCESS`).
/// Used before `214cae4f6e1ef745` (exposure histogram sums) and on RR->SR fallback
/// (adapted from larp-more-better v0.6.1, GPL-3.0-or-later).
#[allow(dead_code)]
pub(crate) fn compute_uav(list: &HostList) {
    list.note_gpu_barrier_work();
    list.bump_indirect_epoch();
    let global = Global {
        sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING],
        access: [ACCESS_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS],
    };
    record(&list.list7, &[global], &[]);
}

/// Sanitizes an enhanced-barrier `D3D12_BARRIER_SYNC` mask for a
/// `D3D12_COMMAND_LIST_TYPE_COMPUTE` command list (`LARP_ASYNC_COMPUTE=1`).
fn compute_sync(sync: u32) -> u32 {
    // ALL, COMPUTE_SHADING, RAYTRACING, COPY, EXECUTE_INDIRECT, ALL_SHADING,
    // NON_PIXEL_SHADING, EMIT_POSTBUILD_INFO, CLEAR_UAV, BUILD/COPY RTAS, SPLIT.
    const VALID: u32 = SYNC_ALL | SYNC_COMPUTE_SHADING | 0x100 | SYNC_COPY | SYNC_EXECUTE_INDIRECT
        | SYNC_ALL_SHADING | 0x2000 | 0x4000 | 0x8000 | 0x80_0000 | 0x100_0000 | SYNC_SPLIT;
    if sync == SYNC_NONE || sync == SYNC_ALL {
        return sync;
    }
    let kept = sync & VALID;
    if kept & SYNC_ALL != 0 {
        return SYNC_ALL;
    }
    if sync & !VALID != 0 {
        kept | SYNC_COMPUTE_SHADING
    } else {
        kept
    }
}

/// Sanitizes one `(sync, access)` side of a global barrier for a
/// `D3D12_COMMAND_LIST_TYPE_COMPUTE` command list (`LARP_ASYNC_COMPUTE=1`).
fn compute_global_side(sync: u32, access: u32) -> (u32, u32) {
    let sync = compute_sync(sync);
    if sync == SYNC_NONE || access == ACCESS_NO_ACCESS {
        return (sync, ACCESS_NO_ACCESS);
    }
    // Valid on COMPUTE global barriers: COMMON(0), CONSTANT_BUFFER(0x2), UAV(0x10),
    // SRV(0x80), INDIRECT_ARGUMENT(0x200), COPY_DEST(0x400), COPY_SOURCE(0x800),
    // RTAS_READ(0x4000), RTAS_WRITE(0x8000).
    const VALID: u32 = 0x2 | 0x10 | 0x80 | 0x200 | 0x400 | 0x800 | 0x4000 | 0x8000;
    if access == ACCESS_COMMON {
        return (sync, ACCESS_COMMON);
    }
    let kept = access & VALID;
    if kept == 0 {
        // Purely graphics-stage access (e.g. RENDER_TARGET / DEPTH_STENCIL): do not
        // accidentally turn it into ACCESS_COMMON on a compute queue (#206).
        (SYNC_NONE, ACCESS_NO_ACCESS)
    } else {
        (sync, kept)
    }
}

/// Sanitizes an enhanced-barrier `D3D12_BARRIER_LAYOUT` value for a
/// `D3D12_COMMAND_LIST_TYPE_COMPUTE` command list.
fn compute_layout(layout: u32) -> u32 {
    match layout {
        LAYOUT_UNDEFINED
        | LAYOUT_COMMON
        | LAYOUT_GENERIC_READ
        | LAYOUT_UNORDERED_ACCESS
        | LAYOUT_SHADER_RESOURCE
        | LAYOUT_COPY_SOURCE
        | LAYOUT_COPY_DEST
        | 24..=29 => layout,
        // DIRECT_QUEUE_* -> COMPUTE_QUEUE_* in the same order. 16 and 17
        // are video encode layouts, outside both ranges.
        18..=23 => layout + 6,
        // Graphics-only layouts (RENDER_TARGET, DEPTH_STENCIL_*, RESOLVE_*, etc.)
        _ => LAYOUT_COMMON,
    }
}

/// Sanitizes one `(sync, access, layout)` side of a texture barrier for a
/// `D3D12_COMMAND_LIST_TYPE_COMPUTE` command list so every `(sync, access, layout)`
/// combination satisfies D3D12 Enhanced Barrier validation rules (#206).
fn compute_texture_side(sync: u32, access: u32, layout: u32) -> (u32, u32, u32) {
    let layout = compute_layout(layout);
    if layout == LAYOUT_UNDEFINED {
        return (SYNC_NONE, ACCESS_NO_ACCESS, LAYOUT_UNDEFINED);
    }
    let sync = compute_sync(sync);
    if sync == SYNC_NONE || access == ACCESS_NO_ACCESS {
        return (sync, ACCESS_NO_ACCESS, layout);
    }
    let layout_mask = texture_access_mask(layout);
    let is_common_layout = matches!(layout, LAYOUT_COMMON | 24);
    let kept = if access == ACCESS_COMMON && !is_common_layout { layout_mask } else { access & layout_mask };
    if kept == 0 && !is_common_layout {
        // Never emit ACCESS_COMMON (0) with a non-COMMON layout on COMPUTE (#206).
        return (SYNC_NONE, ACCESS_NO_ACCESS, layout);
    }
    // Expanding COMMON can introduce accesses outside the original scope,
    // e.g. COPY_SOURCE alongside an SRV in GENERIC_READ.
    let mut sync = sync;
    if !matches!(sync, SYNC_ALL | SYNC_SPLIT) {
        if kept & (ACCESS_COPY_SOURCE | ACCESS_COPY_DEST) != 0 {
            sync |= SYNC_COPY;
        }
        const SHADING: u32 = SYNC_COMPUTE_SHADING | SYNC_ALL_SHADING | 0x100; // includes RAYTRACING
        if (kept & ACCESS_SHADER_RESOURCE != 0 && sync & (SHADING | 0x80_0000) == 0)
            || (kept & ACCESS_UNORDERED_ACCESS != 0 && sync & (SHADING | 0x4000 | 0x8000) == 0)
        {
            sync |= SYNC_COMPUTE_SHADING;
        }
    }
    (sync, kept, layout)
}

fn sanitize_compute_global(b: &Global) -> Global {
    let (sb, ab) = compute_global_side(b.sync[0], b.access[0]);
    let (sa, aa) = compute_global_side(b.sync[1], b.access[1]);
    Global { sync: [sb, sa], access: [ab, aa] }
}

fn sanitize_compute_texture(b: &Texture) -> Texture {
    let (sb, ab, lb) = compute_texture_side(b.sync[0], b.access[0], b.layout[0]);
    let (sa, aa, la) = compute_texture_side(b.sync[1], b.access[1], b.layout[1]);
    Texture { sync: [sb, sa], access: [ab, aa], layout: [lb, la], ..*b }
}

// Adapted from Whiskey v0.1.1. Join consecutive rectangles along just
// one axis. Flat indices (including WHOLE) need the resource shape and
// must never be interpreted as mip ranges.
fn adjacent_transition(a: &Texture, b: &Texture) -> Option<Texture> {
    if a.resource != b.resource || a.sync != b.sync || a.layout != b.layout || a.access != b.access
        || a.ordering_boundary() || b.flags != 0
        || a.sub[4..] != b.sub[4..] || a.sub[5] == 0
    {
        return None;
    }
    Some(Texture { sub: adjacent_ranges(a.sub, b.sub)?, ..*a })
}

// Same planes, consecutive mips or slices, and identical extent on
// the other axis. Never fill a gap or the missing corner of an L.
fn adjacent_ranges(a: [u32; 6], b: [u32; 6]) -> Option<[u32; 6]> {
    let mut joined = a;
    let mut extended = false;
    for i in [0, 2] {
        let (x, n, y, m) = (a[i], a[i + 1], b[i], b[i + 1]);
        if n == 0 || m == 0 {
            return None;
        }
        if (x, n) == (y, m) {
            continue;
        }
        if extended || x.checked_add(n)? != y {
            return None;
        }
        y.checked_add(m)?;
        joined[i + 1] = n.checked_add(m)?;
        extended = true;
    }
    extended.then_some(joined)
}

fn transition_runs<'a>(textures: &'a [Texture], runs: &'a mut Vec<Texture>) -> &'a [Texture] {
    let Some((start, joined)) = textures.windows(2).enumerate().find_map(|(i, pair)| {
        adjacent_transition(&pair[0], &pair[1]).map(|t| (i, t))
    }) else {
        return textures;
    };
    runs.clear();
    runs.extend_from_slice(&textures[..start]);
    // The first join may itself complete a rectangle with an earlier run.
    for texture in std::iter::once(joined).chain(textures[start + 2..].iter().copied()) {
        let mut next = texture;
        // Two complete mip runs can themselves form one slice run.
        while let Some(joined) = runs.last().and_then(|tail| adjacent_transition(tail, &next)) {
            runs.pop();
            next = joined;
        }
        runs.push(next);
    }
    runs
}

/// Only compact the ranges of identical finalized tuples. The original
/// per-entry layouts and write intent have already been published by Read.
fn record(list7: &ID3D12GraphicsCommandList7, globals: &[Global], textures: &[Texture]) {
    record_ordered(globals, textures, 0, |groups| {
        // SAFETY: an open list; `Global` has `D3D12_GLOBAL_BARRIER`'s layout
        // and `Texture` `D3D12_TEXTURE_BARRIER`'s, the barriers outlive the
        // call, and the textures they borrow are held by the caller.
        unsafe { list7.Barrier(groups) };
    });
}

/// D3D12 Enhanced Barriers, "Barrier Ordering": group indices are part of
/// queue order. Keep a texture prefix (the first `prefix` textures) *before*
/// a subsequent global, even when both calls share one `Barrier` call
/// (`LARP_COALESCE_MIXED_BARRIERS`). Compact each texture run alone.
/// Adapted from VODKA v0.7.7 (`2898e85` G4, GPL-3.0-or-later).
fn record_ordered(globals: &[Global], textures: &[Texture], prefix: usize, emit: impl FnOnce(&[D3D12_BARRIER_GROUP])) {
    static RUNS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let (before, after) = textures.split_at(prefix.min(textures.len()));
    if (before.len() < 2 && after.len() < 2) || !*RUNS.get_or_init(|| crate::enabled_by_default("LARP_TRANSITION_RUNS")) {
        return emit_ordered(globals, before, after, emit);
    }
    // Separate scratch on either side of the global group. Take it out
    // across the native call so a nested recording cannot alias the runs.
    thread_local! {
        static SCRATCH: std::cell::Cell<[Vec<Texture>; 2]> =
            const { std::cell::Cell::new([Vec::new(), Vec::new()]) };
    }
    SCRATCH.with(|scratch| {
        let mut storage = scratch.take();
        let [left, right] = &mut storage;
        emit_ordered(globals, transition_runs(before, left), transition_runs(after, right), emit);
        for run in &mut storage {
            run.clear();
            if run.capacity() > MOST_RECORDS as usize {
                *run = Vec::new();
            }
        }
        scratch.set(storage);
    });
}

#[inline]
fn emit_ordered(globals: &[Global], before: &[Texture], after: &[Texture], emit: impl FnOnce(&[D3D12_BARRIER_GROUP])) {
    let texture_group = |run: &[Texture]| D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_TEXTURE,
        NumBarriers: run.len() as u32,
        Anonymous: D3D12_BARRIER_GROUP_0 { pTextureBarriers: run.as_ptr().cast() },
    };
    if before.is_empty() && globals.is_empty() && !after.is_empty() {
        return emit(&[texture_group(after)]);
    }
    let mut groups = [D3D12_BARRIER_GROUP::default(); 3];
    let mut count = 0;
    if !before.is_empty() {
        groups[count] = texture_group(before);
        count += 1;
    }
    if !globals.is_empty() {
        groups[count] = D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_GLOBAL,
            NumBarriers: globals.len() as u32,
            Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: globals.as_ptr().cast() },
        };
        count += 1;
    }
    if !after.is_empty() {
        groups[count] = texture_group(after);
        count += 1;
    }
    // Global and Texture have the native layouts. Both runs live through emit.
    emit(&groups[..count]);
}

/// Finalized barriers from one or more consecutive title calls.
#[derive(Clone, Default)]
pub(crate) struct Batch {
    globals: smallvec::SmallVec<[Global; 2]>,
    textures: smallvec::SmallVec<[Texture; 2]>,
    /// Textures queued before the single contiguous global group
    /// ([`record_ordered`], `LARP_COALESCE_MIXED_BARRIERS`).
    prefix: usize,
    // A successful join has checked every texture for ordering
    // boundaries. Appending more needs only the incoming check.
    textures_checked: bool,
}

// SAFETY: texture pointers reference free-threaded D3D12 resources. The
// originating host list's layout entries hold them until the batch runs.
unsafe impl Send for Batch {}

pub(crate) fn coalesce_list_barriers() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::enabled_by_default("LARP_COALESCE_LIST_BARRIERS"))
}

/// A default-on runtime switch's raw value (`None`: unset): on unless it is
/// `0`, `off`, `false` or `no` (trimmed, any case).
pub(crate) fn runtime_switch_on(raw: Option<&str>) -> bool {
    !matches!(raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(), Some("0" | "off" | "false" | "no"))
}

/// `LARP_LIST_START_DEDUP` (default on; `0`/`off`/`false`/`no` turns it
/// off): a title barrier call whose global barriers are all covered by
/// globals already pending on the list joins the pending batch (one host
/// `Barrier` call) even when that batch holds texture transitions
/// ([`Batch::try_merge`]); and the title's legacy UAV-only barrier calls are
/// deduplicated and joined with the pending enhanced batch
/// (`crate::list` `barrier`, [`legacy_uav_wait`]). Most of a list's start is
/// such barrier calls, each its own `Barrier` call before.
pub(crate) fn list_start_dedup_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = runtime_switch_on(std::env::var("LARP_LIST_START_DEDUP").ok().as_deref());
        tracing::info!(on, "barriers: list-start barrier dedup (LARP_LIST_START_DEDUP)");
        on
    })
}

/// Batches whose texture prefix was joined by a later global group
/// (`LARP_COALESCE_MIXED_BARRIERS`, [`Batch::merge`]) since the start.
pub(crate) static MIXED_COALESCED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `LARP_COALESCE_REPEAT_BARRIERS` (default on; `0`/`off`/`false`/`no`
/// turns it off): a title barrier call that repeats texture barriers the
/// list's pending batch already holds joins that batch (one host `Barrier`
/// call where the overlap made two), the repeats left out
/// ([`repeats_pending`]). Of `LARP_COPY_BATCH_BARRIERS` (exact repeats in
/// one call, [`repeats_earlier`]), the half across calls; nothing narrowed,
/// no layout change dropped.
pub(crate) fn repeat_barriers_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = runtime_switch_on(std::env::var("LARP_COALESCE_REPEAT_BARRIERS").ok().as_deref());
        tracing::info!(on, "barriers: repeated texture barriers join the pending batch (LARP_COALESCE_REPEAT_BARRIERS)");
        on
    })
}

/// Texture barriers left out of a pending batch they repeat
/// (`LARP_COALESCE_REPEAT_BARRIERS`, [`Batch::merge`]) since the start.
static REPEATS_JOINED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether sync scope `after` (a SyncAfter) may reach sync scope `before`
/// (a later barrier's SyncBefore), which chains that barrier behind the
/// first. Any aggregate (ALL, DRAW, ALL_SHADING, NON_PIXEL_SHADING) on
/// either side counts as reaching: conservative.
fn sync_may_chain(after: u32, before: u32) -> bool {
    const AGGREGATES: u32 = SYNC_ALL | SYNC_DRAW | SYNC_ALL_SHADING | 0x2000;
    after != SYNC_NONE && before != SYNC_NONE && ((after | before) & AGGREGATES != 0 || after & before != 0)
}

/// Whether texture barrier `b`, the incoming call's entries `ahead` before
/// it, joining a pending batch whose textures are `pending` (behind its
/// globals from `pending[prefix..]` where `globals`, [`record_ordered`])
/// orders nothing the batch does not, so it may be left out:
///
/// - `b` changes no layout and is no ordering boundary (no flags, no
///   UNDEFINED, no NO_ACCESS, no split);
/// - every pending entry naming a range of `b`'s that overlaps is `b`'s
///   barrier exactly (sync, access, layout, flags): no transition of the
///   range is pending;
/// - one of them, `a`, names `b`'s range exactly or the whole texture,
///   in the same group as `b` would stand (behind the globals, where the
///   batch has any);
/// - no other barrier between `a` and `b` (pending behind `a`, or ahead of
///   `b` in its call) has a SyncAfter that may chain `b` behind it
///   ([`sync_may_chain`]).
///
/// No command runs between pending barriers and a joining call (the list
/// records its pending batch before any). `b` then waits for the same work
/// `a` waits for, makes the same accesses available to the same scope and
/// keeps the layout: it repeats `a` at the same point, as an exact repeat
/// within one call does ([`repeats_earlier`]).
fn repeats_pending(pending: &[Texture], prefix: usize, globals: bool, ahead: &[Texture], b: &Texture) -> bool {
    if b.layout[0] != b.layout[1] || b.ordering_boundary() {
        return false;
    }
    let same = |a: &Texture| a.sync == b.sync && a.access == b.access && a.layout == b.layout && a.flags == b.flags;
    let mut last = None;
    for (at, a) in pending.iter().enumerate() {
        if a.resource != b.resource || !subresources_overlap(a.sub, b.sub) {
            continue;
        }
        if !same(a) {
            return false;
        }
        let names = a.sub == b.sub || (a.sub[0] == ALL_SUBRESOURCES && a.sub[1] == 0);
        if names && (!globals || at >= prefix) {
            last = Some(at);
        }
    }
    let Some(last) = last else { return false };
    pending[last + 1..].iter().chain(ahead).all(|c| same(c) || !sync_may_chain(c.sync[1], b.sync[0]))
}

/// Title barrier calls joined to the pending batch by [`globals_subsumed`]
/// (`LARP_LIST_START_DEDUP`), and legacy UAV barriers left out or joined to
/// the enhanced batch, since the start.
pub(crate) static LIST_START_DEDUPED: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// Whether `pending` (the globals of a batch not recorded yet) cover every
/// one of `incoming` on both sync and both access slots, so a call that
/// follows the batch with no work between orders nothing the batch does
/// not: the same work stands before both, and every stage and access the
/// incoming entries wait for or make available is already waited for and
/// made available by a pending one ([`sync_covers`], [`access_covers`]).
/// Split halves, `NO_ACCESS` and `FULL` entries (ordering boundaries) are
/// never dropped and never cover.
fn globals_subsumed(pending: &[Global], incoming: &[Global]) -> bool {
    !incoming.is_empty()
        && !ordering_boundary(pending, &[])
        && !ordering_boundary(incoming, &[])
        && incoming.iter().all(|&g| {
            pending.iter().any(|&p| {
                sync_covers(p.sync[0], g.sync[0])
                    && sync_covers(p.sync[1], g.sync[1])
                    && access_covers(p.access[0], g.access[0])
                    && access_covers(p.access[1], g.access[1])
            })
        })
}

/// Whether leaving out global barrier `g` of a call behind pending texture
/// barrier `t` (recorded behind the pending globals that cover `g`,
/// [`globals_subsumed`]) would lose an ordering: `t`'s SyncAfter may reach
/// `g`'s SyncBefore ([`sync_may_chain`]), so the title's `g` chained the
/// work `t` waits for (a render target's writes, say) to `g`'s SyncAfter
/// scope, and `t`'s own SyncAfter does not already hold that scope. The
/// covering pending globals stand ahead of `t` and chain nothing of it.
/// Where `t`'s SyncAfter covers `g`'s, the work behind `g` waits for `t`
/// itself; what it may access of `t`'s texture is what `t`'s layout holds.
fn transition_chains_global(t: &Texture, g: &Global) -> bool {
    sync_may_chain(t.sync[1], g.sync[0]) && !sync_covers(t.sync[1], g.sync[1])
}

/// A legacy `ResourceBarrier` UAV barrier with no resource as the global
/// barrier the enhanced barriers specification equates it with: every
/// stage's unordered-access writes before, every stage's unordered access
/// after.
pub(crate) const UAV_GLOBAL: Global =
    Global { sync: [SYNC_ALL, SYNC_ALL], access: [ACCESS_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS] };

/// `LARP_LIST_START_DEDUP`: the title's legacy barrier call that holds only
/// UAV barriers on no resource (or a buffer, which has no host resource),
/// recorded as [`UAV_GLOBAL`] joined with the enhanced barriers pending on
/// `list` into one `Barrier` call where they merge ([`Batch::try_merge`]),
/// and flushed at once: the wait stands exactly where the legacy barrier
/// stood, ahead of anything recorded after it, whether or not it notes its
/// work. False (nothing recorded) without coalesced list barriers.
pub(crate) fn legacy_uav_wait(list: &HostList) -> bool {
    if !coalesce_list_barriers() {
        return false;
    }
    list.bump_indirect_epoch();
    list.queue_barriers(&[UAV_GLOBAL], &[]);
    // Flushes the joined batch now. A UAV wait writes nothing: synced depth
    // twins stay synced, as at the title's other waits.
    list.note_gpu_barrier_work();
    LIST_START_DEDUPED[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    true
}

/// `LARP_S3_FAST_CLEAR` (default on; `0`/`off`/`false`/`no` turns it off):
/// a title clear of a render target or depth view whose rectangles include
/// one covering the whole view is recorded as a clear of the whole view
/// (no rectangles), which the card's raster back end clears by its
/// compression metadata (a fast clear) where a rectangle clear writes every
/// texel. The texels cleared are the same ([`clear_rects_cover`]).
///
/// Adapted under GPL-3.0-or-later from larp-more-better v0.6.1
/// (`crates/larp-gpu/src/barriers.rs`, `LARP_S3_FAST_CLEAR`). Its other
/// half there, `KnownZero` birth elision, leaves out the zeroing of a
/// freshly committed texture discarded into use; this layer zeroes no
/// discarded texture (a discard keeps what the memory holds, as the title's
/// own barriers state it), so there is nothing of that kind to leave out,
/// and no clear of the title's is ever skipped: only its form changes.
pub(crate) fn s3_fast_clear_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = runtime_switch_on(std::env::var("LARP_S3_FAST_CLEAR").ok().as_deref());
        tracing::info!(on, "barriers: whole-view fast clears for covering rectangles (LARP_S3_FAST_CLEAR)");
        on
    })
}

/// Which textures are given zeros when the title takes them into use from
/// the undefined layout with the discard flag into a layout its shaders
/// read, or read and write as unordered access (`LARP_DISCARD_ZERO`):
/// - `Auto` (the default) and `pooled`: host copies of the title's alias
///   pool placed in its shared memory (`crate::poolheap`, `LARP_ALIAS_SHARE`
///   on): the host's discard leaves there what other members last wrote,
///   where the console's discard of a compressed target leaves its
///   metadata saying cleared and the reads give zero. The title then reads
///   texels it has not written and they came out as bright green, yellow
///   and blue blocks and fringes (HDR colour of another pass).
/// - `all`: every title texture (A/B and diagnostics only).
/// - `off` (`0`/`off`/`false`/`no`): as before, nothing zeroed.
///
/// A texture with memory of its own, a depth texture, one of several
/// samples, and one discarded into a layout the title then writes by draws,
/// clears, copies or resolves (render target, depth write, copy or resolve
/// destination) are never zeroed: zero cost there. Adapted under
/// GPL-3.0-or-later from larp-more-better v0.6.1
/// (`crates/larp-gpu/src/barriers.rs`, `DiscardZeroMode::Auto`,
/// `zero_textures`); here every zero comes from a copy of a buffer of zeros.
///
/// `LARP_S3_FAST_CLEAR` is independent: it only changes the form of the
/// title's own clears ([`s3_fast_clear_enabled`]), and this layer has no
/// `KnownZero` birth elision, so no zeroing is ever left out on its account.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum DiscardZeroMode {
    Auto,
    Pooled,
    All,
    Off,
}

fn parse_discard_zero_mode(raw: Option<&str>) -> DiscardZeroMode {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("auto" | "1" | "on" | "true" | "yes") => DiscardZeroMode::Auto,
        Some("pooled") => DiscardZeroMode::Pooled,
        Some("all") => DiscardZeroMode::All,
        Some("0" | "off" | "false" | "no") => DiscardZeroMode::Off,
        // Unset or unrecognised: `Auto`, as documented above and as in
        // larp-more-better v0.6.3 (GPL-3.0-or-later).
        _ => DiscardZeroMode::Auto,
    }
}

pub(crate) fn discard_zero_mode() -> DiscardZeroMode {
    static MODE: std::sync::OnceLock<DiscardZeroMode> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse_discard_zero_mode(std::env::var("LARP_DISCARD_ZERO").ok().as_deref());
        tracing::info!(?mode, "barriers: zeros for alias-pool textures discarded into shader use (LARP_DISCARD_ZERO)");
        mode
    })
}

/// Textures given zeros at a discard ([`discard_zero_mode`]) since the start.
pub(crate) static DISCARD_ZEROED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[inline]
fn should_zero_on_discard(mode: DiscardZeroMode, pooled: impl FnOnce() -> bool) -> bool {
    match mode {
        DiscardZeroMode::Auto | DiscardZeroMode::Pooled => pooled(),
        DiscardZeroMode::All => true,
        DiscardZeroMode::Off => false,
    }
}

/// Whether host entry `t` takes its texture into use out of the undefined
/// layout with the discard flag, into a layout the title does not then
/// write by draws, clears, copies or resolves (`written`: the title's
/// layout is one it writes in, [`written_layout`]); unordered access counts
/// as read here (its shaders may read texels they did not write).
fn discards_into_shader_use(t: &Texture, written: bool) -> bool {
    t.flags & BARRIER_FLAG_DISCARD != 0
        && t.layout[0] == LAYOUT_UNDEFINED
        && t.layout[1] != LAYOUT_UNDEFINED
        && (!written || matches!(t.layout[1], LAYOUT_UNORDERED_ACCESS | 20 | 26))
}

/// The key `crate::poolheap::hold` gives every host copy placed in (or
/// tiled over) the alias pool's shared heap.
const POOL_HELD_KEY: windows::core::GUID = windows::core::GUID::from_u128(0x8e0b2f64_6c1d_4e57_9a33_51d0c7a4e2b9);

/// Whether `texture` is a host copy in the alias pool's shared memory.
fn alias_pooled(texture: &ID3D12Resource) -> bool {
    let mut size = 0u32;
    // SAFETY: a plain query of a live resource; only the size is asked for.
    unsafe { texture.GetPrivateData(&POOL_HELD_KEY, &mut size, None) }.is_ok() && size != 0
}

/// The bytes of [`zero_texels`].
const ZERO_TEXELS: u64 = 8 << 20;

/// [`ZERO_TEXELS`] bytes of zeros in the card's memory: a committed buffer
/// as the system made it (zeroed), which nothing writes. Made at the first
/// call; a failure is retried at most once a frame.
fn zero_texels() -> Option<&'static ID3D12Resource> {
    use std::sync::atomic::Ordering::Relaxed;
    static ZEROS: std::sync::OnceLock<ID3D12Resource> = std::sync::OnceLock::new();
    static FAILED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if let Some(zeros) = ZEROS.get() {
        return Some(zeros);
    }
    let tag = crate::frame::current().wrapping_add(1);
    if FAILED.load(Relaxed) == tag {
        return None;
    }
    let made = crate::host::host().and_then(|h| h.uav_buffer(crate::hostmem::Pool::Copies, ZERO_TEXELS));
    match made {
        Some(zeros) => {
            crate::host::name(&zeros, || "zeros for the alias pool's discarded textures".to_owned());
            let _ = ZEROS.set(zeros);
            ZEROS.get()
        }
        None => {
            FAILED.store(tag, Relaxed);
            None
        }
    }
}

/// The boxes `[y, z, height, depth]` (texel rows and slices) in which a
/// subresource of `height` rows of `pitch` bytes and `depth` slices is
/// filled from [`ZERO_TEXELS`] bytes: whole slices, as many as fit, or rows
/// of one slice. (A 3840x2160 target of 8 bytes a texel is 63 MB: a buffer
/// as large would take memory from the card the pool is shared to save.)
fn zero_boxes(height: u32, depth: u32, pitch: u32) -> impl Iterator<Item = [u32; 4]> {
    let slice = u64::from(height) * u64::from(pitch);
    let (rows, slices) = if slice <= ZERO_TEXELS {
        (height.max(1), (ZERO_TEXELS / slice.max(1)).clamp(1, u64::from(u32::MAX)) as u32)
    } else {
        ((ZERO_TEXELS / u64::from(pitch.max(1))).clamp(1, u64::from(u32::MAX)) as u32, 1)
    };
    (0..depth).step_by(slices as usize).flat_map(move |z| {
        (0..height).step_by(rows as usize).map(move |y| [y, z, rows.min(height - y), slices.min(depth - z)])
    })
}

/// The entries of `read` whose textures are given zeros
/// ([`discard_zero_mode`]), into `zero`. Only an entry whose texture no
/// other entry of the call names (the zeros go between the call's
/// transitions and a later entry of the same texture would find it in the
/// wrong layout), of a texture that draws or shaders write, one sample, no
/// depth, and a format of one texel a row of its copy footprint.
fn discard_zero_plan(read: &Read, zero: &mut Vec<usize>) {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    };
    zero.clear();
    let mode = discard_zero_mode();
    if mode == DiscardZeroMode::Off {
        return;
    }
    for (i, (t, &(at, written))) in read.textures.iter().zip(&read.says).enumerate() {
        if !discards_into_shader_use(t, written) {
            continue;
        }
        let copy = &read.copies[at];
        let flags = copy.flags() as i32;
        if flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET.0 | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0) == 0
            || flags & D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0 != 0
        {
            continue;
        }
        if read.textures.iter().enumerate().any(|(j, other)| j != i && other.resource == t.resource) {
            continue;
        }
        // SAFETY: a plain query of a live texture.
        let desc = unsafe { copy.texture.GetDesc() };
        if desc.SampleDesc.Count > 1 || !should_zero_on_discard(mode, || alias_pooled(&copy.texture)) {
            continue;
        }
        zero.push(i);
    }
}

/// Records `read`'s call with the entries `zero` gives zeros
/// ([`discard_zero_plan`]): each such entry goes to COPY_DEST instead (its
/// discard kept), zeros are copied over every subresource it names, and
/// then it goes on to the layout, access and sync the title named, in a
/// second `Barrier` call. False, with nothing recorded, where the zeros or
/// the device are not there: the caller records the call as it is.
fn zero_discarded(list: &HostList, read: &mut Read, zero: &[usize]) -> bool {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION,
        D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    };
    let (Some(zeros), Some(host)) = (zero_texels(), crate::host::host()) else {
        return false;
    };
    let first = &mut read.zero_first;
    let then = &mut read.zero_then;
    first.clone_from(&read.textures);
    then.clear();
    for &i in zero {
        let t = read.textures[i];
        let mut into = Texture { sync: [t.sync[0], SYNC_COPY], access: [t.access[0], ACCESS_COPY_DEST], ..t };
        into.layout[1] = LAYOUT_COPY_DEST;
        let mut back = Texture { sync: [SYNC_COPY, t.sync[1]], access: [ACCESS_COPY_DEST, t.access[1]], flags: 0, ..t };
        back.layout[0] = LAYOUT_COPY_DEST;
        if list.compute {
            into = sanitize_compute_texture(&into);
            back = sanitize_compute_texture(&back);
        }
        first[i] = into;
        then.push(back);
    }
    record(&list.list7, &read.kept, first);
    for &i in zero {
        let t = &read.textures[i];
        let copy = &read.copies[read.says[i].0];
        let shape = copy.shape();
        // SAFETY: a plain query of a live texture.
        let desc = unsafe { copy.texture.GetDesc() };
        let count = shape[0].saturating_mul(shape[1]).saturating_mul(shape[2].max(1));
        for sub in (0..count).filter(|&s| subresource_in_range(shape, t.sub, s)) {
            let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut rows = 0u32;
            // SAFETY: the texture's own description; outputs for one subresource.
            unsafe {
                host.device.GetCopyableFootprints(&desc, sub, 1, 0, Some(&mut footprint), Some(&mut rows), None, None)
            };
            let f = footprint.Footprint;
            // A format of several texel rows a footprint row (block
            // compressed) is never a target or unordered; leave it be.
            if f.Width == 0 || rows != f.Height {
                continue;
            }
            for [y, z, height, depth] in zero_boxes(f.Height, f.Depth.max(1), f.RowPitch) {
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    // SAFETY: borrowed for the call; the zeros live for the run.
                    pResource: unsafe { std::mem::transmute_copy(zeros) },
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: 0,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Height: height, Depth: depth, ..f },
                        },
                    },
                };
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    // SAFETY: borrowed for the call; the list holds the texture
                    // (`HostList::stated`).
                    pResource: unsafe { std::mem::transmute_copy(&copy.texture) },
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: sub },
                };
                // SAFETY: an open list; the box lies within the subresource
                // and the zeros' footprint within the buffer.
                unsafe { list.list.CopyTextureRegion(&to, 0, y, z, &from, None) };
            }
        }
        DISCARD_ZEROED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    record(&list.list7, &[], then);
    first.clear();
    then.clear();
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::info!(
            "alias pool: a texture the title discards into use for its shaders is given zeros, as the console's \
             discard leaves it (LARP_DISCARD_ZERO, said once)"
        );
    });
    true
}

/// Title clears recorded as whole-view clears ([`s3_fast_clear_enabled`]),
/// since the start: render target views, depth views.
pub(crate) static S3_FAST_CLEARS: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// Whether one of `rects` (left, top, right, bottom; D3D12 clips a clear's
/// rectangles to its view) covers every texel of a view `width` by
/// `height` texels: the clear of the rectangles then clears what a clear of
/// the whole view does. An empty list or a zero-sized view never counts
/// (the caller has no rectangles to drop, or no extent to prove). Only one
/// rectangle covering by itself counts; a union of several is not proved.
pub(crate) fn clear_rects_cover(rects: impl IntoIterator<Item = [i32; 4]>, width: u64, height: u32) -> bool {
    if width == 0 || height == 0 {
        return false;
    }
    let (width, height) = (i64::try_from(width).unwrap_or(i64::MAX), i64::from(height));
    rects.into_iter().any(|[left, top, right, bottom]| {
        left <= 0 && top <= 0 && i64::from(right) >= width && i64::from(bottom) >= height
    })
}

/// The extent of mip `mip` of a texture of `width` by `height` texels at mip
/// zero: each halved per mip, never below one. `None` past the last mip.
pub(crate) fn mip_extent(width: u64, height: u32, mips: u16, mip: u32) -> Option<(u64, u32)> {
    if mip >= u32::from(mips.max(1)) || mip >= 64 {
        return None;
    }
    Some(((width >> mip).max(1), (height.checked_shr(mip).unwrap_or(0)).max(1)))
}

fn subresources_overlap(a: [u32; 6], b: [u32; 6]) -> bool {
    if a[1] == 0 || b[1] == 0 {
        // Never guess the flattened index of a mip/slice/plane rectangle.
        return a[1] != b[1] || a[0] == ALL_SUBRESOURCES || b[0] == ALL_SUBRESOURCES || a[0] == b[0];
    }
    // A malformed range offers no proof of disjointness.
    let valid = |r: [u32; 6]| [0, 2, 4].into_iter().all(|i| r[i + 1] != 0 && r[i].checked_add(r[i + 1]).is_some());
    !valid(a) || !valid(b) || [0, 2, 4].into_iter().all(|i| a[i] < b[i] + b[i + 1] && b[i] < a[i] + a[i + 1])
}

/// `LARP_COALESCE_MIXED_BARRIERS` (default on; `0`/`off`/`false`/`no`
/// turns it off): a title call with globals joins a pending batch that
/// holds only texture transitions (or a texture prefix and globals) as one
/// `Barrier` call, the textures' group kept ahead of the globals' group
/// ([`record_ordered`]). Never across a read/write hazard ([`mixed_hazard`]).
/// Adapted from VODKA v0.7.7 (`2898e85` G4, GPL-3.0-or-later).
pub(crate) fn mixed_barriers_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = runtime_switch_on(std::env::var("LARP_COALESCE_MIXED_BARRIERS").ok().as_deref());
        tracing::info!(on, "barriers: ordered texture-then-global coalescing (LARP_COALESCE_MIXED_BARRIERS)");
        on
    })
}

/// A global names no resource. Unless it is buffer-only, keep a separate
/// call for any possible read/write or write/write handoff when coalescing
/// a texture prefix ahead of a global barrier. COMMON can include writes,
/// and unrecognized masks do not prove independence. No sync or access mask
/// is rewritten by this test.
fn mixed_hazard(textures: &[Texture], globals: &[Global]) -> bool {
    const BUFFER_ONLY: u32 = 0x1 | ACCESS_CONSTANT_BUFFER | 0x4 | ACCESS_INDIRECT_ARGUMENT;
    const READS: u32 = BUFFER_ONLY
        | ACCESS_DEPTH_STENCIL_READ
        | ACCESS_SHADER_RESOURCE
        | ACCESS_COPY_SOURCE
        | ACCESS_RESOLVE_SOURCE
        | 0x10000;
    let read = |access: u32| access != ACCESS_COMMON && access & !READS == 0;
    globals.iter().any(|g| {
        if g.access.iter().all(|&a| a != ACCESS_COMMON && a & !BUFFER_ONLY == 0) {
            return false;
        }
        !read(g.access[0]) || textures.iter().any(|t| !read(t.access[1]))
    })
}

fn ordering_boundary(globals: &[Global], textures: &[Texture]) -> bool {
    globals.iter().any(|&g| g == FULL || has_split(g) || g.access.contains(&ACCESS_NO_ACCESS))
        || textures.iter().any(Texture::ordering_boundary)
}

impl Batch {
    pub(crate) fn new(globals: &[Global], textures: &[Texture]) -> Self {
        Self { globals: globals.into(), textures: textures.into(), prefix: 0, textures_checked: false }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.globals.is_empty() && self.textures.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.globals.clear();
        self.textures.clear();
        self.prefix = 0;
        self.textures_checked = false;
        // Do not retain an exceptional run spanning many groups on
        // every pooled command list. Keep up to one full group per kind.
        if self.globals.capacity() > MOST_RECORDS as usize {
            self.globals = Default::default();
        }
        if self.textures.capacity() > MOST_RECORDS as usize {
            self.textures = Default::default();
        }
    }

    /// A failed merge leaves both sides intact. The caller must record and
    /// clear this batch before accepting the new one. Never move a global
    /// wait ahead of a texture transition: a global joining a batch with
    /// textures is recorded behind them ([`Batch::prefix`]).
    pub(crate) fn try_merge(&mut self, globals: &[Global], textures: &[Texture]) -> bool {
        if self.is_empty() {
            if !globals.is_empty() {
                self.globals.extend_from_slice(globals);
            }
            if let [texture] = textures {
                self.textures.push(*texture);
            } else if !textures.is_empty() {
                self.textures.extend_from_slice(textures);
            }
            return true;
        }
        let mixed = !globals.is_empty() && !self.textures.is_empty();
        self.merge(
            globals, textures, mixed && list_start_dedup_enabled(), mixed && mixed_barriers_enabled(),
            globals.is_empty() && !textures.is_empty() && repeat_barriers_enabled(),
        )
    }

    /// [`Batch::try_merge`] with `LARP_LIST_START_DEDUP` and mixed
    /// coalescing off and `LARP_COALESCE_REPEAT_BARRIERS` given.
    #[cfg(test)]
    fn try_merge_repeats(&mut self, globals: &[Global], textures: &[Texture], repeats: bool) -> bool {
        self.merge(globals, textures, false, false, repeats)
    }

    /// [`Batch::try_merge`] with `LARP_LIST_START_DEDUP` given and mixed
    /// coalescing off: `subsume` lets a call whose globals the pending
    /// globals all cover ([`globals_subsumed`]) join a batch that holds
    /// textures, its globals left out (nothing moves ahead of a pending
    /// transition: the pending globals are recorded where they stood).
    #[cfg(test)]
    pub(crate) fn try_merge_with(&mut self, globals: &[Global], textures: &[Texture], subsume: bool) -> bool {
        self.merge(globals, textures, subsume, false, false)
    }

    /// [`Batch::try_merge`] with `LARP_LIST_START_DEDUP` off and
    /// `LARP_COALESCE_MIXED_BARRIERS` given.
    #[cfg(test)]
    fn try_merge_mixed(&mut self, globals: &[Global], textures: &[Texture], mixed: bool) -> bool {
        self.merge(globals, textures, false, mixed, false)
    }

    /// `subsume` (`LARP_LIST_START_DEDUP`) is tried first: a covered global
    /// is left out where the pending ones stand. `mixed`
    /// (`LARP_COALESCE_MIXED_BARRIERS`) then lets a remaining global follow
    /// a texture-only prefix as its own later group: T,G and T,G,T but never
    /// G,T,G (two distinct global groups), never across a hazard.
    /// `repeats` (`LARP_COALESCE_REPEAT_BARRIERS`) lets a call without
    /// globals whose entries naming pending ranges all repeat the batch
    /// ([`repeats_pending`]) join it, those entries left out.
    fn merge(&mut self, globals: &[Global], textures: &[Texture], subsume: bool, mixed: bool, repeats: bool) -> bool {
        if globals.is_empty() && textures.is_empty() {
            return true;
        }
        let mut globals = globals;
        if !self.is_empty() {
            if self.full() && globals == [FULL] && textures.is_empty() {
                return true;
            }
            let unchecked = if self.textures_checked { &[][..] } else { self.textures.as_slice() };
            if ordering_boundary(&self.globals, unchecked) || ordering_boundary(globals, textures) {
                return false;
            }
            let overlaps = |b: &Texture| {
                self.textures.iter().any(|a| a.resource == b.resource && subresources_overlap(a.sub, b.sub))
            };
            if let Some(first) = textures.iter().position(overlaps) {
                // `LARP_COALESCE_REPEAT_BARRIERS`: joins only where every
                // entry naming a pending range repeats the pending batch
                // ([`repeats_pending`]); those entries are left out below.
                if !repeats
                    || !globals.is_empty()
                    || !textures.iter().enumerate().skip(first).filter(|(i, b)| *i == first || overlaps(b)).all(|(at, b)| {
                        repeats_pending(&self.textures, self.prefix, !self.globals.is_empty(), &textures[..at], b)
                    })
                {
                    return false;
                }
                let pending = self.textures.len();
                self.textures.extend_from_slice(&textures[..first]);
                let mut left_out = 1u64;
                for b in &textures[first + 1..] {
                    if self.textures[..pending].iter().any(|a| a.resource == b.resource && subresources_overlap(a.sub, b.sub)) {
                        left_out += 1;
                    } else {
                        self.textures.push(*b);
                    }
                }
                REPEATS_JOINED.fetch_add(left_out, std::sync::atomic::Ordering::Relaxed);
                self.textures_checked = true;
                return true;
            }
            if subsume
                && !self.textures.is_empty()
                && !globals.is_empty()
                && globals_subsumed(&self.globals, globals)
                && !self.textures[self.prefix.min(self.textures.len())..]
                    .iter()
                    .any(|t| globals.iter().any(|g| transition_chains_global(t, g)))
            {
                LIST_START_DEDUPED[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                globals = &[];
            }
            if !self.textures.is_empty() && !globals.is_empty() {
                // G,T,G needs two distinct global groups. Never deduplicate
                // globals across intervening transitions.
                if !mixed
                    || (!self.globals.is_empty() && self.prefix != self.textures.len())
                    || mixed_hazard(&self.textures, globals)
                {
                    return false;
                }
                if self.globals.is_empty() {
                    MIXED_COALESCED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                self.prefix = self.textures.len();
            }
            self.textures_checked = true;
        }
        if !globals.is_empty() {
            let had_globals = !self.globals.is_empty();
            self.globals.extend_from_slice(globals);
            if had_globals {
                let n = compact_globals(&mut self.globals, barrier_merge_enabled());
                self.globals.truncate(n);
            }
        }
        self.textures.extend_from_slice(textures);
        true
    }

    pub(crate) fn full(&self) -> bool {
        self.textures.is_empty() && self.globals.as_slice() == [FULL]
    }

    /// Before recording: drops globals another global of the batch covers
    /// on both sync and both access slots ([`subsume_globals`]; one
    /// `Barrier` group, so order within it never mattered) and says whether
    /// anything is left to record. The texture order and the T,G prefix
    /// stay as merged. Adapted from larp-more-better v0.7.0
    /// (`PendingBarriers::prepare_flush`) via tequila-smooth Wave 13F,
    /// GPL-3.0-or-later.
    pub(crate) fn prepare_flush(&mut self) -> bool {
        if self.globals.len() > 1 && barrier_merge_enabled() {
            let n = subsume_globals(&mut self.globals);
            self.globals.truncate(n);
        }
        !self.is_empty()
    }

    pub(crate) fn record(&self, list: &ID3D12GraphicsCommandList7) {
        if !self.is_empty() {
            record_ordered(&self.globals, &self.textures, self.prefix, |groups| {
                // SAFETY: an open list, the textures held by the originating
                // host list; native layouts as in record().
                unsafe { list.Barrier(groups) };
            });
        }
    }
}

/// Folded preludes share exactly the same conflict rules as live lists.
/// Reuse a single scratch batch and never buffer across a prelude command.
fn coalesce_batches(batches: &[Batch], enabled: bool, mut emit: impl FnMut(&Batch)) {
    if !enabled || batches.len() < 2 {
        for batch in batches.iter().filter(|b| !b.is_empty()) {
            emit(batch);
        }
        return;
    }
    let mut pending = Batch::default();
    for batch in batches.iter().filter(|b| !b.is_empty()) {
        // An already coalesced input cannot be flattened back into G,T.
        if batch.prefix != 0 {
            if !pending.is_empty() {
                emit(&pending);
                pending.clear();
            }
            emit(batch);
        } else if !pending.try_merge(&batch.globals, &batch.textures) {
            emit(&pending);
            pending.clear();
            pending.try_merge(&batch.globals, &batch.textures);
        }
    }
    if !pending.is_empty() {
        emit(&pending);
    }
}

pub(crate) fn record_batches(list: &ID3D12GraphicsCommandList7, batches: &[Batch]) {
    coalesce_batches(batches, coalesce_list_barriers(), |batch| batch.record(list));
}

/// A title call `(count, groups)` on `list`: read, and recorded as one
/// `Barrier` call of its buffer entries as global barriers (those
/// ordering execute-indirect widened for the clamp's read,
/// [`Read::widen`]) and its texture entries as texture barriers (nothing
/// when no entry is left), with the copies of depth textures' twins ahead
/// of and behind it ([`Read::twins`]). The list is told what the entries
/// say of each texture (`HostList::stated`). Whether an entry orders
/// execute-indirect after it.
pub(crate) fn title_groups(list: &HostList, count: u32, groups: *const u8) -> bool {
    thread_local! {
        static READ: std::cell::RefCell<Read> = Default::default();
    }
    thread_local! {
        static ZERO: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    READ.with_borrow_mut(|read| ZERO.with_borrow_mut(|zero| {
        self::read(count, groups, read);
        read.prepare_for_list(list.compute);
        // `LARP_DISCARD_ZERO`: the entries whose textures are given zeros.
        discard_zero_plan(read, zero);
        #[cfg(feature = "diagnostics")]
        list.note_op(|| {
            let recorded = if read.kept.is_empty() && read.textures.is_empty() {
                "nothing recorded".to_owned()
            } else {
                format!(
                    "one Barrier call of {} global and {} texture barriers ({} twins given their depth textures, {} depth textures their twins)",
                    read.kept.len(),
                    read.textures.len(),
                    read.twins.iter().filter(|t| t.0).count(),
                    read.twins.iter().filter(|t| !t.0).count(),
                )
            };
            describe(count, groups, read, &recorded)
        });
        #[cfg(feature = "diagnostics")]
        stated(list, read);
        let versioned = crate::host::twin_versioning();
        // (`Read::statements`, its fields borrowed apart.)
        for (i, (texture, &(at, says))) in read.textures.iter().zip(&read.says).enumerate() {
            // A texture given zeros is written in this list.
            let says = says || zero.contains(&i);
            list.stated(&read.copies[at], texture.sub, texture.layout[1], says);
            if texture.discards_contents() {
                let host = &read.copies[at].texture;
                let raw = host.as_raw() as usize;
                if !read.discarded.contains(&raw) {
                    read.discarded.push(raw);
                    // Only asked where the answer can narrow the scope.
                    read.discarded_pooled = read.discarded_pooled || (versioned && alias_pooled(host));
                }
            }
        }
        let discard_scope = twin_discard_scope(read.discarded.len(), versioned, read.discarded_pooled);
        invalidate_discarded_twins(list, &read.discarded, discard_scope);
        // The list's own barrier below advances the indirect epoch. Compare
        // the incoming epoch and publish the outgoing one only after copies
        // out, zeroing and discard invalidations have run. Lists that never
        // touched their twin ledger skip locking it on discards/refusals.
        let ledger = (!read.twin_steps.is_empty()
            || ((discard_scope != TwinDiscard::Untouched || read.refused != 0) && list.has_twin_ledger()))
            && ledger_enabled();
        let before = ledger.then(|| list.indirect_epoch());
        read.batch_twin_copies();
        // `LARP_TWIN_COALESCE`: the call joins the list's pending barriers
        // as a call without twins does ([`twin_call_queues`]).
        let queues = twin_call_queues(
            !read.twins.is_empty(),
            zero.is_empty(),
            twin_coalesce(),
            coalesce_list_barriers(),
        );
        if !read.twins.is_empty() && !twin_call_skips_flush(queues, read.twins.iter().any(|t| !t.0)) {
            list.flush_pending_barriers();
        }
        let track_copied = ledger && !read.twin_steps.is_empty();
        if track_copied {
            read.twin_copied.clear();
            read.twin_copied.resize(read.twins.len(), false);
        }
        for (i, (_, at, twin, sub)) in read.twins.iter().enumerate().filter(|(_, t)| !t.0) {
            let depth = &read.copies[*at];
            let exit = (!list.compute && twin.plane_if_made().is_some() && *sub == WHOLE && twin_fast())
                .then(|| plane_pass_exit_entry(&read.textures, depth.texture.as_raw()))
                .flatten();
            let out = list.twin_out(depth, twin, *sub, exit.is_some());
            if out.left_written
                && let Some(entry) = exit
            {
                fold_plane_pass_exit(&mut read.textures[entry]);
            }
            if track_copied {
                read.twin_copied[i] = out.colour_copied;
            }
        }
        if !read.twin_waits.is_empty() {
            // The legacy wait is native work. Flush earlier title batches
            // first and prevent folding this list into a texture-only prelude.
            list.note_gpu_barrier_work();
            for twin in &read.twin_waits {
                list.holds_twin(twin);
            }
            crate::host::order_scoped_uavs(&list.list, read.twin_waits.iter().flat_map(|twin| {
                std::iter::once(&twin.colour.texture).chain(twin.plane_if_made().map(|plane| &plane.texture))
            }));
        }
        // `LARP_DEEP_BARRIERS` / `LARP_COPY_BATCH_BARRIERS`: entries that
        // order nothing are left out ([`refine_call`]). Not where zeros are
        // given: those keep the places of the call's entries.
        if zero.is_empty() {
            refine_call(&mut read.kept, &mut read.textures, crate::perf_flags::deep_barriers(), crate::perf_flags::copy_batch_barriers());
        }
        if !(read.kept.is_empty() && read.textures.is_empty()) {
            #[cfg(feature = "diagnostics")]
            crate::passes::by(stats::SITE_TITLE);
            if read.twins.is_empty() && zero.is_empty() {
                list.note_barriers(&read.kept, &read.textures);
            } else if queues {
                // Kept from folding into a barrier prelude; the pending
                // batch stays open for this call to join.
                list.note_queued_barrier_work();
                TWIN_CALLS_QUEUED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            } else {
                // Copies of zeros are native work: flush earlier batches
                // and keep this list from folding into a barrier prelude.
                list.note_gpu_barrier_work();
            }
            list.bump_indirect_epoch();
            // (Without the zeros, as the call stands.)
            if zero.is_empty() || !zero_discarded(list, read, zero) {
                if (read.twins.is_empty() || queues) && coalesce_list_barriers() {
                    list.queue_barriers(&read.kept, &read.textures);
                } else {
                    record(&list.list7, &read.kept, &read.textures);
                }
            }
            #[cfg(feature = "diagnostics")]
            recorded(list, stats::SITE_TITLE);
        }
        invalidate_discarded_twins(list, &read.discarded, discard_scope);
        if let Some(before) = before {
            read.twin_skip.resize(read.twins.len(), false);
            with_ledger(list, |l| {
                l.begin(list.id(), before, list.uses_key().1);
                l.epoch = list.indirect_epoch();
                l.twins.discards(&read.discarded, discard_scope);
                if read.refused != 0 || discard_scope == TwinDiscard::Every {
                    l.twins.clean.clear();
                } else {
                    l.twins.step(&read.twin_steps, &read.twin_copied, &mut read.twin_skip);
                }
            });
        }
        for (i, (_, at, twin, sub)) in read.twins.iter().enumerate().filter(|(_, t)| t.0) {
            if read.twin_skip.get(i).copied().unwrap_or(false) {
                twin_copy_left_out();
                continue;
            }
            // Entering UNORDERED_ACCESS lets shaders write the twin afterward,
            // and a false return means the copy was gated out or skipped; in
            // neither case may the pair be marked clean in `TwinLedger`.
            let _copied = list.twin_in(&read.copies[*at], twin, *sub);
        }
        // (The list holds the textures from here: `HostList::stated`.)
        read.textures.clear();
        read.copies.clear();
        read.twins.clear();
        read.twin_waits.clear();
        read.twin_steps.clear();
        read.twin_skip.clear();
        read.twin_copied.clear();
        read.discarded.clear();
        zero.clear();
        read.orders_indirect
    }))
}

/// What a title barrier call's discards (entries that drop a texture's
/// contents: the discard flag, or the undefined layout) end of the list's
/// depth/twin sync proofs (`HostList::synced_twin`, which leaves out a copy
/// between a depth texture and its twin that would copy what the other
/// already holds).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TwinDiscard {
    /// The call discards nothing: every proof stands.
    Untouched,
    /// The proofs naming a discarded texture end
    /// (`HostList::invalidate_twin_for`); those of the list's other pairs
    /// stand, as they do behind a write to an unrelated texture.
    Named,
    /// Every proof of the list ends (`HostList::invalidate_twin_contents`).
    Every,
}

/// [`TwinDiscard`] for a call discarding `discards` host textures, with
/// per-pair proofs (`versioned`, `LARP_TWIN_VERSIONING`) and whether one
/// of the discarded textures lives in the alias pool's shared memory
/// (`pooled`, [`alias_pooled`]). A discard of a texture placed over memory
/// another texture shares may change that other texture's bytes too (a
/// layout's metadata initialised in place, with no command of its own), so
/// there, as without per-pair proofs, every proof ends as it always did. A
/// texture of memory of its own drops only its own contents: the depth
/// textures and twins of other pairs hold what they held.
fn twin_discard_scope(discards: usize, versioned: bool, pooled: bool) -> TwinDiscard {
    match discards {
        0 => TwinDiscard::Untouched,
        _ if !versioned || pooled => TwinDiscard::Every,
        _ => TwinDiscard::Named,
    }
}

/// Ends the list's depth/twin sync proofs `scope` ([`twin_discard_scope`])
/// says the discards of host textures `discarded` end: ahead of the copies
/// out of the twins and again behind the call's barriers, ahead of the
/// copies into them (`title_groups`).
fn invalidate_discarded_twins(list: &HostList, discarded: &[usize], scope: TwinDiscard) {
    match scope {
        TwinDiscard::Untouched => {}
        TwinDiscard::Named => {
            for &raw in discarded {
                list.invalidate_twin_for(raw);
            }
        }
        TwinDiscard::Every => list.invalidate_twin_contents(),
    }
}

/// `LARP_TWIN_COALESCE` (default on; `0`/`off`/`false`/`no` turns it off,
/// and it needs `LARP_COALESCE_LIST_BARRIERS`): a title barrier call that
/// names a depth texture with a twin is queued with the list's pending
/// barriers ([`HostList::queue_barriers`]) as a call without one is, where
/// it was recorded as a `Barrier` call of its own behind the pending batch,
/// itself recorded as another:
/// - a call with copies into twins only (the texture entering
///   UNORDERED_ACCESS) joins the batch the calls before it left pending:
///   nothing of the layer's is recorded ahead of its entries (the copies
///   follow them), so the earlier batch is not recorded first;
/// - any such call stays pending behind the copies out of the twins and
///   the plane passes recorded ahead of it, for the calls that follow it
///   with no command between to join.
///
/// A pending batch is recorded before the list's next command of any kind
/// (`HostList::note_gpu_commands`, which every copy into a twin goes
/// through first), timestamp or close, and joins a call only where
/// [`Batch::try_merge`] finds no hazard between them; the call's entries
/// are those it was recorded with, in the same place among the list's
/// commands. Not with zeros given to discarded textures (native copies
/// between the call's entries).
///
/// [`HostList::queue_barriers`]: crate::host::HostList::queue_barriers
fn twin_coalesce() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = runtime_switch_on(std::env::var("LARP_TWIN_COALESCE").ok().as_deref());
        tracing::info!(on, "barriers: title barrier calls naming depth twins join the pending batch (LARP_TWIN_COALESCE)");
        on
    })
}

/// [`twin_coalesce`], since the start: title calls naming a depth texture
/// with a twin queued with the list's pending barriers.
pub(crate) static TWIN_CALLS_QUEUED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether a title barrier call is queued with the list's pending barriers
/// under [`twin_coalesce`]: one that names a depth texture with a twin
/// (`twins`), gives no zeros (`no_zeros`), with the switch (`enabled`) and
/// the list's coalescing (`coalesce`) on. A call without twins is queued by
/// the rule it always had, not this one.
fn twin_call_queues(twins: bool, no_zeros: bool, enabled: bool, coalesce: bool) -> bool {
    twins && no_zeros && enabled && coalesce
}

/// Whether a queued twin call (`queues`, [`twin_call_queues`]) leaves the
/// list's pending batch unrecorded ahead of its own entries: only with no
/// copy out of a twin (`any_out`), the one thing of the layer's recorded
/// ahead of the entries, which must find the earlier batch recorded (it
/// may hold the barrier that left the depth texture where the copy writes
/// it).
fn twin_call_skips_flush(queues: bool, any_out: bool) -> bool {
    queues && !any_out
}

// Store provenance, deep barriers and the twin ledger: Wave 4, adapted
// from larp-more-better v0.6.3 (`barriers.rs` `elides_deep_read_barrier`,
// `refine_textures`, GPL-3.0-or-later) to the host's own list state, which
// this module keeps beside the list ([`with_ledger`]).
//
// Not taken from LMB, each for want of a proof on this host:
// - Its compute UAV wait left out behind dispatches that touch nothing
//   (`exact_compute_uav`, `store_prov_compute_uav_clean`): LMB clears that
//   proof at every command its host records. Here the layer's own compute
//   work (DLSS, ray reconstruction, XeSS, the frame warp, ray tracing
//   builds, the indirect clamp) is recorded without moving the list's
//   indirect epoch, and a title's wait behind an upscaler pass the layer
//   replaced may be what orders that work: nothing here could tell.
// - Its narrowed SyncBefore of render target and depth writes
//   (`refine_textures`) and of buffer copies (`Wait::BufferCopyBefore`):
//   a layout does not tell the SyncAfter of the barrier before
//   ([`around`]'s rule), and buffers have writers whose scope is not a
//   shading stage (`WriteBufferImmediate`, post-build information).

// `HostList::twin_out` reports `TwinOut::colour_copied` per call and
// `HostList::twin_in` returns whether its copy executed, so the ledger is
// sound alongside `LARP_TWIN_ASKED_GATE` without guessing from counters or
// the plane pass's exit layout.
fn ledger_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(crate::perf_flags::twin_ledger)
}

fn ledger_access(r: &TextureRecord) -> bool {
    r.flags == 0 && (0..2).all(|i| {
        let access = r.access[i];
        if r.sync[i] == SYNC_NONE || r.sync[i] & SYNC_SPLIT != 0 || access == ACCESS_COMMON {
            return false;
        }
        let allowed = match r.layout[i] {
            LAYOUT_GENERIC_READ | LAYOUT_DIRECT_GENERIC_READ => LAYOUTS[1],
            LAYOUT_DEPTH_STENCIL_READ => ACCESS_DEPTH_STENCIL_READ,
            LAYOUT_RESOLVE_SOURCE => ACCESS_RESOLVE_SOURCE,
            LAYOUT_SHADING_RATE_SOURCE => 0x10000,
            l if unordered_layout(l) || twin_read_only_layout(l) => texture_access_mask(l),
            _ => return false,
        };
        access & !allowed == 0
    })
}

// Normalize only direct one-plane copies. A flat index counts mips
// first. Reject overflow and out-of-bounds ranges instead of relying on
// the copy loop clipping them, which cannot prove the requested extent.
fn direct_range([mips, slices, planes]: [u32; 3], sub: [u32; 6]) -> Option<[u32; 6]> {
    if mips == 0 || slices == 0 || planes != 1 {
        return None;
    }
    let count = mips.checked_mul(slices)?;
    if sub == WHOLE {
        return Some([0, mips, 0, slices, 0, 1]);
    }
    let [m, n, s, k, p, q] = sub;
    if n == 0 {
        return (m < count).then(|| [m % mips, 1, m / mips, 1, 0, 1]);
    }
    (m.checked_add(n)? <= mips && k > 0 && s.checked_add(k)? <= slices && p == 0 && q == 1).then_some(sub)
}

fn join_direct_copies(shape: [u32; 3], a: [u32; 6], b: [u32; 6]) -> Option<[u32; 6]> {
    let joined = adjacent_ranges(direct_range(shape, a)?, direct_range(shape, b)?)?;
    // A complete rectangle lets HostList issue a single CopyResource.
    Some(if joined == [0, shape[0], 0, shape[1], 0, 1] { WHOLE } else { joined })
}

// Treat the completed prefix as a stack. Two completed rows can become
// a whole resource. Swapping with retired entries avoids cloning Arcs.
fn compact_twin_copies<T>(
    copies: &mut Vec<(bool, usize, T, [u32; 6])>,
    direct_shape: impl Fn(usize, &T, &T) -> Option<[u32; 3]>,
) {
    let mut out = 0;
    for i in 0..copies.len() {
        copies.swap(out, i);
        out += 1;
        while out >= 2 {
            let (left, right) = copies.split_at_mut(out - 1);
            let (into, at, twin, sub) = &mut left[out - 2];
            let next = &right[0];
            if *into != next.0 || *at != next.1 {
                break;
            }
            let Some(shape) = direct_shape(*at, twin, &next.2) else { break };
            let Some(joined) = join_direct_copies(shape, *sub, next.3) else { break };
            *sub = joined;
            out -= 1;
        }
    }
    copies.truncate(out);
}

/// One title entry naming a depth texture with a twin, as the list's twin
/// ledger reads it ([`TwinLedger::step`]): the host texture, whether a copy
/// between it and its twin of `sub` proves the pair in sync
/// (`crate::resource::Twin::copies_keep_pair`), the title's layouts,
/// range and flags, and the copy the entry stands for, if any (into the
/// twin, true, or out of it) with its place in [`Read::twins`].
#[derive(Clone, Copy, Debug)]
struct TwinStep {
    depth: usize,
    colour: usize,
    eligible: bool,
    layout: [u32; 2],
    sub: [u32; 6],
    flags: u32,
    twin: Option<(bool, usize)>,
}

impl TwinStep {
    fn invalidates(&self) -> bool {
        !self.eligible || self.flags != 0 || self.layout.contains(&LAYOUT_UNDEFINED)
    }
}

/// The title layouts in which nothing writes a depth texture or its twin:
/// reads of shaders, of the depth test, of copies and resolves, of the
/// shading rate, including the queue-specific variants. Not COMMON, which
/// holds copies' writes and (queue-specific) unordered access, nor any
/// layout not named here.
fn twin_read_only_layout(layout: u32) -> bool {
    matches!(
        layout,
        LAYOUT_GENERIC_READ
            | LAYOUT_DEPTH_STENCIL_READ
            | LAYOUT_SHADER_RESOURCE
            | LAYOUT_COPY_SOURCE
            | LAYOUT_RESOLVE_SOURCE
            | LAYOUT_SHADING_RATE_SOURCE
            | LAYOUT_DIRECT_GENERIC_READ
            | 21
            | 22
            | 25
            | 27
            | 28
    )
}

/// The most pairs one list's ledger keeps: past it the ledger starts over
/// (forgetting proves nothing, so only copies come back).
const LEDGER_PAIRS: usize = 64;

/// The ranges of depth textures that hold what their twins hold at this
/// point of one host list's recording, as the list's own commands made
/// them (a copy between the two, `HostList::twin_out`), kept through the
/// title's entries that take the texture only to layouts nothing writes
/// it or its twin in ([`twin_read_only_layout`]). An entry that takes it
/// anywhere else, discards it, names it twice in one call, or names a
/// range no copy proves, forgets every range of the texture.
///
/// Behind such a proof the copy into the twin as the title takes the
/// range back into UNORDERED_ACCESS (`HostList::twin_in`) would copy what
/// the twin already holds: it is left out. Only one list's commands count
/// (they run in the order recorded, nothing of another list's between
/// them), as with the host's own proofs (`HostList::twin_copy`). The copy
/// out of the twin is never left out here: shaders write the twin while
/// the texture is in UNORDERED_ACCESS.
#[derive(Default, Debug)]
struct TwinLedger {
    clean: Vec<(usize, usize, [u32; 6])>,
}

impl TwinLedger {
    /// Both resources must match and the entire requested rectangle
    /// must lie inside a single validated proof.
    fn covers_pair(&self, depth: usize, colour: usize, sub: [u32; 6]) -> bool {
        self.clean.iter().any(|&(d, c, s)| {
            if d != depth || c != colour {
                return false;
            }
            s == WHOLE || (sub != WHOLE && s[4..] == sub[4..] && [0, 2].into_iter().all(|i| {
                s[i] <= sub[i] && sub[i + 1] != 0 && sub[i + 1] <= s[i + 1].saturating_sub(sub[i] - s[i])
            }))
        })
    }

    fn forget(&mut self, depth: usize) {
        self.clean.retain(|&(d, _, _)| d != depth);
    }

    /// A title call's discards of host textures `discarded`, `scope` as
    /// [`twin_discard_scope`] gives it: as the host's own proofs end
    /// ([`invalidate_discarded_twins`]), every range proved ends where a
    /// discarded texture may share memory with a depth texture, else the
    /// discarded textures' own.
    fn discards(&mut self, discarded: &[usize], scope: TwinDiscard) {
        match scope {
            TwinDiscard::Untouched => {}
            TwinDiscard::Named => {
                for &raw in discarded {
                    self.forget(raw);
                }
            }
            TwinDiscard::Every => self.clean.clear(),
        }
    }

    fn synced(&mut self, depth: usize, colour: usize, sub: [u32; 6]) {
        if self.covers_pair(depth, colour, sub) {
            return;
        }
        if self.clean.len() >= LEDGER_PAIRS {
            self.clean.clear();
        }
        self.clean.push((depth, colour, sub));
    }

    /// The title call's entries `steps`, in its order: `skip[i]` set for
    /// each copy into a twin (its place `i` in [`Read::twins`]) that the
    /// ledger proves would copy what the twin holds; the ledger left as
    /// the call leaves the textures (the copies out of twins it names
    /// recorded ahead of it, as `title_groups` records them, with
    /// `copied[i]` true only when the colour twin copy actually executed).
    fn step(&mut self, steps: &[TwinStep], copied: &[bool], skip: &mut [bool]) {
        // A pathological group must not cause an unbounded quadratic
        // duplicate check while holding the list's ledger lock.
        if steps.len() > LEDGER_PAIRS {
            self.clean.clear();
            return;
        }
        for s in steps {
            let alone = steps.len() == 1 || steps.iter().filter(|o| o.depth == s.depth).nth(1).is_none();
            if !alone || s.invalidates() {
                self.forget(s.depth);
                continue;
            }
            let from_read = twin_read_only_layout(s.layout[0]);
            let kept = twin_read_only_layout(s.layout[1]);
            match s.twin {
                Some((true, at)) => {
                    if let Some(slot) = skip.get_mut(at) {
                        *slot = from_read && self.covers_pair(s.depth, s.colour, s.sub);
                    }
                    // Into UNORDERED_ACCESS: shaders may write the twin, and a
                    // gated/skipped `twin_in` proves nothing; never mark clean.
                    self.forget(s.depth);
                }
                Some((false, at)) if kept && unordered_layout(s.layout[0]) => {
                    self.forget(s.depth);
                    // Only mark clean when `HostList::twin_out` actually
                    // executed the colour copy (not gated out or skipped).
                    if copied.get(at).copied().unwrap_or(false) {
                        self.synced(s.depth, s.colour, s.sub);
                    }
                }
                _ if from_read && kept => {}
                _ => self.forget(s.depth),
            }
        }
    }
}

/// What this module keeps of one host list's recording directly on the list
/// ([`HostList::twin_ledger`], [`with_ledger`]): the list's number
/// ([`HostList::id`], new at each reset) and its twin ledger.
#[derive(Default)]
pub(crate) struct ListLedger {
    id: u64,
    epoch: u64,
    uses: u64,
    twins: TwinLedger,
}

impl ListLedger {
    // ClearDSV, copies, resolves and storing dispatches bump the indirect
    // epoch independently of layout changes. A change of texture use
    // (including switching to a writable DSV) is another veto. Neither
    // counter alone proves equality: the read-only layout test still applies.
    fn begin(&mut self, id: u64, epoch: u64, uses: u64) {
        if (self.id, self.epoch, self.uses) != (id, epoch, uses) {
            self.twins.clean.clear();
            self.id = id;
            self.epoch = epoch;
            self.uses = uses;
        }
    }

    pub(crate) fn clear(&mut self) {
        self.id = 0;
        self.epoch = 0;
        self.uses = 0;
        self.twins.clean.clear();
    }
}

/// `f` on the ledger stored directly on `list` (zero global mutex contention
/// across concurrent recording threads). Called only where a call names a depth
/// texture with a twin, or discards/refuses while the list's ledger is active.
fn with_ledger<R>(list: &HostList, f: impl FnOnce(&mut ListLedger) -> R) -> R {
    list.with_twin_ledger(f)
}

/// A copy into a twin left out by the ledger: counted, said once.
fn twin_copy_left_out() {
    if crate::resource::TWIN_COPIES_LEFT_OUT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
        tracing::info!(
            "depth twins: copies into a twin left out where the list proved the depth texture unchanged since it \
             last copied the pair (LARP_TWIN_LEDGER)"
        );
    }
}

/// `LARP_DEEP_BARRIERS`: same-layout read-to-read texture barriers and
/// read-to-read global barriers left out ([`orders_nothing`]).
static IDENTITY_READS_ELIDED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// `LARP_COPY_BATCH_BARRIERS`: exact repeats of a texture barrier that
/// changes no layout, in one call, left out ([`repeats_earlier`]).
static REPEATS_COLLAPSED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// A sync scope of one stage: one bit, not an aggregate (ALL, DRAW,
/// ALL_SHADING, NON_PIXEL_SHADING), not SPLIT. Any scope that overlaps it
/// contains it (the aggregates expand to their stages).
fn single_stage(sync: u32) -> bool {
    const AGGREGATES: u32 = SYNC_ALL | SYNC_DRAW | SYNC_ALL_SHADING | 0x2000 | SYNC_SPLIT;
    sync.is_power_of_two() && sync & AGGREGATES == 0
}

/// Accesses that write nothing: vertex, constant and index buffers, depth
/// reads, shader resources, indirect arguments, copy and resolve sources,
/// ray tracing structure reads, the shading rate. Not COMMON (any) nor
/// NO_ACCESS.
const READ_ACCESSES: u32 = 0x1 | ACCESS_CONSTANT_BUFFER | 0x4 | ACCESS_DEPTH_STENCIL_READ | ACCESS_SHADER_RESOURCE
    | ACCESS_INDIRECT_ARGUMENT | ACCESS_COPY_SOURCE | ACCESS_RESOLVE_SOURCE | 0x4000 | 0x10000;

fn reads_only(access: u32) -> bool {
    access != ACCESS_COMMON && access != ACCESS_NO_ACCESS && access & !READ_ACCESSES == 0
}

/// Whether a barrier of sync `sync`, accesses `access` (and, for a
/// texture, one layout on both sides, no flags) orders nothing: reads
/// before and after (no write to make visible, no hazard between reads), in
/// one stage the same on both sides. It changes no layout. What it would
/// add for a later barrier is the work before it in its stage, which any
/// later barrier whose SyncBefore reaches that stage waits for anyway
/// ([`single_stage`]); so leaving it out changes no ordering. A barrier
/// between two stages, or of an aggregate scope, chains one stage's work to
/// another's (LMB's wider `elides_deep_read_barrier` would drop those): kept.
fn orders_nothing(sync: [u32; 2], access: [u32; 2]) -> bool {
    sync[0] == sync[1] && single_stage(sync[0]) && reads_only(access[0]) && reads_only(access[1])
}

fn texture_orders_nothing(t: &Texture) -> bool {
    t.layout[0] == t.layout[1] && t.layout[0] != LAYOUT_UNDEFINED && t.flags == 0 && orders_nothing(t.sync, t.access)
}

fn same_texture_barrier(a: &Texture, b: &Texture) -> bool {
    a.resource == b.resource && a.sub == b.sub && a.sync == b.sync && a.access == b.access && a.layout == b.layout
        && a.flags == b.flags
}

/// Whether `textures[at]` changes no layout and repeats an earlier barrier
/// of the call exactly, with no barrier between them changing the layout of
/// its texture: one `Barrier` call applies both at one point. Never an
/// ordering boundary ([`Texture::ordering_boundary`]): each half of a split
/// barrier pairs with one other half, so a repeated begin left out would
/// leave a later end without its begin.
fn repeats_earlier(textures: &[Texture], at: usize) -> bool {
    let t = &textures[at];
    t.layout[0] == t.layout[1]
        && !t.ordering_boundary()
        && textures[..at].iter().any(|e| same_texture_barrier(e, t))
        && textures[..at].iter().filter(|e| e.resource == t.resource).all(|e| e.layout == t.layout && e.flags == 0)
}

/// One title call's barriers, finalized ([`Read::prepare_for_list`]), less
/// those that order nothing ([`orders_nothing`], `deep`) and the exact
/// repeats ([`repeats_earlier`], `collapse`). Returns how many of each
/// were left out.
fn refine_call(globals: &mut Vec<Global>, textures: &mut Vec<Texture>, deep: bool, collapse: bool) -> [u64; 2] {
    let mut out = [0u64; 2];
    if deep {
        let before = globals.len() + textures.len();
        globals.retain(|g| !orders_nothing(g.sync, g.access));
        textures.retain(|t| !texture_orders_nothing(t));
        out[0] = (before - globals.len() - textures.len()) as u64;
    }
    if collapse && textures.len() > 1 {
        let mut at = 1;
        while at < textures.len() {
            if repeats_earlier(textures, at) {
                textures.remove(at);
                out[1] += 1;
            } else {
                at += 1;
            }
        }
    }
    if out[0] != 0 {
        IDENTITY_READS_ELIDED.fetch_add(out[0], std::sync::atomic::Ordering::Relaxed);
    }
    if out[1] != 0 {
        REPEATS_COLLAPSED.fetch_add(out[1], std::sync::atomic::Ordering::Relaxed);
    }
    out
}

/// A legacy transition of the title's (`ResourceBarrier`) of title texture
/// `resource` from state `before` to `after`, of one subresource or all
/// (`u32::MAX`): the texture barrier between the layouts the specification
/// gives the two states, with every access either holds, recorded as a
/// title entry is ([`title_groups`]). A title texture is driven by
/// enhanced barriers alone.
pub(crate) fn title_transition(list: &HostList, resource: usize, subresource: u32, before: u32, after: u32) {
    let record = TextureRecord {
        sync: [SYNC_ALL, SYNC_ALL],
        access: [ACCESS_COMMON, ACCESS_COMMON],
        layout: [state_layout(before), state_layout(after)],
        resource,
        sub: [subresource, 0, 0, 0, 0, 0],
        flags: 0,
        _pad: 0,
    };
    let group = Group { kind: GROUP_TEXTURE, count: 1, records: std::ptr::from_ref(&record).cast() };
    title_groups(list, 1, std::ptr::from_ref(&group).cast());
}

/// The title's wait for earlier work (pipeline sync 0x420) on `list`: a
/// global barrier ALL / COMMON to ALL / COMMON.
pub(crate) fn sync_wait(list: &HostList) {
    #[cfg(feature = "diagnostics")]
    crate::passes::by(stats::SITE_SYNC);
    list.note_barriers(&[FULL], &[]);
    list.bump_indirect_epoch();
    if coalesce_list_barriers() {
        list.queue_barriers(&[FULL], &[]);
    } else {
        record(&list.list7, &[FULL], &[]);
    }
    #[cfg(feature = "diagnostics")]
    recorded(list, stats::SITE_SYNC);
}

/// The title's wait for earlier work as [`sync_wait`] records it.
pub(crate) fn sync_on(list: &ID3D12GraphicsCommandList7) {
    record(list, &[FULL], &[]);
}

/// What `crate::barriers` keeps of a host list's draws and barrier calls
/// (`crate::host::HostList::barrier_marks`), for the list numbered `id`
/// ([`HostList::id`]): taken anew when the number is not the list's now.
#[cfg(feature = "diagnostics")]
#[derive(Default)]
pub(crate) struct Marks {
    id: u64,
    /// A key of the target set of the list's last draw, and the barrier
    /// calls recorded since ([`drawn`]).
    targets: u64,
    since_draw: u32,
    /// Barrier calls of any kind recorded into the list ([`recorded`],
    /// [`other_barrier`]).
    calls: u64,
    /// The title's barrier calls ordering execute-indirect after them, and
    /// its syncs 0x420 ([`title_ordered_indirect`]).
    ordering: u64,
    /// The layout the title's barriers in this list last stated of each
    /// texture they named ([`stated`]): of the whole texture, or none where
    /// its last entry named a range of subresources.
    stated: std::collections::HashMap<usize, Option<u32>>,
    /// The uses in this list of textures no barrier of the list had named,
    /// each its texture, the host state the use needs and the use's place
    /// in the code: counted when the list is submitted ([`submitted`]).
    pending: Vec<(usize, u32, (&'static str, u32))>,
}

#[cfg(feature = "diagnostics")]
fn marks(list: &HostList) -> std::sync::MutexGuard<'_, Marks> {
    let mut marks = list.barrier_marks();
    let id = list.id();
    if marks.id != id {
        *marks = Marks { id, ..Default::default() };
    }
    marks
}

/// Diagnostics: the layouts a title call states of its textures are kept
/// for the list ([`Marks::stated`]), for [`used`] and
/// [`submitted`]. (A texture a call names both whole and by a range counts
/// as named by the range: the call's order between the two is not kept.)
#[cfg(feature = "diagnostics")]
fn stated(list: &HostList, read: &Read) {
    if read.told.is_empty() && read.ranged_named.is_empty() {
        return;
    }
    let mut marks = marks(list);
    for &(resource, index) in &read.told {
        marks.stated.insert(resource, Some(read.textures[index].layout[1]));
    }
    for &resource in &read.ranged_named {
        marks.stated.insert(resource, None);
    }
}

/// The host states a texture in layout `layout` (a `D3D12_BARRIER_LAYOUT`)
/// may be used in, by the enhanced barriers specification's table of the
/// accesses each layout is compatible with: shader reads 0x40 | 0x80, depth
/// read 0x20 and write 0x10, render target 0x4, unordered access 0x8, copy
/// destination 0x400 and source 0x800, resolve destination 0x1000 and
/// source 0x2000; as the host has the title's layout ([`side`]). A layout
/// not in the table holds none.
#[cfg(feature = "diagnostics")]
fn layout_holds(layout: u32) -> u32 {
    const SHADER: u32 = 0x40 | 0x80;
    match layout {
        // COMMON; GENERIC_READ.
        0 => SHADER | 0x400 | 0x800,
        1 => SHADER | 0x800,
        // RENDER_TARGET, UNORDERED_ACCESS, DEPTH_STENCIL_WRITE and _READ,
        // SHADER_RESOURCE, COPY_SOURCE, COPY_DEST, RESOLVE_SOURCE and _DEST.
        2 => 0x4,
        3 => 0x8,
        4 => 0x10 | 0x20,
        5 => 0x20,
        // (GENERIC_READ on the host, [`side`].)
        6 => SHADER | 0x800,
        7 => 0x800,
        8 => 0x400,
        9 => 0x2000,
        10 => 0x1000,
        // The back buffer handed to the display: the common layout on the
        // host ([`side`]).
        31 => SHADER | 0x400 | 0x800,
        // Queue-specific layouts. Only direct generic read also holds
        // depth reads and resolve source.
        18 | 24 => SHADER | 0x400 | 0x800 | 0x8,
        19 => SHADER | 0x800 | 0x20 | 0x2000,
        25 => SHADER | 0x800,
        20 | 26 => 0x8,
        21 | 27 => SHADER,
        22 | 28 => 0x800,
        23 | 29 => 0x400,
        _ => 0,
    }
}

/// Diagnostics: a command of the title's in `list` uses title texture
/// `resource` in a way that needs host state `wanted` (the legacy state of
/// the use: a target, a depth target read or written, a shader's read or
/// unordered access, a copy's or resolve's side), at `at` in the code.
/// Counted by what the title's own barriers said of the texture
/// ([`stats::Moved`]): the layer records no layout change for the use, so
/// the layout the title states must hold it. With a barrier of the texture
/// in the list already, by that; else when the list is submitted
/// ([`submitted`]), by the barriers of the lists submitted before it: the
/// title states a list's first use of a texture in a list of its own,
/// recorded when the lists are submitted and submitted ahead of them
/// (`gctx_barrier_record_transition`'s first uses).
#[cfg(feature = "diagnostics")]
pub(crate) fn used(list: &HostList, resource: usize, wanted: u32, at: &'static std::panic::Location<'static>) {
    use stats::Moved;
    let site = (at.file(), at.line());
    let said = {
        let mut marks = marks(list);
        let Some(&said) = marks.stated.get(&resource) else {
            marks.pending.push((resource, wanted, site));
            return;
        };
        said
    };
    count_move(said, wanted, site, [Moved::Stated, Moved::Other, Moved::Ranged]);
}

/// Diagnostics: `list` is submitted, in the title's order. Its uses of
/// textures no barrier of its own had named ([`used`]) are counted
/// by what the lists submitted before it said, and what its own barriers
/// say is kept for the lists after it ([`stats::NAMED`]).
#[cfg(feature = "diagnostics")]
pub(crate) fn submitted(list: &HostList) {
    use stats::Moved;
    let (pending, stated) = {
        let mut marks = marks(list);
        let stated: Vec<(usize, Option<u32>)> = marks.stated.iter().map(|(&r, &s)| (r, s)).collect();
        (std::mem::take(&mut marks.pending), stated)
    };
    if pending.is_empty() && stated.is_empty() {
        return;
    }
    let said: Vec<Option<Option<u32>>> = {
        let mut named = stats::NAMED.lock().unwrap_or_else(|e| e.into_inner());
        let named = named.get_or_insert_with(Default::default);
        let said = pending.iter().map(|p| named.get(&p.0).copied()).collect();
        named.extend(stated);
        said
    };
    for (&(_, wanted, site), said) in pending.iter().zip(said) {
        match said {
            Some(said) => count_move(said, wanted, site, [Moved::EarlierStated, Moved::EarlierOther, Moved::EarlierRanged]),
            None => count_move(None, wanted, site, [Moved::Never; 3]),
        }
    }
}

/// One use counted ([`stats::MOVED`]): `said`, the layout
/// the title's last barrier left the whole texture in (none: it named a
/// range), holds host state `wanted`, does not, or is none, as `classes`.
#[cfg(feature = "diagnostics")]
fn count_move(said: Option<u32>, wanted: u32, site: (&'static str, u32), classes: [stats::Moved; 3]) {
    // (The common state, no bit: held by the common layouts alone.)
    let holds = |layout: u32| {
        if wanted == 0 { matches!(layout, 0 | 18 | 24) } else { layout_holds(layout) & wanted == wanted }
    };
    let class = match said {
        Some(layout) if holds(layout) => classes[0],
        Some(layout) => {
            let mut other = stats::MOVED_OTHER.lock().unwrap_or_else(|e| e.into_inner());
            *other.get_or_insert_with(Default::default).entry((layout, wanted)).or_insert(0) += 1;
            classes[1]
        }
        None => classes[2],
    };
    let mut moved = stats::MOVED.lock().unwrap_or_else(|e| e.into_inner());
    moved.get_or_insert_with(Default::default).entry(site).or_insert([0; 7])[class as usize] += 1;
}

/// A host barrier call of site `site` was recorded into `list`.
#[cfg(feature = "diagnostics")]
pub(crate) fn recorded(list: &HostList, site: usize) {
    stats::add(site, 1);
    let mut marks = marks(list);
    marks.since_draw += 1;
    marks.calls += 1;
}

/// A barrier call of no site above was recorded into `list` (the title's
/// legacy barriers): for [`epochs`] only.
#[cfg(feature = "diagnostics")]
pub(crate) fn other_barrier(list: &HostList) {
    marks(list).calls += 1;
}

/// A title barrier call with an entry ordering execute-indirect after it,
/// or a sync 0x420, was recorded into `list`: for [`epochs`].
#[cfg(feature = "diagnostics")]
pub(crate) fn title_ordered_indirect(list: &HostList) {
    marks(list).ordering += 1;
}

/// The barrier calls of any kind recorded into `list` so far, and the
/// title's calls ordering execute-indirect ([`Marks`]): what
/// `crate::draw::State`'s count of unordered views compares.
#[cfg(feature = "diagnostics")]
pub(crate) fn epochs(list: &HostList) -> (u64, u64) {
    let marks = marks(list);
    (marks.calls, marks.ordering)
}

/// A draw into the target set `targets` (a key of its handles) is
/// recorded into `list`: the barrier calls recorded since the list's last
/// draw into the same set are counted (each may end a render pass that
/// the draws could have shared).
#[cfg(feature = "diagnostics")]
pub(crate) fn drawn(list: &HostList, targets: u64) {
    let mut marks = marks(list);
    if marks.targets == targets {
        stats::add(stats::BETWEEN_DRAWS, u64::from(marks.since_draw));
    }
    marks.targets = targets;
    marks.since_draw = 0;
}

/// What orders the record of an indirect execution of the title's own
/// record on the host (counted).
#[cfg(feature = "diagnostics")]
pub(crate) enum Execution {
    /// Unclamped, the record in an unordered access range bound earlier in
    /// its host list; whether a title barrier ordering execute-indirect
    /// stands after the last such bind.
    Bound(bool),
    /// Unclamped, the record bound as a UAV nowhere earlier in its host
    /// list (written in another list, or not by a shader).
    Elsewhere,
    /// Clamped (the clamp reads the record in a shader).
    Clamped,
}

/// An indirect execution of the title's record, `first` of its host list.
#[cfg(feature = "diagnostics")]
pub(crate) fn execution(e: Execution, first: bool) {
    stats::add(
        match e {
            Execution::Bound(true) => stats::INDIRECT_BOUND_ORDERED,
            Execution::Bound(false) => stats::INDIRECT_BOUND_OPEN,
            Execution::Elsewhere => stats::INDIRECT_ELSEWHERE,
            Execution::Clamped => stats::INDIRECT_CLAMPED,
        },
        1,
    );
    if first {
        stats::add(stats::INDIRECT_FIRST, 1);
    }
}

/// A command binding an unordered access view that a command which may
/// store bound earlier in its host list, with no barrier call between
/// (`indirect`: an indirect execution), counted.
#[cfg(feature = "diagnostics")]
pub(crate) fn unordered(indirect: bool) {
    stats::add(if indirect { stats::UNORDERED_INDIRECT } else { stats::UNORDERED_OTHER }, 1);
}

/// A pipeline sync of the title's: vt+0x418 (`cache`, a cache write-back
/// or invalidate) or vt+0x420 (a wait for earlier work), counted and noted.
#[cfg(feature = "diagnostics")]
pub(crate) fn sync_seen(list: &HostList, cache: bool, flags: u32, control: u32, recorded: &str) {
    stats::add(if cache { stats::SYNC_418 } else { stats::SYNC_420 }, 1);
    list.note_op(|| {
        format!(
            "pipeline sync {} flags {flags:#x} control {control:#x}: {recorded}",
            if cache { "0x418 (caches)" } else { "0x420 (wait for earlier work)" }
        )
    });
}

#[cfg(feature = "diagnostics")]
pub(crate) mod stats {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    use super::Global;

    pub(crate) const CALLS: usize = 0;
    pub(crate) const BUFFER_ENTRIES: usize = 1;
    pub(crate) const TEXTURE_ENTRIES: usize = 2;
    pub(crate) const PASSED: usize = 3;
    pub(crate) const DROPPED_BEFORE: usize = 4;
    pub(crate) const DROPPED_AFTER: usize = 5;
    pub(crate) const EMPTY_CALLS: usize = 6;
    pub(crate) const UNKNOWN_GROUPS: usize = 7;
    pub(crate) const UNKNOWN_VALUES: usize = 8;
    pub(crate) const CALLS_ORDERING_INDIRECT: usize = 9;
    pub(crate) const INDIRECT_FIRST: usize = 10;
    pub(crate) const INDIRECT_BOUND_ORDERED: usize = 11;
    pub(crate) const INDIRECT_BOUND_OPEN: usize = 12;
    pub(crate) const INDIRECT_ELSEWHERE: usize = 13;
    pub(crate) const INDIRECT_CLAMPED: usize = 14;
    pub(crate) const SITE_TITLE: usize = 15;
    pub(crate) const SITE_COPY_BEFORE: usize = 16;
    pub(crate) const SITE_COPY_BETWEEN: usize = 17;
    pub(crate) const SITE_COPY_AFTER: usize = 18;
    pub(crate) const SITE_DUMP: usize = 19;
    pub(crate) const SITE_SYNC: usize = 20;
    pub(crate) const BETWEEN_DRAWS: usize = 21;
    pub(crate) const SYNC_418: usize = 22;
    pub(crate) const SYNC_420: usize = 23;
    pub(crate) const SITE_CLAMP_AFTER: usize = 24;
    pub(crate) const UNORDERED_INDIRECT: usize = 25;
    pub(crate) const UNORDERED_OTHER: usize = 26;
    pub(crate) const ANY_ACCESS: usize = 27;
    pub(crate) const TEXTURES_PASSED: usize = 28;
    pub(crate) const TEXTURES_REFUSED: usize = 29;
    pub(crate) const BRACKETS: usize = 30;
    pub(crate) const TWINS_IN: usize = 31;
    pub(crate) const TWINS_OUT: usize = 32;
    pub(crate) const TWINS_NOT: usize = 33;
    const COUNTERS: usize = 34;

    static COUNT: [AtomicU64; COUNTERS] = [const { AtomicU64::new(0) }; COUNTERS];
    /// All entries by their four values, and buffer entries by object.
    static ENTRIES: Mutex<Option<(HashMap<Global, u64>, HashMap<usize, u64>)>> = Mutex::new(None);

    pub(crate) fn entries(entries: &[(Global, Option<usize>)]) {
        if entries.is_empty() {
            return;
        }
        let mut counts = ENTRIES.lock().unwrap_or_else(|e| e.into_inner());
        let (pairs, objects) = counts.get_or_insert_with(Default::default);
        for &(global, buffer) in entries {
            *pairs.entry(global).or_default() += 1;
            if let Some(buffer) = buffer {
                *objects.entry(buffer).or_default() += 1;
            }
        }
    }

    pub(crate) fn add(c: usize, n: u64) {
        COUNT[c].fetch_add(n, Relaxed);
    }

    /// What the title's barriers said of a texture a command of the
    /// title's uses (`super::used`). The last one in the same list: left the
    /// whole texture in a layout that holds the use; in one that does not;
    /// named a range of its subresources. With none in the list yet, the
    /// last one of the lists submitted before it (`super::submitted`), the
    /// same three. Or no barrier of the title's in a list submitted before
    /// named the texture.
    #[derive(Clone, Copy)]
    pub(crate) enum Moved {
        Stated = 0,
        Other = 1,
        Ranged = 2,
        EarlierStated = 3,
        EarlierOther = 4,
        EarlierRanged = 5,
        Never = 6,
    }
    /// The uses by their place in the code and [`Moved`].
    pub(crate) static MOVED: Mutex<Option<HashMap<(&'static str, u32), [u64; 7]>>> = Mutex::new(None);
    /// Those of [`Moved::Other`] and [`Moved::EarlierOther`] by the
    /// title's layout and the host state the use needs.
    pub(crate) static MOVED_OTHER: Mutex<Option<HashMap<(u32, u32), u64>>> = Mutex::new(None);
    /// The textures a title barrier named in a list submitted so far, each
    /// with the layout the last one left the whole of it in (none: it named
    /// a range), in the order of submission. By the resource object's
    /// address: one made again at an address has what was said of the one
    /// before.
    pub(crate) static NAMED: Mutex<Option<HashMap<usize, Option<u32>>>> = Mutex::new(None);

    /// The barrier lines of the diagnostics report, per frame.
    pub(crate) fn report(frames: f64) {
        let c: Vec<f64> = COUNT.iter().map(|a| a.swap(0, Relaxed) as f64 / frames).collect();
        let (pairs, objects) = ENTRIES.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
        let mut objects: Vec<(usize, u64)> = objects.into_iter().collect();
        objects.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        let most = objects.first().map_or_else(
            || "none".to_owned(),
            |&(object, n)| {
                let size = crate::resource::buffer_bytes(object as crate::object::This)
                    .map_or_else(|| "not a title buffer now".to_owned(), |(_, size)| format!("{size:#x} bytes"));
                format!("{:.1} name the most-named object {object:#x} ({size})", n as f64 / frames)
            },
        );
        let others: u64 = objects.iter().skip(1).map(|&(_, n)| n).sum();
        tracing::debug!(
            "  title barriers per frame: {:.1} calls ({:.1} with nothing passed to the host, {:.1} with an entry \
             ordering execute-indirect after it); entries {:.1} buffer, {:.1} texture; of the buffer entries {:.1} \
             kept as global barriers ({:.1} of them given any access, their pair being none a global barrier takes), \
             dropped {:.1} with SyncBefore NONE and {:.1} with SyncAfter NONE; of the texture entries {:.1} passed as \
             texture barriers on their host textures and {:.1} not (the host refused the texture; must be 0); {:.1} \
             groups of an unknown type or count and {:.1} entries with a value outside the title's mappings, each \
             made a full barrier; of the buffer entries {most}, {:.1} name {} other objects",
            c[CALLS],
            c[EMPTY_CALLS],
            c[CALLS_ORDERING_INDIRECT],
            c[BUFFER_ENTRIES],
            c[TEXTURE_ENTRIES],
            c[PASSED],
            c[ANY_ACCESS],
            c[DROPPED_BEFORE],
            c[DROPPED_AFTER],
            c[TEXTURES_PASSED],
            c[TEXTURES_REFUSED],
            c[UNKNOWN_GROUPS],
            c[UNKNOWN_VALUES],
            others as f64 / frames,
            objects.len().saturating_sub(1),
        );
        tracing::debug!(
            "  the layer's own on title textures per frame: {:.1} subresource ranges taken to a copy layout and back at \
             a submission (uploads, the copy back, the capture, the present); at the title's barriers of depth \
             textures with a colour twin, {:.1} twins given what the depth texture holds (entering UNORDERED_ACCESS) \
             and {:.1} depth textures what the twin holds (leaving it), {:.1} not given (a range of a depth texture \
             with a stencil plane; must be 0)",
            c[BRACKETS],
            c[TWINS_IN],
            c[TWINS_OUT],
            c[TWINS_NOT],
        );
        {
            let moved = MOVED.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
            let other = MOVED_OTHER.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
            let mut sites: Vec<((&'static str, u32), [u64; 7])> = moved.into_iter().collect();
            sites.sort_by_key(|(_, n)| std::cmp::Reverse(n.iter().sum::<u64>()));
            let mut all = [0u64; 7];
            for (_, n) in &sites {
                for (a, n) in all.iter_mut().zip(n) {
                    *a += n;
                }
            }
            let per = |n: u64| n as f64 / frames;
            let row = |n: &[u64; 7]| {
                let n: Vec<String> = n.iter().map(|&n| format!("{:.1}", per(n))).collect();
                n.join(" / ")
            };
            let by_site: Vec<String> = sites
                .iter()
                .take(16)
                .map(|((file, line), n)| format!("{}:{line} {}", file.rsplit(['/', '\\']).next().unwrap_or(file), row(n)))
                .collect();
            let mut other: Vec<((u32, u32), u64)> = other.into_iter().collect();
            other.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
            let other: Vec<String> = other
                .iter()
                .take(8)
                .map(|((layout, wanted), n)| {
                    format!("layout {} for state {wanted:#x} {:.1}", super::layout_name(*layout), per(*n))
                })
                .collect();
            tracing::debug!(
                "  uses of title textures by the title's commands per frame (once a list and texture and kind of use), by \
                 what the title's barriers said of the texture (its last one in the same list left the whole texture \
                 in a layout that holds the use / in one that does not / named a range of it / none in the list yet, \
                 and the last one of the lists submitted before it left it in a layout that holds the use / in one \
                 that does not / named a range of it / no title barrier submitted before named it: a texture the \
                 title does not track, in the common layout): {} in all; by the use's place in the code: {}; those \
                 in a layout that does not hold the use (must be none): {}",
                row(&all),
                by_site.join("; "),
                if other.is_empty() { "none".to_owned() } else { other.join(", ") },
            );
        }
        let mut pairs: Vec<(Global, u64)> = pairs.into_iter().collect();
        pairs.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        let all = pairs.len();
        let top: Vec<String> =
            pairs.iter().take(10).map(|(g, n)| format!("{} {:.1}", g.text(), *n as f64 / frames)).collect();
        tracing::debug!(
            "  title barrier entries per frame by their values, the ten most frequent of {all}: {}",
            top.join(", ")
        );
        tracing::debug!(
            "  indirect executions of the title's own record per frame, by what orders the record: {:.1} unclamped \
             with the record in a UAV range bound earlier in its host list, {:.1} of them with a title barrier \
             ordering execute-indirect after the last such bind and {:.1} with none; {:.1} unclamped with the record \
             bound as a UAV nowhere earlier in its host list (written in another list or not by a shader: the dump's \
             scan places them); {:.1} clamped; {:.1} the first of their host list",
            c[INDIRECT_BOUND_ORDERED] + c[INDIRECT_BOUND_OPEN],
            c[INDIRECT_BOUND_ORDERED],
            c[INDIRECT_BOUND_OPEN],
            c[INDIRECT_ELSEWHERE],
            c[INDIRECT_CLAMPED],
            c[INDIRECT_FIRST],
        );
        tracing::debug!(
            "  commands per frame binding an unordered access view that a command which may store bound earlier in \
             the same host list, with no barrier call between: {:.1} indirect executions, {:.1} draws and dispatches \
             (views: textures by resource, buffers by title range, root views by address and set size, a table \
             entry's first view; views a program picks from the heap by index are not seen)",
            c[UNORDERED_INDIRECT],
            c[UNORDERED_OTHER],
        );
        tracing::debug!(
            "  host barrier calls per frame by site: {:.1} for the title's groups, {:.1} before, {:.1} between and \
             {:.1} after copies on the card, {:.1} before the dump's copies, {:.1} for pipeline syncs, {:.1} after a \
             clamp; {:.1} of these between \
             two draws of one target set in a host list (an upper bound on the render passes they end); pipeline \
             syncs seen: {:.1} 0x420, {:.1} 0x418",
            c[SITE_TITLE],
            c[SITE_COPY_BEFORE],
            c[SITE_COPY_BETWEEN],
            c[SITE_COPY_AFTER],
            c[SITE_DUMP],
            c[SITE_SYNC],
            c[SITE_CLAMP_AFTER],
            c[BETWEEN_DRAWS],
            c[SYNC_420],
            c[SYNC_418],
        );
        let ever = |a: &std::sync::atomic::AtomicU64| a.load(Relaxed);
        tracing::debug!(
            "  since the start: {} read-to-read barriers left out (LARP_DEEP_BARRIERS), {} repeated texture barriers \
             collapsed (LARP_COPY_BATCH_BARRIERS), {} repeating a pending batch left out \
             (LARP_COALESCE_REPEAT_BARRIERS), {} copies into depth twins left out (LARP_TWIN_LEDGER)",
            ever(&super::IDENTITY_READS_ELIDED),
            ever(&super::REPEATS_COLLAPSED),
            ever(&super::REPEATS_JOINED),
            ever(&crate::resource::TWIN_COPIES_LEFT_OUT),
        );
    }
}

// ---- sorted ray-tracing address ranges (`LARP_BARRIERS_SORTED_RT`) ----
//
// Adapted from larp-more-better v0.6.3 (GPL-3.0-or-later). A build batch
// asks, for each build, whether its result or scratch range meets one an
// earlier build of the batch wrote; a list of half-open `[start, end)` GPU
// ranges kept sorted by start and coalesced answers in O(log K) and grows
// without the node allocations of a tree.

/// True if any non-empty half-open range of `incoming` meets one of `sorted`
/// (sorted ascending by start and coalesced, as [`merge_sorted_ranges`]
/// keeps it). O(M log K).
pub(crate) fn ranges_overlap_sorted(sorted: &[(u64, u64)], incoming: &[(u64, u64)]) -> bool {
    let (Some(first), Some(last)) = (sorted.first(), sorted.last()) else { return false };
    let (min_start, max_end) = (first.0, last.1);
    incoming.iter().any(|&(s, e)| {
        if e <= s || e <= min_start || s >= max_end {
            return false;
        }
        // The last range starting before `e`: coalesced ranges end in the
        // order they start, so it is the only one that can reach past `s`.
        let i = sorted.partition_point(|&(start, _)| start < e);
        i > 0 && sorted[i - 1].1 > s
    })
}

/// Adds `incoming` to `dst`, keeping it sorted ascending by start and
/// coalesced (overlapping or touching ranges joined; empty ones dropped).
/// The batch form of [`insert_sorted_range`] (the build batch inserts one
/// range a build), and its reference in the tests.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn merge_sorted_ranges(dst: &mut Vec<(u64, u64)>, incoming: &[(u64, u64)]) {
    let before = dst.len();
    dst.extend(incoming.iter().copied().filter(|&(s, e)| s < e));
    if dst.len() == before || dst.len() <= 1 {
        return;
    }
    dst.sort_unstable_by_key(|&(s, _)| s);
    let mut write = 0usize;
    for read in 1..dst.len() {
        let (s, e) = dst[read];
        if s <= dst[write].1 {
            dst[write].1 = dst[write].1.max(e);
        } else {
            write += 1;
            dst[write] = (s, e);
        }
    }
    dst.truncate(write + 1);
}

/// Adds the one range `[s, e)` to sorted, coalesced `dst` in O(log K) plus a
/// move of the tail: the per-build insert of a batch.
pub(crate) fn insert_sorted_range(dst: &mut Vec<(u64, u64)>, s: u64, e: u64) {
    if e <= s {
        return;
    }
    // The first range ending at or after `s` (touching joins), and the first
    // starting after `e`: those between them join the new one.
    let lo = dst.partition_point(|&(_, end)| end < s);
    let hi = dst.partition_point(|&(start, _)| start <= e);
    if lo == hi {
        dst.insert(lo, (s, e));
        return;
    }
    let joined = (dst[lo].0.min(s), dst[hi - 1].1.max(e));
    dst[lo] = joined;
    dst.drain(lo + 1..hi);
}

/// The ranges written so far in a ray-tracing build batch: a sorted,
/// coalesced list ([`ranges_overlap_sorted`], `LARP_BARRIERS_SORTED_RT`,
/// on by default), or a tree of ranges by start (switch off).
pub(crate) enum RtRanges {
    Sorted(Vec<(u64, u64)>),
    Tree(std::collections::BTreeMap<u64, u64>),
}

impl Default for RtRanges {
    fn default() -> Self {
        Self::new(crate::perf_flags::barriers_sorted_rt())
    }
}

impl RtRanges {
    pub(crate) fn new(sorted: bool) -> Self {
        if sorted { Self::Sorted(Vec::new()) } else { Self::Tree(std::collections::BTreeMap::new()) }
    }

    /// Whether `[at, end)` meets a range added since the last clear.
    pub(crate) fn overlaps(&self, at: u64, end: u64) -> bool {
        match self {
            Self::Sorted(v) => ranges_overlap_sorted(v, &[(at, end)]),
            // Ranges added to the tree are disjoint (an overlap is a
            // dependency that clears it), so the last one starting before
            // `end` is the only one that can reach past `at`.
            Self::Tree(t) => t.range(..end).next_back().is_some_and(|(_, &last_end)| at < last_end),
        }
    }

    pub(crate) fn insert(&mut self, at: u64, end: u64) {
        match self {
            Self::Sorted(v) => insert_sorted_range(v, at, end),
            Self::Tree(t) => {
                t.insert(at, end);
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        match self {
            Self::Sorted(v) => v.clear(),
            Self::Tree(t) => t.clear(),
        }
    }
}

#[cfg(test)]
mod sorted_rt_range_tests {
    use super::*;

    #[test]
    fn merge_sorted_ranges_sorts_coalesces_and_drops_empty() {
        let mut merged = Vec::new();
        merge_sorted_ranges(&mut merged, &[(0x3000, 0x4000), (0x1000, 0x2000), (0x2000, 0x2800), (0x5000, 0x5000)]);
        assert_eq!(merged, [(0x1000, 0x2800), (0x3000, 0x4000)]);
        assert!(!ranges_overlap_sorted(&merged, &[(0x2800, 0x3000), (0x4000, 0x5000)]));
        assert!(ranges_overlap_sorted(&merged, &[(0x27ff, 0x3000)]));
        assert!(ranges_overlap_sorted(&merged, &[(0x0, 0x1001)]));
        assert!(ranges_overlap_sorted(&merged, &[(0x3500, 0x3600)]));
        assert!(!ranges_overlap_sorted(&merged, &[(0x3500, 0x3500)]), "an empty range meets nothing");
        merge_sorted_ranges(&mut merged, &[(0x2800, 0x3000)]);
        assert_eq!(merged, [(0x1000, 0x4000)]);
        assert!(!ranges_overlap_sorted(&[], &[(0, u64::MAX)]));
    }

    #[test]
    fn insert_sorted_range_matches_merge_and_a_brute_force_overlap() {
        // A small deterministic generator: no extra dependency.
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for _ in 0..200 {
            let mut inserted = Vec::new();
            let mut merged = Vec::new();
            let mut all: Vec<(u64, u64)> = Vec::new();
            for _ in 0..24 {
                let s = next(64) * 16;
                let e = s + next(8) * 16;
                insert_sorted_range(&mut inserted, s, e);
                merge_sorted_ranges(&mut merged, &[(s, e)]);
                all.push((s, e));
                assert_eq!(inserted, merged);
                assert!(inserted.windows(2).all(|w| w[0].1 < w[1].0), "sorted, coalesced: {inserted:?}");
                let qs = next(64) * 16;
                let qe = qs + next(16) * 16 + 8;
                let brute = all.iter().any(|&(s, e)| s < e && qs < e && s < qe);
                assert_eq!(ranges_overlap_sorted(&inserted, &[(qs, qe)]), brute, "{qs:#x}..{qe:#x} in {inserted:?}");
            }
        }
    }

    #[test]
    fn rt_ranges_answer_alike_sorted_or_tree_for_disjoint_inserts() {
        for sorted in [true, false] {
            let mut r = RtRanges::new(sorted);
            assert!(!r.overlaps(0, u64::MAX));
            r.insert(0x1000, 0x2000);
            r.insert(0x4000, 0x4100);
            assert!(r.overlaps(0x1fff, 0x3000));
            assert!(!r.overlaps(0x2000, 0x4000), "half-open: touching is not meeting");
            assert!(r.overlaps(0x0, 0x1001));
            assert!(r.overlaps(0x40ff, 0x5000));
            assert!(!r.overlaps(0x4100, 0x5000));
            r.clear();
            assert!(!r.overlaps(0x1000, 0x2000));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transition(mip: u32, slice: u32) -> Texture {
        Texture {
            sync: [SYNC_COMPUTE_SHADING; 2],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
            layout: [20, 21],
            resource: std::ptr::null_mut(),
            sub: [mip, 1, slice, 1, 0, 1],
            flags: 0,
        }
    }

    #[test]
    #[ignore = "CPU microbenchmark, run with optimized larp-gpu and --nocapture"]
    fn benchmark_barrier_recording() {
        use std::hint::black_box;
        let input: [_; 8] = std::array::from_fn(|i| transition(i as u32, 0));
        let mut pending = Batch::default();
        for count in [1, 2, 8] {
            let mut samples = [0.; 7];
            for sample in &mut samples {
                let start = std::time::Instant::now();
                for _ in 0..100_000 {
                    for item in black_box(&input[..count]) {
                        assert!(pending.try_merge(&[], std::slice::from_ref(item)));
                    }
                    record_ordered(&pending.globals, &pending.textures, pending.prefix, |groups| {
                        black_box(groups);
                    });
                    pending.clear();
                }
                *sample = start.elapsed().as_secs_f64() * 1e9 / 100_000.;
            }
            samples.sort_by(f64::total_cmp);
            eprintln!("{count} adjacent transitions, merge + group preparation: {:.1} ns/batch", samples[3]);
        }
    }

    fn folded(batches: &[Batch], enabled: bool) -> Vec<Batch> {
        let mut out = Vec::new();
        coalesce_batches(batches, enabled, |batch| out.push(batch.clone()));
        out
    }

    #[test]
    fn clearing_a_pending_batch_reuses_storage_without_replaying_stale_barriers() {
        let mut batch = Batch::new(&[FULL], &[transition(0, 0)]);
        let capacity = (batch.globals.capacity(), batch.textures.capacity());
        batch.clear();
        assert!(batch.is_empty());
        assert_eq!((batch.globals.capacity(), batch.textures.capacity()), capacity);
        assert!(batch.try_merge(&[], &[transition(1, 0)]));
        assert!(batch.globals.is_empty());
        assert_eq!(batch.textures.len(), 1);
        assert_eq!(batch.textures[0].sub, transition(1, 0).sub);
        batch.globals.reserve(MOST_RECORDS as usize + 1);
        batch.textures.reserve(MOST_RECORDS as usize + 1);
        batch.clear();
        assert_eq!((batch.globals.capacity(), batch.textures.capacity()), (2, 2));
    }

    #[test]
    fn transition_runs_join_only_complete_mip_and_slice_rectangles() {
        let input = [transition(1, 2), transition(2, 2), transition(1, 3), transition(2, 3), transition(1, 4)];
        let mut scratch = Vec::new();
        let runs = transition_runs(&input, &mut scratch);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].sub, [1, 2, 2, 2, 0, 1]);
        assert_eq!(runs[1].sub, input[4].sub);
        for sub in 0..60 {
            let count = |entries: &[Texture]| entries.iter().filter(|t| subresource_in_range([6, 5, 2], t.sub, sub)).count();
            assert_eq!(count(runs), count(&input));
        }
        let slices = [transition(2, 3), transition(2, 4), transition(2, 5)];
        assert_eq!(transition_runs(&slices, &mut scratch)[0].sub, [2, 1, 3, 3, 0, 1]);
    }

    #[test]
    fn short_batches_stay_inline_and_large_runs_reuse_their_storage() {
        let mut batch = Batch::new(&[FULL], &[transition(0, 0)]);
        assert!(!batch.globals.spilled() && !batch.textures.spilled());
        batch.clear();
        assert!(batch.try_merge(&[], &[transition(1, 0), transition(2, 0)]));
        assert!(!batch.textures.spilled());
        let input: Vec<_> = (0..128).flat_map(|s| [transition(0, s * 2), transition(1, s * 2)]).collect();
        let mut scratch = Vec::new();
        assert_eq!(transition_runs(&input, &mut scratch).len(), 128);
        let allocation = scratch.as_ptr();
        for _ in 0..10 {
            let runs = transition_runs(&input, &mut scratch);
            assert_eq!(runs.as_ptr(), allocation);
            assert_eq!(runs[127].sub, [0, 2, 254, 1, 0, 1]);
        }
    }

    #[test]
    fn cached_texture_checks_never_hide_a_new_boundary() {
        let mut batch = Batch::default();
        let fence = Texture { flags: BARRIER_FLAG_DISCARD, ..transition(3, 0) };
        for _ in 0..3 {
            batch.clear();
            for mip in 0..3 {
                assert!(batch.try_merge(&[], &[transition(mip, 0)]));
            }
            assert!(batch.textures_checked);
            assert!(!batch.try_merge(&[], &[fence]));
            assert_eq!(batch.textures.len(), 3);
            batch.clear();
            assert!(batch.try_merge(&[], &[fence]));
            assert!(!batch.try_merge(&[], &[transition(4, 0)]));
            assert!(!batch.try_merge(&[FULL], &[]));
        }
    }

    #[test]
    fn transition_runs_never_bridge_gaps_scopes_or_ambiguous_ranges() {
        let first = transition(0, 0);
        let next = transition(1, 0);
        for other in [
            first, transition(2, 0), transition(1, 1),
            Texture { layout: [20, 22], ..next },
            Texture { access: [ACCESS_COMMON; 2], ..next },
            Texture { sync: [SYNC_ALL; 2], ..next },
            Texture { resource: std::ptr::dangling_mut(), ..next },
            Texture { flags: BARRIER_FLAG_DISCARD, ..next },
            Texture { sub: WHOLE, ..next },
            Texture { sub: [1, 0, 0, 0, 0, 0], ..next },
            Texture { sub: [1, 1, 0, 1, 1, 1], ..next },
            Texture { sub: [1, u32::MAX, 0, 1, 0, 1], ..next },
        ] {
            let input = [first, other];
            let mut scratch = Vec::new();
            let unchanged = transition_runs(&input, &mut scratch);
            assert_eq!(unchanged.as_ptr(), input.as_ptr());
        }
        let split = [first, next].map(|t| Texture { sync: [SYNC_COMPUTE_SHADING, SYNC_SPLIT], ..t });
        assert_eq!(transition_runs(&split, &mut Vec::new()).len(), 2);
    }

    #[test]
    fn consecutive_batches_split_at_any_overlapping_transition_and_keep_order() {
        let first = transition(0, 0);
        let other = Texture { resource: std::ptr::dangling_mut(), ..first };
        let chained = Texture { layout: [21, 22], ..first };
        let input = [
            Batch::new(&[], &[first]), Batch::default(), Batch::new(&[], &[transition(1, 0), other]),
            Batch::new(&[], &[chained]), Batch::new(&[], &[transition(0, 1)]),
        ];
        assert_eq!(folded(&input, false).len(), 4);
        let out = folded(&input, true);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].textures.len(), 3);
        assert_eq!(out[0].textures[2].resource, other.resource);
        assert_eq!(out[1].textures.len(), 2);
        assert_eq!(out[1].textures[0].layout, chained.layout);
        let range = [2, 3, 1, 2, 0, 1];
        for sub in [WHOLE, [0; 6], [4, 2, 2, 2, 0, 1], [7, 1, 5, 0, 0, 1]] {
            assert!(subresources_overlap(range, sub));
            assert!(subresources_overlap(sub, range));
        }
        for sub in [[5, 1, 1, 2, 0, 1], [2, 3, 3, 1, 0, 1], [2, 3, 1, 2, 1, 1]] {
            assert!(!subresources_overlap(range, sub));
        }
        assert!(!subresources_overlap([0; 6], [1, 0, 0, 0, 0, 0]));
        assert!(subresources_overlap([0; 6], [u32::MAX, 0, 0, 1, 0, 1]));
    }

    #[test]
    fn coalescing_deduplicates_globals_without_subsuming_common() {
        let common = Global { sync: [SYNC_COMPUTE_SHADING; 2], access: [ACCESS_COMMON; 2] };
        let specific = Global { sync: [SYNC_ALL_SHADING; 2], access: [ACCESS_SHADER_RESOURCE; 2] };
        for order in [[common, specific], [specific, common]] {
            let mut pending = Batch::default();
            for g in [order[0], order[1], order[0]] {
                assert!(pending.try_merge(&[g], &[]));
            }
            assert_eq!(pending.globals.as_slice(), order);
        }
        let full = Batch::new(&[FULL], &[]);
        let out = folded(&[full.clone(), full], true);
        assert_eq!(out.len(), 1);
        assert!(out[0].full());
    }

    #[test]
    fn split_discard_and_explicit_ordering_boundaries_survive_coalescing() {
        let a = transition(0, 0);
        let b = transition(1, 0);
        let plain = Batch::new(&[], &[a]);
        let global = Global { sync: [SYNC_COMPUTE_SHADING; 2], access: [ACCESS_UNORDERED_ACCESS; 2] };
        let split = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_SPLIT], ..global };
        for fence in [
            Batch::new(&[FULL], &[]), Batch::new(&[split], &[]),
            Batch::new(&[], &[Texture { sync: split.sync, ..b }]),
            Batch::new(&[], &[Texture { flags: BARRIER_FLAG_DISCARD, ..b }]),
            Batch::new(&[], &[Texture { layout: [LAYOUT_UNDEFINED, 21], ..b }]),
            Batch::new(&[], &[Texture { access: [ACCESS_NO_ACCESS, ACCESS_SHADER_RESOURCE], ..b }]),
        ] {
            assert_eq!(folded(&[plain.clone(), fence, plain.clone()], true).len(), 3);
        }
        // A UAV write scope can conflict with the transition to a shader read.
        let mut pending = plain;
        assert!(!pending.try_merge(&[global], &[b]));
        assert!(pending.globals.is_empty());
        assert_eq!(pending.textures.len(), 1);
        pending.clear();
        assert!(pending.try_merge(&[global], &[b]));
    }

    #[test]
    fn discard_zero_mode_defaults_to_auto_and_parses_overrides() {
        for raw in [Some("0"), Some("off"), Some("FALSE"), Some(" no ")] {
            assert_eq!(parse_discard_zero_mode(raw), DiscardZeroMode::Off, "{raw:?}");
        }
        for raw in [None, Some(""), Some("unknown")] {
            assert_eq!(parse_discard_zero_mode(raw), DiscardZeroMode::Auto, "{raw:?}");
        }
        for raw in ["auto", " AUTO ", "1", "on", "true", "yes"] {
            assert_eq!(parse_discard_zero_mode(Some(raw)), DiscardZeroMode::Auto, "{raw:?}");
        }
        assert_eq!(parse_discard_zero_mode(Some("pooled")), DiscardZeroMode::Pooled);
        assert_eq!(parse_discard_zero_mode(Some("All")), DiscardZeroMode::All);
        // Auto and pooled zero only shared alias-pool memory; the pool is
        // asked only where it decides.
        for mode in [DiscardZeroMode::Auto, DiscardZeroMode::Pooled] {
            assert!(should_zero_on_discard(mode, || true));
            assert!(!should_zero_on_discard(mode, || false));
        }
        assert!(should_zero_on_discard(DiscardZeroMode::All, || unreachable!()));
        assert!(!should_zero_on_discard(DiscardZeroMode::Off, || unreachable!()));
    }

    #[test]
    fn discard_zero_takes_only_undefined_discards_into_shader_use() {
        let into = |to: u32, flags: u32| Texture { layout: [LAYOUT_UNDEFINED, to], flags, ..transition(0, 0) };
        // Shader reads (and unordered access, which may read unwritten texels).
        for to in [LAYOUT_SHADER_RESOURCE, LAYOUT_GENERIC_READ, LAYOUT_COMMON, 21, 27] {
            assert!(discards_into_shader_use(&into(to, BARRIER_FLAG_DISCARD), written_layout(to)), "{to}");
        }
        for to in [LAYOUT_UNORDERED_ACCESS, 20, 26] {
            assert!(discards_into_shader_use(&into(to, BARRIER_FLAG_DISCARD), true), "{to}");
        }
        // Draws, clears, copies and resolves write what they take: no zeros.
        for to in [LAYOUT_RENDER_TARGET, LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_COPY_DEST, LAYOUT_RESOLVE_DEST, 23, 29] {
            assert!(!discards_into_shader_use(&into(to, BARRIER_FLAG_DISCARD), written_layout(to)), "{to}");
        }
        // No discard, not out of UNDEFINED, or into UNDEFINED: kept as stated.
        assert!(!discards_into_shader_use(&into(LAYOUT_SHADER_RESOURCE, 0), false));
        let from_read = Texture { layout: [LAYOUT_SHADER_RESOURCE, LAYOUT_SHADER_RESOURCE], flags: BARRIER_FLAG_DISCARD, ..transition(0, 0) };
        assert!(!discards_into_shader_use(&from_read, false));
        assert!(!discards_into_shader_use(&into(LAYOUT_UNDEFINED, BARRIER_FLAG_DISCARD), false));
    }

    #[test]
    fn zero_boxes_cover_every_texel_once_within_the_zero_buffer() {
        // (height, depth, pitch): a 4K HDR target, a small volume, a tall
        // slice past the buffer, one row.
        for (height, depth, pitch) in [(2160, 1, 3840 * 8), (64, 32, 256), (8192, 2, 16384 * 16), (1, 1, 256)] {
            let mut covered = vec![0u32; (height * depth) as usize];
            for [y, z, h, d] in zero_boxes(height, depth, pitch) {
                assert!(h >= 1 && d >= 1 && y + h <= height && z + d <= depth);
                assert!(u64::from(h) * u64::from(d) * u64::from(pitch) <= ZERO_TEXELS);
                for zz in z..z + d {
                    for yy in y..y + h {
                        covered[(zz * height + yy) as usize] += 1;
                    }
                }
            }
            assert!(covered.iter().all(|&n| n == 1), "{height}x{depth}x{pitch}");
        }
    }

    #[test]
    fn mixed_groups_keep_native_order_masks_and_transition_run_boundaries() {
        let a = transition(0, 0);
        let b = transition(1, 0);
        let g = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_PIXEL_SHADING], access: [ACCESS_SHADER_RESOURCE; 2] };
        let mut pending = Batch::new(&[], &[a]);
        assert!(!pending.try_merge_mixed(&[g], &[], false));
        assert!(pending.try_merge_mixed(&[g], &[], true));
        assert!(pending.try_merge_mixed(&[g], &[], true));
        assert_eq!(pending.globals.as_slice(), [g]);
        assert_eq!(pending.prefix, 1);
        record_ordered(&pending.globals, &pending.textures, pending.prefix, |groups| {
            assert_eq!(groups.len(), 2);
            assert_eq!(groups[0].Type, D3D12_BARRIER_TYPE_TEXTURE);
            assert_eq!(groups[1].Type, D3D12_BARRIER_TYPE_GLOBAL);
        });

        pending.clear();
        assert_eq!(pending.prefix, 0);
        assert!(pending.try_merge_mixed(&[], &[a], true));
        assert!(pending.try_merge_mixed(&[g], &[b], true));
        assert!(!pending.try_merge_mixed(&[g], &[], true), "cannot fold across a second transition");
        record_ordered(&pending.globals, &pending.textures, pending.prefix, |groups| {
            assert_eq!(groups.len(), 3);
            assert!(groups.iter().all(|group| group.NumBarriers == 1));
            assert_eq!(groups[1].Type, D3D12_BARRIER_TYPE_GLOBAL);
            // SAFETY: record_ordered borrows these native-layout arrays for the callback.
            assert_eq!(unsafe { *groups[1].Anonymous.pGlobalBarriers.cast::<Global>() }, g);
            for (group, expected) in [(&groups[0], a), (&groups[2], b)] {
                assert_eq!(group.Type, D3D12_BARRIER_TYPE_TEXTURE);
                // SAFETY: each texture group has exactly one live Texture.
                let entry = unsafe { *group.Anonymous.pTextureBarriers.cast::<Texture>() };
                assert_eq!((entry.sync, entry.access, entry.layout, entry.sub),
                    (expected.sync, expected.access, expected.layout, expected.sub));
            }
        });
        let read_first = Texture { access: [ACCESS_SHADER_RESOURCE, ACCESS_UNORDERED_ACCESS], layout: [21, 20], ..a };
        let mut reverse = Batch::new(&[g], &[]);
        assert!(reverse.try_merge_mixed(&[], &[read_first], true));
        record_ordered(&reverse.globals, &reverse.textures, reverse.prefix, |groups| {
            assert_eq!(groups.len(), 2);
            assert_eq!(groups[0].Type, D3D12_BARRIER_TYPE_GLOBAL);
            assert_eq!(groups[1].Type, D3D12_BARRIER_TYPE_TEXTURE);
        });
        assert!(!reverse.try_merge_mixed(&[g], &[], true));
        let input = [Batch::new(&[], &[a]), Batch::new(&[g], &[])];
        assert_eq!(folded(&input, true).len(), if mixed_barriers_enabled() { 1 } else { 2 });
        assert_eq!(folded(&input, false).len(), 2);
    }

    #[test]
    fn mixed_groups_reject_raw_war_waw_and_unknown_access_in_texture_first_and_preserve_g_then_t() {
        let read = ACCESS_SHADER_RESOURCE;
        let write = ACCESS_UNORDERED_ACCESS;
        for first in [read, write, ACCESS_COMMON, ACCESS_NO_ACCESS, 0x4000_0000] {
            for second in [read, write, ACCESS_COMMON, ACCESS_NO_ACCESS, 0x4000_0000] {
                let mut t = transition(0, 0);
                let mut g = Global { sync: [SYNC_COMPUTE_SHADING; 2], access: [read; 2] };
                t.access[1] = first;
                g.access[0] = second;
                let mut pending = Batch::new(&[], &[t]);
                let merged = pending.try_merge_mixed(&[g], &[], true);
                assert_eq!(merged, first == read && second == read, "T->G {first:x} {second:x}");
                if !merged {
                    assert_eq!(pending.prefix, 0);
                    assert!(pending.globals.is_empty());
                    assert!(!pending.textures.is_empty());
                }
            }
        }
        // Baseline G-then-T (e.g. UAV flush followed by RT->SRV transition)
        // must keep coalescing both when mixed=false (A/B parity) and mixed=true.
        for mixed in [false, true] {
            let g = Global { sync: [SYNC_COMPUTE_SHADING; 2], access: [write, read] };
            let mut t = transition(0, 0);
            t.access = [write, read];
            let mut pending = Batch::new(&[g], &[]);
            assert!(pending.try_merge_mixed(&[], &[t], mixed), "G->T parity mixed={mixed}");
            assert_eq!(pending.prefix, 0);
        }
    }

    #[test]
    fn mixed_groups_respect_splits_discard_full_and_overlapping_layouts() {
        let a = transition(0, 0);
        let g = Global { sync: [SYNC_COMPUTE_SHADING; 2], access: [ACCESS_CONSTANT_BUFFER; 2] };
        for side in 0..2 {
            let mut split = g;
            split.sync[side] = SYNC_SPLIT;
            let mut no_access = g;
            no_access.access[side] = ACCESS_NO_ACCESS;
            for fence in [FULL, split, no_access] {
                assert!(!Batch::new(&[], &[a]).try_merge_mixed(&[fence], &[], true));
                assert!(!Batch::new(&[fence], &[]).try_merge_mixed(&[], &[a], true));
            }
            let mut undefined = a;
            undefined.layout[side] = LAYOUT_UNDEFINED;
            let mut inactive = a;
            inactive.access[side] = ACCESS_NO_ACCESS;
            for fence in [undefined, inactive, Texture { sync: split.sync, ..a }, Texture { flags: BARRIER_FLAG_DISCARD, ..a }] {
                assert!(!Batch::new(&[], &[fence]).try_merge_mixed(&[g], &[], true));
                assert!(!Batch::new(&[g], &[]).try_merge_mixed(&[], &[fence], true));
            }
        }
        let mut pending = Batch::new(&[], &[a]);
        for sub in [a.sub, WHOLE, [0, 2, 0, 1, 0, 1]] {
            assert!(!pending.try_merge_mixed(&[g], &[Texture { sub, layout: [21, 20], ..a }], true));
            assert!(pending.globals.is_empty() && pending.prefix == 0);
        }
        assert!(pending.try_merge_mixed(&[g], &[], true));
        assert!(!pending.try_merge_mixed(&[], &[a], true));
    }

    #[test]
    fn coalesced_ranges_match_every_finalized_direct_and_compute_statement() {
        for compute in [false, true] {
            let mut read = Read::default();
            for mip in [1, 2] {
                let t = transition(mip, 1);
                let title = TextureRecord {
                    sync: [SYNC_PIXEL_SHADING; 2], access: t.access, layout: t.layout, resource: 1,
                    sub: t.sub, flags: 0, _pad: 0,
                };
                read.push_texture(0, t.resource, &title, false);
            }
            read.prepare_for_list(compute);
            let input: Vec<_> = read.textures.iter().map(|t| Batch::new(&[], std::slice::from_ref(t))).collect();
            let out = folded(&input, true);
            assert_eq!(out.len(), 1);
            let mut scratch = Vec::new();
            let runs = transition_runs(&out[0].textures, &mut scratch);
            assert_eq!(runs.len(), 1);
            assert_eq!(runs[0].layout, if compute { [26, 27] } else { [20, 21] });
            assert_eq!(runs[0].sync, if compute { [SYNC_COMPUTE_SHADING; 2] } else { [SYNC_PIXEL_SHADING; 2] });
            assert_eq!(runs[0].sub, [1, 2, 1, 1, 0, 1]);
            for sub in 0..8 {
                let published = read.statements().map(|(_, t, _)| (t.sub, t.layout[1]));
                let emitted = runs.iter().map(|t| (t.sub, t.layout[1]));
                assert_eq!(
                    resolve_subresource_layout([4, 2, 1], LAYOUT_COMMON, published, sub),
                    resolve_subresource_layout([4, 2, 1], LAYOUT_COMMON, emitted, sub),
                );
            }
        }
    }

    #[test]
    fn other_queue_cannot_reach_names_only_the_layouts_of_one_queue_type() {
        // From a direct list: the compute queue cannot use targets, depth
        // writes, resolves, the shading rate or the direct queue's own.
        for layout in [2, 4, 9, 10, 11, 18, 19, 20, 21, 22, 23] {
            assert!(other_queue_cannot_reach(layout, false), "{layout}");
            // Each is one the compute sanitizer has no layout for (it takes
            // it to COMMON or to the compute queue's own).
            assert_ne!(compute_layout(layout), layout, "{layout}");
        }
        // The compute queue reaches the generic and its own layouts: the
        // bracket of a texture in one of them still orders the queues.
        for layout in [0, 1, 3, 6, 7, 8, 24, 25, 26, 27, 28, 29, LAYOUT_UNDEFINED] {
            assert!(!other_queue_cannot_reach(layout, false), "{layout}");
        }
        // Conservative: a depth read and the video and display layouts are not said.
        for layout in [5, 12, 13, 14, 15, 16, 17, 31] {
            assert!(!other_queue_cannot_reach(layout, false), "{layout}");
        }
        // From a compute list: the direct queue reaches everything but the
        // compute queue's own layouts.
        for layout in 0..=31 {
            assert_eq!(other_queue_cannot_reach(layout, true), (24..=29).contains(&layout), "{layout}");
        }
        assert!(!other_queue_cannot_reach(LAYOUT_UNDEFINED, true));
    }

    #[test]
    fn copyback_policy_is_local_to_the_recording_and_restored_on_unwind() {
        assert!(COPYBACK.with_borrow(Option::is_none));
        let outer = copyback_scope(false, || {
            COPYBACK.with_borrow_mut(|c| c.as_mut().unwrap().unreached.push(11));
            assert!(std::panic::catch_unwind(|| copyback_scope(true, || panic!("cancelled"))).is_err());
            assert!(copyback_scope(true, || {}).is_empty());
        });
        assert_eq!(outer, [11]);
        assert!(COPYBACK.with_borrow(Option::is_none));
    }

    #[test]
    fn copyback_brackets_only_the_read_flat_index_in_queue_specific_layouts() {
        let resource = std::ptr::without_provenance_mut(1);
        for layout in [18, 19, 22, 24, 25, 28] {
            assert!(bracket_range(resource, FIRST, layout, ACCESS_COPY_SOURCE).is_none());
        }
        for layout in [26, 27, 29] {
            let pair = bracket_range(resource, FIRST, layout, ACCESS_COPY_SOURCE).unwrap();
            let [to, back] = pair.map(|t| sanitize_compute_texture(&t));
            assert_eq!((to.sub, back.sub), (FIRST, FIRST));
            assert_eq!(to.layout, [layout, LAYOUT_COPY_SOURCE]);
            assert_eq!(back.layout, [LAYOUT_COPY_SOURCE, layout]);
        }
    }

    #[test]
    fn first_subresource_range_names_one_flat_index() {
        // A flat index (NumMipLevels 0) of subresource 0, inside every shape
        // and covering nothing else.
        for shape in [[1, 1, 1], [12, 1, 1], [1, 6, 1], [10, 4, 2]] {
            let total = shape[0] * shape[1] * shape[2];
            assert!(subresource_in_range(shape, FIRST, 0));
            for sub in 1..total {
                assert!(!subresource_in_range(shape, FIRST, sub), "{shape:?} {sub}");
            }
        }
        assert!(subresources_overlap(FIRST, WHOLE));
        assert!(!subresources_overlap(FIRST, [1, 0, 0, 0, 0, 0]));
    }

    #[test]
    fn only_discard_or_undefined_layout_invalidates_twin_contents_at_a_barrier() {
        let barrier = Texture {
            sync: [SYNC_ALL; 2],
            access: [ACCESS_COMMON; 2],
            layout: [LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_GENERIC_READ],
            resource: std::ptr::null_mut(),
            sub: WHOLE,
            flags: 0,
        };
        assert!(!barrier.discards_contents());
        assert!(Texture { flags: BARRIER_FLAG_DISCARD, ..barrier }.discards_contents());
        assert!(Texture { layout: [LAYOUT_UNDEFINED, LAYOUT_COMMON], ..barrier }.discards_contents());
        assert!(Texture { layout: [LAYOUT_COMMON, LAYOUT_UNDEFINED], ..barrier }.discards_contents());
    }

    #[test]
    fn twin_scoping_only_accepts_unambiguous_shader_uav_waits() {
        let mut r = TextureRecord {
            sync: [SYNC_COMPUTE_SHADING, SYNC_PIXEL_SHADING],
            access: [ACCESS_UNORDERED_ACCESS; 2],
            layout: [LAYOUT_UNORDERED_ACCESS; 2],
            resource: 1, sub: WHOLE, flags: 0, _pad: 0,
        };
        assert!(pure_twin_wait(&r));
        for side in 0..2 {
            let sync = r.sync[side];
            for other in [SYNC_ALL, SYNC_SPLIT, SYNC_NONE, SYNC_COMPUTE_SHADING | SYNC_COPY] {
                r.sync[side] = other;
                assert!(!pure_twin_wait(&r));
            }
            r.sync[side] = sync;
            r.access[side] = ACCESS_COMMON;
            assert!(!pure_twin_wait(&r));
            r.access[side] = ACCESS_UNORDERED_ACCESS;
            r.layout[side] = LAYOUT_COMMON;
            assert!(!pure_twin_wait(&r));
            r.layout[side] = LAYOUT_UNORDERED_ACCESS;
        }
        r.flags = BARRIER_FLAG_DISCARD;
        assert!(!pure_twin_wait(&r));
    }

    fn depth_exit(resource: usize, layout: [u32; 2]) -> Texture {
        Texture {
            sync: [SYNC_ALL | SYNC_COPY, SYNC_DEPTH_STENCIL],
            access: [ACCESS_COMMON, ACCESS_DEPTH_STENCIL_WRITE],
            layout,
            resource: std::ptr::without_provenance_mut(resource),
            sub: WHOLE,
            flags: 0,
        }
    }

    #[test]
    fn plane_pass_exit_entry_takes_the_one_whole_barrier_from_common() {
        let depth = std::ptr::without_provenance_mut(0x10);
        let textures = [
            depth_exit(0x20, [LAYOUT_COMMON, LAYOUT_SHADER_RESOURCE]),
            depth_exit(0x10, [LAYOUT_COMMON, LAYOUT_DEPTH_STENCIL_WRITE]),
            depth_exit(0x30, [LAYOUT_RENDER_TARGET, LAYOUT_SHADER_RESOURCE]),
        ];
        assert_eq!(plane_pass_exit_entry(&textures, depth), Some(1));
        // Every layout the title may take the texture to from UNORDERED_ACCESS.
        for to in [LAYOUT_DEPTH_STENCIL_READ, LAYOUT_GENERIC_READ, LAYOUT_COPY_SOURCE, LAYOUT_COMMON, 18, 20] {
            assert_eq!(plane_pass_exit_entry(&[depth_exit(0x10, [LAYOUT_COMMON, to])], depth), Some(0), "{to}");
        }
        // Not named: the pass ends in the common layout.
        assert_eq!(plane_pass_exit_entry(&textures[..1], depth), None);
        assert_eq!(plane_pass_exit_entry(&[], depth), None);
    }

    #[test]
    fn plane_pass_exit_entry_refuses_what_the_pass_cannot_end_into() {
        let depth = std::ptr::without_provenance_mut(0x10);
        let exit = depth_exit(0x10, [LAYOUT_COMMON, LAYOUT_DEPTH_STENCIL_WRITE]);
        // Two barriers of the texture in the call (a chain, or planes apart).
        assert_eq!(plane_pass_exit_entry(&[exit, exit], depth), None);
        assert_eq!(plane_pass_exit_entry(&[exit, Texture { sub: [0, 1, 0, 1, 1, 1], ..exit }], depth), None);
        // A range: the pass's layout would not hold for the rest.
        assert_eq!(plane_pass_exit_entry(&[Texture { sub: [0, 1, 0, 1, 0, 1], ..exit }], depth), None);
        assert_eq!(plane_pass_exit_entry(&[Texture { sub: FIRST, ..exit }], depth), None);
        // Not from the common layout (not where the pass's barriers start).
        assert_eq!(
            plane_pass_exit_entry(&[depth_exit(0x10, [LAYOUT_UNORDERED_ACCESS, LAYOUT_DEPTH_STENCIL_WRITE])], depth),
            None
        );
        // Contents not kept, or a layout with none.
        assert_eq!(plane_pass_exit_entry(&[Texture { flags: BARRIER_FLAG_DISCARD, ..exit }], depth), None);
        assert_eq!(plane_pass_exit_entry(&[depth_exit(0x10, [LAYOUT_COMMON, LAYOUT_UNDEFINED])], depth), None);
        // Half of a split barrier: its other half states the title's layouts.
        assert_eq!(plane_pass_exit_entry(&[Texture { sync: [SYNC_SPLIT, SYNC_SPLIT], ..exit }], depth), None);
        assert_eq!(plane_pass_exit_entry(&[Texture { sync: [SYNC_ALL, SYNC_SPLIT], ..exit }], depth), None);
    }

    #[test]
    fn fold_plane_pass_exit_starts_where_the_pass_ends_and_keeps_the_title_after() {
        let mut t = depth_exit(0x10, [LAYOUT_COMMON, LAYOUT_DIRECT_GENERIC_READ]);
        t.access[1] = ACCESS_SHADER_RESOURCE;
        t.sync[1] = SYNC_PIXEL_SHADING;
        let after = (t.sync[1], t.access[1], t.layout[1], t.sub, t.flags, t.resource);
        fold_plane_pass_exit(&mut t);
        // The before side of the pass's own exit barrier (`depth_written`).
        assert_eq!(t.sync[0], SYNC_DEPTH_STENCIL);
        assert_eq!(t.access[0], ACCESS_DEPTH_STENCIL_WRITE);
        assert_eq!(t.layout[0], LAYOUT_DEPTH_STENCIL_WRITE);
        assert_eq!((t.sync[1], t.access[1], t.layout[1], t.sub, t.flags, t.resource), after);
        // It no longer qualifies: a second pass in the call would not end into it.
        assert_eq!(plane_pass_exit_entry(&[t], t.resource), None);
    }

    #[test]
    fn twin_barrier_actions_gates_global_and_discard() {
        // Non-UAV transitions on a depth texture never touch its colour twin.
        assert_eq!(twin_barrier_actions(LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_SHADER_RESOURCE, 0), (false, None));
        assert_eq!(twin_barrier_actions(LAYOUT_SHADER_RESOURCE, LAYOUT_DEPTH_STENCIL_WRITE, 0), (false, None));
        assert_eq!(twin_barrier_actions(LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_DEPTH_STENCIL_READ, 0), (false, None));

        // Entering UNORDERED_ACCESS: global barrier + twin_in unless discarded or UNDEFINED.
        assert_eq!(twin_barrier_actions(LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_UNORDERED_ACCESS, 0), (true, Some(true)));
        assert_eq!(
            twin_barrier_actions(LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_UNORDERED_ACCESS, BARRIER_FLAG_DISCARD),
            (true, None)
        );
        assert_eq!(twin_barrier_actions(LAYOUT_UNDEFINED, LAYOUT_UNORDERED_ACCESS, 0), (true, None));

        // Leaving UNORDERED_ACCESS: global barrier + twin_out unless discarded or UNDEFINED.
        assert_eq!(twin_barrier_actions(LAYOUT_UNORDERED_ACCESS, LAYOUT_DEPTH_STENCIL_WRITE, 0), (true, Some(false)));
        assert_eq!(
            twin_barrier_actions(LAYOUT_UNORDERED_ACCESS, LAYOUT_DEPTH_STENCIL_WRITE, BARRIER_FLAG_DISCARD),
            (true, None)
        );
        assert_eq!(twin_barrier_actions(LAYOUT_UNORDERED_ACCESS, LAYOUT_UNDEFINED, 0), (true, None));

        // UAV -> UAV keeps global barrier without redundant copy; queue-specific
        // UAV layouts (20 = direct, 26 = compute) mirror generic UNORDERED_ACCESS.
        assert_eq!(twin_barrier_actions(LAYOUT_UNORDERED_ACCESS, LAYOUT_UNORDERED_ACCESS, 0), (true, None));
        for uav in [20, 26] {
            assert_eq!(twin_barrier_actions(LAYOUT_DEPTH_STENCIL_WRITE, uav, 0), (true, Some(true)));
            assert_eq!(twin_barrier_actions(LAYOUT_DEPTH_STENCIL_WRITE, uav, BARRIER_FLAG_DISCARD), (true, None));
            assert_eq!(twin_barrier_actions(LAYOUT_UNDEFINED, uav, 0), (true, None));
            assert_eq!(twin_barrier_actions(uav, LAYOUT_SHADER_RESOURCE, 0), (true, Some(false)));
            assert_eq!(twin_barrier_actions(uav, LAYOUT_DEPTH_STENCIL_WRITE, 0), (true, Some(false)));
            assert_eq!(twin_barrier_actions(uav, LAYOUT_SHADER_RESOURCE, BARRIER_FLAG_DISCARD), (true, None));
            assert_eq!(twin_barrier_actions(uav, LAYOUT_UNDEFINED, 0), (true, None));
            assert_eq!(twin_barrier_actions(uav, LAYOUT_UNORDERED_ACCESS, 0), (true, None));
            assert_eq!(twin_barrier_actions(LAYOUT_UNORDERED_ACCESS, uav, 0), (true, None));
        }
        assert_eq!(twin_barrier_actions(20, 26, 0), (true, None));
    }

    #[test]
    fn queue_specific_unordered_access_on_a_depth_texture_is_its_twins() {
        for uav in [20, 26] {
            assert_eq!(made_in(uav, true), made_in(LAYOUT_UNORDERED_ACCESS, true));
            assert_eq!(side(uav, ACCESS_UNORDERED_ACCESS, SYNC_COMPUTE_SHADING, true).0, LAYOUT_COMMON);
            assert_eq!(side(uav, ACCESS_UNORDERED_ACCESS, SYNC_COMPUTE_SHADING, false).0, uav);
        }
    }

    #[test]
    fn prepare_flush_subsumes_covered_globals_and_keeps_textures() {
        let narrow = Global {
            sync: [SYNC_VERTEX_SHADING, SYNC_PIXEL_SHADING],
            access: [ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE],
        };
        let draw = Global { sync: [SYNC_DRAW, SYNC_DRAW], access: [ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE] };
        let split = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_SPLIT],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
        };
        let mut globals = vec![narrow, split, draw, narrow];
        let n = subsume_globals(&mut globals);
        globals.truncate(n);
        assert_eq!(globals, vec![split, draw]);

        let mut batch = Batch::default();
        assert!(!batch.prepare_flush());
        batch.globals = smallvec::smallvec![narrow, draw];
        batch.textures = smallvec::smallvec![whole(0x4000, [LAYOUT_UNORDERED_ACCESS, LAYOUT_RENDER_TARGET])];
        assert!(batch.prepare_flush());
        assert_eq!(batch.textures.len(), 1);
        if barrier_merge_enabled() {
            assert_eq!(batch.globals.as_slice(), vec![draw]);
        }
    }

    #[test]
    fn full_wait_folding_keeps_batches_with_texture_transitions() {
        let texture = Texture {
            sync: [SYNC_ALL, SYNC_ALL],
            access: [ACCESS_COMMON, ACCESS_COMMON],
            layout: [0, 1],
            resource: std::ptr::null_mut(),
            sub: WHOLE,
            flags: 0,
        };
        let batch = Batch::new(&[FULL], &[texture]);
        assert!(!batch.full());
        assert_eq!(batch.textures[0].layout, [0, 1]);
        assert_eq!(batch.textures[0].sub, WHOLE);
        assert!(Batch::new(&[FULL], &[]).full());
    }

    #[test]
    fn runtime_switches_default_on_and_turn_off_only_by_name() {
        for on in [None, Some(""), Some("1"), Some("on"), Some("true"), Some("auto"), Some(" yes ")] {
            assert!(runtime_switch_on(on), "{on:?}");
        }
        for off in [Some("0"), Some("off"), Some("OFF"), Some("false"), Some("False"), Some(" no "), Some("0 ")] {
            assert!(!runtime_switch_on(off), "{off:?}");
        }
    }

    #[test]
    fn s3_fast_clear_takes_only_a_rectangle_that_covers_the_whole_view() {
        // Exactly the view, and past it (D3D12 clips to the view).
        assert!(clear_rects_cover([[0, 0, 3840, 2160]], 3840, 2160));
        assert!(clear_rects_cover([[-8, -8, 4096, 4096]], 3840, 2160));
        // One covering rectangle among others.
        assert!(clear_rects_cover([[0, 0, 16, 16], [0, 0, 3840, 2160]], 3840, 2160));
        // Short by one texel on any side, or offset: rectangles kept.
        for r in [[1, 0, 3840, 2160], [0, 1, 3840, 2160], [0, 0, 3839, 2160], [0, 0, 3840, 2159]] {
            assert!(!clear_rects_cover([r], 3840, 2160), "{r:?}");
        }
        // Two halves cover the view together, but a union is not proved.
        assert!(!clear_rects_cover([[0, 0, 1920, 2160], [1920, 0, 3840, 2160]], 3840, 2160));
        // No rectangles, empty or inverted ones, or a view with no extent.
        assert!(!clear_rects_cover([], 3840, 2160));
        assert!(!clear_rects_cover([[0, 0, 0, 0], [3840, 2160, 0, 0]], 3840, 2160));
        assert!(!clear_rects_cover([[0, 0, 1, 1]], 0, 1));
        assert!(!clear_rects_cover([[0, 0, 1, 1]], 1, 0));
        // A width past i32 can never be covered by an i32 rectangle.
        assert!(!clear_rects_cover([[0, 0, i32::MAX, i32::MAX]], u64::from(u32::MAX) + 1, 1));
    }

    #[test]
    fn s3_view_extent_follows_the_views_mip_and_stops_past_the_last() {
        assert_eq!(mip_extent(3840, 2160, 12, 0), Some((3840, 2160)));
        assert_eq!(mip_extent(3840, 2160, 12, 1), Some((1920, 1080)));
        assert_eq!(mip_extent(3840, 2160, 12, 11), Some((1, 1)));
        assert_eq!(mip_extent(3840, 2160, 12, 12), None);
        assert_eq!(mip_extent(3840, 1, 12, 3), Some((480, 1)));
        // MipLevels 0 in a description read back still has mip zero.
        assert_eq!(mip_extent(64, 64, 0, 0), Some((64, 64)));
        assert_eq!(mip_extent(64, 64, u16::MAX, 64), None);
        // A half-size mip's rectangle never clears the full-size view.
        let (w, h) = mip_extent(3840, 2160, 12, 1).unwrap();
        assert!(clear_rects_cover([[0, 0, 1920, 1080]], w, h));
        assert!(!clear_rects_cover([[0, 0, 1920, 1080]], 3840, 2160));
    }

    fn global(sync: u32, access: u32) -> Global {
        Global { sync: [sync; 2], access: [access; 2] }
    }

    fn whole(resource: usize, layout: [u32; 2]) -> Texture {
        Texture {
            sync: [SYNC_ALL_SHADING; 2],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
            layout,
            resource: resource as *mut core::ffi::c_void,
            sub: WHOLE,
            flags: 0,
        }
    }

    /// A same-layout shader-resource barrier of `resource`, pixel shading
    /// to `after`.
    fn read_barrier(resource: usize, after: u32) -> Texture {
        Texture {
            sync: [SYNC_PIXEL_SHADING, after],
            access: [ACCESS_SHADER_RESOURCE; 2],
            layout: [LAYOUT_SHADER_RESOURCE; 2],
            resource: resource as *mut core::ffi::c_void,
            sub: WHOLE,
            flags: 0,
        }
    }

    #[test]
    fn repeat_barriers_join_the_pending_batch_left_out() {
        let a = read_barrier(1, SYNC_PIXEL_SHADING);
        let mut off = Batch::new(&[], &[a]);
        assert!(!off.try_merge_repeats(&[], &[a], false), "off: the overlap keeps two calls");
        let mut batch = Batch::new(&[], &[a]);
        assert!(batch.try_merge_repeats(&[], &[a], true));
        assert_eq!(batch.textures.len(), 1);
        // One subresource of a texture the batch holds whole.
        let one = Texture { sub: [3, 0, 0, 0, 0, 0], ..a };
        assert!(batch.try_merge_repeats(&[], &[one], true));
        assert_eq!(batch.textures.len(), 1);
        // Entries naming other textures join as before; the repeat does not.
        let other = read_barrier(2, SYNC_COMPUTE_SHADING);
        assert!(batch.try_merge_repeats(&[], &[other, a], true));
        assert_eq!(batch.textures.len(), 2);
        assert!(batch.textures[1].resource == other.resource);
    }

    #[test]
    fn repeat_barriers_never_drop_transitions_scopes_or_boundaries() {
        let a = read_barrier(1, SYNC_PIXEL_SHADING);
        let refused = |pending: &[Texture], incoming: &[Texture], globals: &[Global]| {
            let mut batch = Batch::new(&[], pending);
            let before = batch.textures.len();
            let joined = batch.try_merge_repeats(globals, incoming, true);
            assert_eq!(batch.textures.len(), before, "a refused merge leaves the batch intact");
            !joined
        };
        // A pending transition of the range.
        let into = Texture { layout: [LAYOUT_RENDER_TARGET, LAYOUT_SHADER_RESOURCE], ..a };
        assert!(refused(&[into], &[a], &[]));
        // The incoming entry changes the layout, even repeating exactly.
        assert!(refused(&[into], &[into], &[]));
        // A different scope or access on either side.
        assert!(refused(&[a], &[Texture { sync: [SYNC_COMPUTE_SHADING, SYNC_PIXEL_SHADING], ..a }], &[]));
        assert!(refused(&[a], &[Texture { access: [ACCESS_SHADER_RESOURCE, ACCESS_UNORDERED_ACCESS], ..a }], &[]));
        // Discards stay ordering boundaries.
        assert!(refused(&[a], &[Texture { flags: BARRIER_FLAG_DISCARD, ..a }], &[]));
        // Only a pending subresource named, the whole texture incoming.
        assert!(refused(&[Texture { sub: [3, 0, 0, 0, 0, 0], ..a }], &[a], &[]));
        // A call with globals keeps its own place.
        assert!(refused(&[a], &[a], &[global(SYNC_PIXEL_SHADING, ACCESS_SHADER_RESOURCE)]));
    }

    #[test]
    fn repeat_barriers_keep_chains_through_barriers_between() {
        let a = read_barrier(1, SYNC_PIXEL_SHADING);
        // A barrier between `a` and its repeat whose SyncAfter reaches the
        // repeat's SyncBefore would chain the repeat behind it: kept.
        for after in [SYNC_PIXEL_SHADING, SYNC_ALL, SYNC_DRAW, SYNC_ALL_SHADING] {
            let chain = read_barrier(2, after);
            let chain = Texture { sync: [SYNC_COMPUTE_SHADING, after], ..chain };
            let mut batch = Batch::new(&[], &[a, chain]);
            assert!(!batch.try_merge_repeats(&[], &[a], true), "{after:#x}");
            // Ahead of the repeat in its own call as well.
            let mut batch = Batch::new(&[], &[a]);
            assert!(!batch.try_merge_repeats(&[], &[chain, a], true), "{after:#x}");
        }
        // A barrier between that reaches no stage the repeat waits for.
        let apart = Texture { sync: [SYNC_PIXEL_SHADING, SYNC_COMPUTE_SHADING], ..read_barrier(2, 0) };
        let mut batch = Batch::new(&[], &[a, apart]);
        assert!(batch.try_merge_repeats(&[], &[a], true));
        assert_eq!(batch.textures.len(), 2);
        // One of the repeat's own barrier on another texture chains nothing new.
        let twin = read_barrier(3, SYNC_PIXEL_SHADING);
        let mut batch = Batch::new(&[], &[a, twin]);
        assert!(batch.try_merge_repeats(&[], &[a], true));
        assert_eq!(batch.textures.len(), 2);
        // A global group stands between a texture prefix and the repeat.
        let mut batch = Batch::new(&[], &[a]);
        batch.globals = smallvec::smallvec![global(SYNC_COMPUTE_SHADING, ACCESS_UNORDERED_ACCESS)];
        batch.prefix = 1;
        assert!(!batch.try_merge_repeats(&[], &[a], true));
        // Behind the globals, as the repeat would stand: joined.
        batch.prefix = 0;
        assert!(batch.try_merge_repeats(&[], &[a], true));
        assert_eq!(batch.textures.len(), 1);
    }

    #[test]
    fn sync_chaining_is_conservative_for_aggregates() {
        assert!(sync_may_chain(SYNC_PIXEL_SHADING, SYNC_PIXEL_SHADING));
        assert!(!sync_may_chain(SYNC_COMPUTE_SHADING, SYNC_PIXEL_SHADING));
        assert!(!sync_may_chain(SYNC_NONE, SYNC_ALL));
        for aggregate in [SYNC_ALL, SYNC_DRAW, SYNC_ALL_SHADING, 0x2000] {
            assert!(sync_may_chain(aggregate, SYNC_COPY));
            assert!(sync_may_chain(SYNC_COPY, aggregate));
        }
    }

    #[test]
    fn list_start_dedup_joins_calls_whose_globals_the_pending_ones_cover() {
        let wide = global(SYNC_ALL_SHADING, ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE);
        let narrow = global(SYNC_COMPUTE_SHADING, ACCESS_UNORDERED_ACCESS);
        let (a, b) = (whole(0x1000, [3, 6]), whole(0x2000, [3, 6]));
        // Off: a call with a global never joins a batch holding textures.
        let mut pending = Batch::new(&[wide], &[a]);
        assert!(!pending.try_merge_with(&[narrow], &[b], false));
        assert_eq!((pending.globals.len(), pending.textures.len()), (1, 1));
        // On: the covered global is left out, the texture joins, in order.
        assert!(pending.try_merge_with(&[narrow], &[b], true));
        assert_eq!(pending.globals.as_slice(), [wide]);
        assert_eq!(pending.textures.len(), 2);
        assert_eq!(pending.textures[1].resource, b.resource);
        // The same global again with no texture adds nothing.
        assert!(pending.try_merge_with(&[wide], &[], true));
        assert_eq!((pending.globals.len(), pending.textures.len()), (1, 2));
    }

    #[test]
    fn list_start_dedup_never_moves_an_uncovered_or_boundary_global_ahead_of_a_transition() {
        let narrow = global(SYNC_COMPUTE_SHADING, ACCESS_UNORDERED_ACCESS);
        let wide = global(SYNC_ALL_SHADING, ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE);
        let a = whole(0x1000, [3, 6]);
        let fresh = |g: &[Global]| Batch::new(g, &[a]);
        // A wider global than the pending one: not covered.
        assert!(!fresh(&[narrow]).try_merge_with(&[wide], &[], true));
        // Another stage: not covered.
        assert!(!fresh(&[narrow]).try_merge_with(&[global(SYNC_PIXEL_SHADING, ACCESS_UNORDERED_ACCESS)], &[], true));
        // One of two incoming globals uncovered: the call stays apart.
        assert!(!fresh(&[wide]).try_merge_with(&[narrow, global(SYNC_COPY, ACCESS_COPY_DEST)], &[], true));
        // FULL, split halves and NO_ACCESS are boundaries on either side.
        assert!(!fresh(&[FULL]).try_merge_with(&[narrow], &[], true));
        assert!(!fresh(&[wide]).try_merge_with(&[FULL], &[], true));
        let split = Global { sync: [SYNC_COMPUTE_SHADING | SYNC_SPLIT, SYNC_COMPUTE_SHADING], ..narrow };
        assert!(!fresh(&[wide]).try_merge_with(&[split], &[], true));
        let none = Global { access: [ACCESS_NO_ACCESS, ACCESS_UNORDERED_ACCESS], ..narrow };
        assert!(!fresh(&[wide]).try_merge_with(&[none], &[], true));
        // A covered global whose texture overlaps a pending transition, or
        // is a boundary itself (discard), keeps both calls apart.
        let chained = Texture { layout: [6, 3], ..a };
        assert!(!fresh(&[wide]).try_merge_with(&[narrow], &[chained], true));
        let discard = Texture { flags: BARRIER_FLAG_DISCARD, ..whole(0x3000, [3, 6]) };
        assert!(!fresh(&[wide]).try_merge_with(&[narrow], &[discard], true));
        // A pending batch of globals alone still merges as before.
        let mut globals_only = Batch::new(&[wide], &[]);
        assert!(globals_only.try_merge_with(&[narrow], &[a], true));
        assert_eq!(globals_only.globals.as_slice(), [wide]);
    }

    #[test]
    fn list_start_dedup_never_drops_a_global_that_chains_a_pending_transition() {
        // Pending: a wide global, then a render target taken to be read by
        // pixel shaders. The title's next call waits on pixel shading for
        // compute: it chains the target's writes to compute through the
        // transition. The pending global stands ahead of the transition and
        // chains nothing of it, so the call is kept apart.
        let wide = global(SYNC_ALL_SHADING, ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE);
        let target = Texture {
            sync: [SYNC_RENDER_TARGET, SYNC_PIXEL_SHADING],
            access: [ACCESS_RENDER_TARGET, ACCESS_SHADER_RESOURCE],
            ..whole(0x1000, [LAYOUT_RENDER_TARGET, LAYOUT_SHADER_RESOURCE])
        };
        let chain = Global { sync: [SYNC_PIXEL_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_SHADER_RESOURCE; 2] };
        assert!(globals_subsumed(&[wide], &[chain]), "covered: only the chain keeps it");
        assert!(transition_chains_global(&target, &chain));
        let mut pending = Batch::new(&[wide], &[target]);
        assert!(!pending.try_merge_with(&[chain], &[], true));
        assert_eq!((pending.globals.len(), pending.textures.len()), (1, 1), "a failed merge leaves the batch intact");
        // The same global where the transition's own SyncAfter already
        // holds compute: the work behind waits for the transition itself.
        let held = Texture { sync: [SYNC_RENDER_TARGET, SYNC_ALL_SHADING], ..target };
        assert!(!transition_chains_global(&held, &chain));
        assert!(Batch::new(&[wide], &[held]).try_merge_with(&[chain], &[], true));
        // A transition whose SyncAfter cannot reach the global's SyncBefore.
        let copied = Texture { sync: [SYNC_RENDER_TARGET, SYNC_COPY], ..target };
        assert!(!transition_chains_global(&copied, &chain));
        assert!(Batch::new(&[wide], &[copied]).try_merge_with(&[chain], &[], true));
        // Transitions ahead of the pending globals (T,G) are chained by
        // those globals themselves: the covered call joins.
        let mut prefixed = Batch::new(&[], &[target]);
        prefixed.globals = smallvec::smallvec![wide];
        prefixed.prefix = 1;
        assert!(prefixed.try_merge_with(&[chain], &[], true));
        assert_eq!(prefixed.globals.as_slice(), [wide]);
    }

    #[test]
    fn list_start_dedup_keeps_a_twin_call_apart_from_a_global_chained_behind_it() {
        // A queued twin call (the depth texture into the twin's layout,
        // compute after) then a title wait from compute to pixel shading:
        // the wait chains the twin entry's work to the pixel shaders.
        let (shaders, depth) = twin_in_call(0x5000);
        let wide = global(SYNC_ALL_SHADING, ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE);
        let mut pending = Batch::default();
        assert!(pending.try_merge_with(&[wide], &[], true));
        assert!(pending.try_merge_with(&[shaders], &[depth], true));
        let to_pixels = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_PIXEL_SHADING], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        assert!(!pending.try_merge_with(&[to_pixels], &[], true));
        // A compute-to-compute wait is held by the entry's own SyncAfter.
        let in_compute = global(SYNC_COMPUTE_SHADING, ACCESS_UNORDERED_ACCESS);
        assert!(pending.try_merge_with(&[in_compute], &[], true));
    }

    #[test]
    fn list_start_dedup_subsumption_matches_the_spec_coverage_rules() {
        let uav = global(SYNC_COMPUTE_SHADING, ACCESS_UNORDERED_ACCESS);
        // ALL_SHADING supersedes compute shading; COMMON access covers a specific one.
        assert!(globals_subsumed(&[global(SYNC_ALL_SHADING, ACCESS_UNORDERED_ACCESS)], &[uav]));
        assert!(globals_subsumed(&[global(SYNC_COMPUTE_SHADING, ACCESS_COMMON)], &[uav]));
        // A specific access never covers COMMON.
        assert!(!globals_subsumed(&[uav], &[global(SYNC_COMPUTE_SHADING, ACCESS_COMMON)]));
        // Nothing incoming proves nothing; nothing pending covers nothing.
        assert!(!globals_subsumed(&[uav], &[]));
        assert!(!globals_subsumed(&[], &[uav]));
        // The legacy UAV wait's global is one D3D12 takes, covers itself,
        // and is no boundary.
        assert!(UAV_GLOBAL.global_takes());
        assert!(globals_subsumed(&[UAV_GLOBAL], &[UAV_GLOBAL, uav]));
        assert!(!ordering_boundary(&[UAV_GLOBAL], &[]));
    }

    #[test]
    fn expand_sync_covers_draw_and_all_shading_aggregates() {
        // Spec aggregates: DRAW = INDEX_INPUT|VERTEX|PIXEL|DEPTH_STENCIL|RENDER_TARGET,
        // ALL_SHADING = VERTEX|PIXEL|COMPUTE (constituent bits checked individually).
        let draw = expand_sync(SYNC_DRAW);
        for bit in [SYNC_INDEX_INPUT, SYNC_VERTEX_SHADING, SYNC_PIXEL_SHADING, SYNC_DEPTH_STENCIL, SYNC_RENDER_TARGET] {
            assert_ne!(draw & bit, 0, "DRAW must supersede {bit:#x}");
        }
        assert_eq!(draw & SYNC_COMPUTE_SHADING, 0, "DRAW must not claim compute shading");
        let shading = expand_sync(SYNC_ALL_SHADING);
        for bit in [SYNC_VERTEX_SHADING, SYNC_PIXEL_SHADING, SYNC_COMPUTE_SHADING] {
            assert_ne!(shading & bit, 0, "ALL_SHADING must supersede {bit:#x}");
        }
        assert_eq!(shading & SYNC_DEPTH_STENCIL, 0, "ALL_SHADING must not claim depth-stencil");
        // Non-aggregates pass through, and SPLIT is preserved.
        assert_eq!(expand_sync(SYNC_COPY), SYNC_COPY);
        assert_ne!(expand_sync(SYNC_SPLIT | SYNC_COMPUTE_SHADING) & SYNC_SPLIT, 0);
    }

    #[test]
    fn sync_and_access_covers_are_conservative() {
        assert!(sync_covers(SYNC_ALL, SYNC_COPY));
        assert!(sync_covers(SYNC_DRAW, SYNC_VERTEX_SHADING));
        assert!(sync_covers(SYNC_ALL_SHADING, SYNC_COMPUTE_SHADING));
        assert!(sync_covers(SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING));
        assert!(!sync_covers(SYNC_COMPUTE_SHADING, SYNC_ALL_SHADING));
        assert!(!sync_covers(SYNC_VERTEX_SHADING | SYNC_PIXEL_SHADING, SYNC_ALL_SHADING));
        // COMMON is a wildcard for specific accesses, never for NO_ACCESS.
        assert!(access_covers(ACCESS_COMMON, ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE));
        assert!(access_covers(ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE));
        assert!(!access_covers(ACCESS_COMMON, ACCESS_NO_ACCESS));
        assert!(!access_covers(ACCESS_UNORDERED_ACCESS, ACCESS_NO_ACCESS));
        assert!(access_covers(ACCESS_NO_ACCESS, ACCESS_NO_ACCESS));
        assert!(!access_covers(ACCESS_NO_ACCESS, ACCESS_UNORDERED_ACCESS));
        assert!(!access_covers(ACCESS_SHADER_RESOURCE, ACCESS_COMMON));
        assert!(access_covers(ACCESS_COMMON, ACCESS_COMMON));
        // NO_ACCESS never merges; COMMON absorbs a specific access.
        assert_eq!(merge_access(ACCESS_NO_ACCESS, ACCESS_SHADER_RESOURCE), None);
        assert_eq!(merge_access(ACCESS_SHADER_RESOURCE, ACCESS_NO_ACCESS), None);
        assert_eq!(merge_access(ACCESS_COMMON, ACCESS_SHADER_RESOURCE), Some(ACCESS_COMMON));
        assert_eq!(
            merge_access(ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE),
            Some(ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE)
        );
    }

    #[test]
    fn in_place_global_compaction_matches_a_separate_output_buffer() {
        fn reference(input: &[Global]) -> Vec<Global> {
            if input.contains(&FULL) {
                return std::iter::once(FULL).chain(input.iter().copied().filter(|&g| has_split(g))).collect();
            }
            let mut merged = Vec::<Global>::new();
            for &g in input {
                if has_split(g) || !merged.iter_mut().any(|prev| {
                    if has_split(*prev) || prev.sync != g.sync {
                        return false;
                    }
                    let (Some(a), Some(b)) = (merge_access(prev.access[0], g.access[0]), merge_access(prev.access[1], g.access[1]))
                        else { return false };
                    let candidate = Global { sync: g.sync, access: [a, b] };
                    if !candidate.global_takes() {
                        return false;
                    }
                    *prev = candidate;
                    true
                }) {
                    merged.push(g);
                }
            }
            let covers = |a: Global, b: Global| (0..2).all(|i| {
                sync_covers(a.sync[i], b.sync[i]) && access_covers(a.access[i], b.access[i])
            });
            merged.iter().enumerate().filter_map(|(i, &g)| {
                let remove = !has_split(g) && merged.iter().enumerate().any(|(j, &other)| {
                    i != j && !has_split(other) && covers(other, g) && (j < i || !covers(g, other))
                });
                (!remove).then_some(g)
            }).collect()
        }
        let sync = [SYNC_ALL, SYNC_DRAW, SYNC_ALL_SHADING, SYNC_COMPUTE_SHADING, SYNC_PIXEL_SHADING, SYNC_SPLIT, SYNC_NONE];
        let access = [ACCESS_COMMON, ACCESS_NO_ACCESS, ACCESS_SHADER_RESOURCE, ACCESS_UNORDERED_ACCESS,
            ACCESS_COPY_SOURCE, ACCESS_COPY_DEST, ACCESS_SHADER_RESOURCE | ACCESS_COPY_SOURCE];
        let mut seed = 77u32;
        let mut pick = |table: &[u32]| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            table[(seed >> 16) as usize % table.len()]
        };
        for i in 0..1024 {
            let mut input = Vec::new();
            for j in 0..i % 42 {
                let entry = Global { sync: [pick(&sync), pick(&sync)], access: [pick(&access), pick(&access)] };
                input.push(entry);
                if j % 3 == 0 {
                    input.push(entry);
                }
            }
            let expected = reference(&input);
            dedup_globals_with(&mut input, true);
            assert_eq!(input, expected);
        }
    }

    #[test]
    fn dedup_globals_merges_same_sync_and_prunes_subsumed_safely() {
        // Ported from OceanDrive 58d4718b8b.
        let g1 = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let g2 = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_SHADER_RESOURCE, ACCESS_COPY_SOURCE] };
        let g3 = Global { sync: [SYNC_ALL_SHADING, SYNC_ALL_SHADING], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let no_acc = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_NO_ACCESS, ACCESS_SHADER_RESOURCE] };
        let incompatible = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_DEPTH_STENCIL_WRITE] };

        // Same-sync compatible accesses merge into one barrier.
        let mut mergeable = vec![g1, g2];
        dedup_globals_with(&mut mergeable, true);
        assert_eq!(
            mergeable,
            vec![Global {
                sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING],
                access: [ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE | ACCESS_COPY_SOURCE],
            }]
        );

        // `ACCESS_NO_ACCESS` and layout-incompatible pairs are preserved separately:
        // the merged candidate would fail `global_takes()`, and nothing covers either.
        let mut preserve = vec![g1, no_acc, incompatible];
        dedup_globals_with(&mut preserve, true);
        assert_eq!(preserve, vec![g1, no_acc, incompatible]);

        // Broader aggregate sync + same access subsumes the narrower entry.
        let mut subsumed = vec![g1, g3];
        dedup_globals_with(&mut subsumed, true);
        assert_eq!(subsumed, vec![g3]);
    }

    #[test]
    fn dedup_globals_subsumes_via_aggregates_and_common() {
        // DRAW covers a vertex/pixel entry on both slots (different syncs: no merge).
        let narrow = Global { sync: [SYNC_VERTEX_SHADING, SYNC_PIXEL_SHADING], access: [ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE] };
        let draw = Global { sync: [SYNC_DRAW, SYNC_DRAW], access: [ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE] };
        let mut via_draw = vec![narrow, draw];
        dedup_globals_with(&mut via_draw, true);
        assert_eq!(via_draw, vec![draw]);

        // ACCESS_COMMON on the covering entry subsumes a specific access.
        let specific = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let common = Global { sync: [SYNC_ALL_SHADING, SYNC_ALL_SHADING], access: [ACCESS_COMMON, ACCESS_COMMON] };
        let mut via_common = vec![specific, common];
        dedup_globals_with(&mut via_common, true);
        assert_eq!(via_common, vec![common]);

        // The wider sync alone cannot cover COMMON with a specific access.
        let shading = Global { sync: [SYNC_ALL_SHADING; 2], access: [ACCESS_SHADER_RESOURCE; 2] };
        let compute = Global { sync: [SYNC_COMPUTE_SHADING; 2], access: [ACCESS_COMMON; 2] };
        for order in [[shading, compute], [compute, shading]] {
            let mut kept = order.to_vec();
            dedup_globals_with(&mut kept, true);
            assert_eq!(kept, order);
        }

        // Coverage must hold on BOTH sync and BOTH access slots: a broader
        // SyncBefore alone does not drop the narrower entry.
        let half = Global { sync: [SYNC_ALL_SHADING, SYNC_COPY], access: [ACCESS_COMMON, ACCESS_COMMON] };
        let mut not_covered = vec![specific, half];
        dedup_globals_with(&mut not_covered, true);
        assert_eq!(not_covered, vec![specific, half]);
    }

    #[test]
    fn dedup_globals_preserves_no_access_and_split_entries() {
        // A COMMON-access entry must not subsume a NO_ACCESS entry.
        let no_acc = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_NO_ACCESS, ACCESS_SHADER_RESOURCE] };
        let common = Global { sync: [SYNC_ALL, SYNC_ALL], access: [ACCESS_COMMON, ACCESS_SHADER_RESOURCE] };
        let mut keep_no_access = vec![no_acc, common];
        dedup_globals_with(&mut keep_no_access, true);
        assert_eq!(keep_no_access, vec![no_acc, common]);

        // Split halves are never merged (identical sync, unionable accesses)
        // and never dropped, even beside a broader non-split entry; a split
        // entry is also never a coverer for a narrower non-split entry.
        let split_a = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_SPLIT], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let split_b = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_SPLIT], access: [ACCESS_SHADER_RESOURCE, ACCESS_COPY_SOURCE] };
        let broad = Global { sync: [SYNC_ALL_SHADING, SYNC_ALL_SHADING], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let narrow = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let mut splits = vec![split_a, split_b];
        dedup_globals_with(&mut splits, true);
        assert_eq!(splits, vec![split_a, split_b]);
        let mut split_beside_broad = vec![split_a, broad];
        dedup_globals_with(&mut split_beside_broad, true);
        assert_eq!(split_beside_broad, vec![split_a, broad]);
        let mut split_not_coverer = vec![narrow, split_a];
        dedup_globals_with(&mut split_not_coverer, true);
        assert_eq!(split_not_coverer, vec![narrow, split_a]);
        // FULL collapses non-split entries but keeps split halves.
        let mut full_with_split = vec![narrow, FULL, split_a];
        dedup_globals_with(&mut full_with_split, true);
        assert_eq!(full_with_split, vec![FULL, split_a]);
    }

    #[test]
    fn barrier_merge_kill_switch_disables_merge_and_subsumption() {
        assert!(barrier_merge_setting(None));
        assert!(barrier_merge_setting(Some("1")));
        assert!(barrier_merge_setting(Some("")));
        assert!(!barrier_merge_setting(Some("0")));
        assert!(!barrier_merge_setting(Some(" 0 ")));

        let g1 = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let g2 = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_SHADER_RESOURCE, ACCESS_COPY_SOURCE] };
        // Off: the mergeable pair survives untouched (exact dedup only).
        let mut off = vec![g1, g2, g1];
        dedup_globals_with(&mut off, false);
        assert_eq!(off, vec![g1, g2]);
        // Off: FULL still collapses, as before the merge pass existed.
        let mut off_full = vec![g1, FULL, g2];
        dedup_globals_with(&mut off_full, false);
        assert_eq!(off_full, vec![FULL]);
    }

    #[test]
    fn dedup_globals_removes_duplicates_and_collapses_under_full() {
        let a = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let b = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_EXECUTE_INDIRECT], access: [ACCESS_UNORDERED_ACCESS, ACCESS_INDIRECT_ARGUMENT] };

        let mut kept = vec![a, a, b, a, b];
        dedup_globals(&mut kept);
        assert_eq!(kept, vec![a, b]);

        let mut with_full = vec![a, FULL, b];
        dedup_globals(&mut with_full);
        assert_eq!(with_full, vec![FULL]);

        let mut single = vec![a];
        dedup_globals(&mut single);
        assert_eq!(single, vec![a]);
    }

    #[test]
    fn sync_none_is_kept_only_with_no_access() {
        let cases = [
            (LAYOUT_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE, false),
            (LAYOUT_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS, true),
            (LAYOUT_COPY_DEST, ACCESS_COPY_DEST, false),
            (LAYOUT_RENDER_TARGET, ACCESS_COMMON, false),
        ];
        for (layout, access, depth_unordered) in cases {
            let (_, actual_access, sync) = side(layout, access, SYNC_NONE, depth_unordered);
            assert_ne!(actual_access, ACCESS_NO_ACCESS);
            assert_eq!(sync, SYNC_ALL);
        }
        assert_eq!(
            side(LAYOUT_SHADER_RESOURCE, ACCESS_NO_ACCESS, SYNC_NONE, false),
            (LAYOUT_GENERIC_READ, ACCESS_NO_ACCESS, SYNC_NONE)
        );
        assert_eq!(side(LAYOUT_UNDEFINED, ACCESS_NO_ACCESS, SYNC_NONE, false), (LAYOUT_UNDEFINED, ACCESS_NO_ACCESS, SYNC_NONE));
    }

    #[test]
    fn sync_all_is_never_combined_with_other_scopes() {
        let (_, _, sync) = side(LAYOUT_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE, SYNC_ALL | SYNC_COPY, false);
        assert_eq!(sync, SYNC_ALL);
    }

    #[test]
    fn twin_calls_queue_only_with_both_switches_and_no_zeros() {
        // (twins, no zeros, LARP_TWIN_COALESCE, LARP_COALESCE_LIST_BARRIERS)
        assert!(twin_call_queues(true, true, true, true));
        assert!(!twin_call_queues(false, true, true, true), "a call without twins keeps its own rule");
        assert!(!twin_call_queues(true, false, true, true), "zeros are native copies between entries");
        assert!(!twin_call_queues(true, true, false, true), "off: recorded at once, as before");
        assert!(!twin_call_queues(true, true, true, false), "no list coalescing: nothing is queued");
        for bits in 0u8..16 {
            let [a, b, c, d] = [0, 1, 2, 3].map(|i| bits & (1 << i) != 0);
            assert_eq!(twin_call_queues(a, b, c, d), a && b && c && d, "{bits:04b}");
        }
    }

    #[test]
    fn only_a_queued_call_without_copies_out_keeps_the_earlier_batch_open() {
        // Copies into the twins only follow the entries: the earlier batch
        // may wait to be joined.
        assert!(twin_call_skips_flush(true, false));
        // A copy out of a twin is recorded ahead of the entries, and may
        // write where an earlier pending barrier left the texture.
        assert!(!twin_call_skips_flush(true, true));
        // Not queued: the earlier batch is recorded first, as before.
        assert!(!twin_call_skips_flush(false, false));
        assert!(!twin_call_skips_flush(false, true));
    }

    /// The textures of a batch as (resource, layouts), in order.
    fn named(textures: &[Texture]) -> Vec<(usize, [u32; 2])> {
        textures.iter().map(|t| (t.resource as usize, t.layout)).collect()
    }

    /// A call into UNORDERED_ACCESS of depth texture `depth` as `title_groups`
    /// reads it: the texture's entry into the twin's layout and the shaders'
    /// global ([`twin_barrier_actions`]).
    fn twin_in_call(depth: usize) -> (Global, Texture) {
        let entering = Texture {
            sync: [SYNC_PIXEL_SHADING, SYNC_COMPUTE_SHADING],
            access: [ACCESS_SHADER_RESOURCE, ACCESS_UNORDERED_ACCESS],
            layout: [LAYOUT_SHADER_RESOURCE, LAYOUT_UNORDERED_ACCESS],
            ..whole(depth, [0, 0])
        };
        assert_eq!(twin_barrier_actions(entering.layout[0], entering.layout[1], 0), (true, Some(true)));
        (Global { sync: entering.sync, access: entering.access }, entering)
    }

    #[test]
    fn a_queued_twin_call_joins_a_pending_batch_in_order() {
        let pending_wait = global(SYNC_ALL_SHADING, ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE);
        let (shaders, depth) = twin_in_call(0x5000);
        // Earlier pending: a wait alone. The twin call's entries join it:
        // one call where there were two, the earlier group first.
        let mut pending = Batch::new(&[pending_wait], &[]);
        assert!(pending.try_merge_with(&[shaders], &[depth], true));
        assert_eq!(pending.globals.first(), Some(&pending_wait));
        assert_eq!(named(&pending.textures), named(&[depth]));
        // The twin call stays pending: a later call of another texture
        // with no command between joins behind it.
        let other = whole(0x6000, [LAYOUT_RENDER_TARGET, LAYOUT_SHADER_RESOURCE]);
        assert!(pending.try_merge_with(&[], &[other], true));
        assert_eq!(named(&pending.textures), named(&[depth, other]));
    }

    #[test]
    fn a_queued_twin_call_never_joins_across_its_own_texture() {
        let (shaders, depth) = twin_in_call(0x5000);
        // Pending holds a transition of the same depth texture: the twin
        // call is recorded apart, behind it (`HostList::queue_barriers`
        // records the batch, then queues the call).
        let earlier = whole(0x5000, [LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_SHADER_RESOURCE]);
        let mut pending = Batch::new(&[], &[earlier]);
        assert!(!pending.try_merge_with(&[shaders], &[depth], true));
        assert_eq!(named(&pending.textures), named(&[earlier]), "a failed merge leaves the batch intact");
        // A later call naming the depth texture again (leaving the twin's
        // layout) after a queued twin call is kept apart the same way.
        let mut queued = Batch::new(&[shaders], &[depth]);
        let leaving = Texture { layout: [LAYOUT_UNORDERED_ACCESS, LAYOUT_SHADER_RESOURCE], ..depth };
        assert!(!queued.try_merge_with(&[], &[leaving], true));
        // A discard of another texture is an ordering boundary: apart.
        let discard = Texture { flags: BARRIER_FLAG_DISCARD, ..whole(0x7000, [LAYOUT_UNDEFINED, LAYOUT_RENDER_TARGET]) };
        assert!(!queued.try_merge_with(&[], &[discard], true));
    }

    #[test]
    fn a_queued_twin_call_alone_records_as_its_own_call_did() {
        // Into an empty pending batch the call is the batch: the same
        // groups in the same order as `record` gave it.
        let (shaders, depth) = twin_in_call(0x5000);
        let mut pending = Batch::default();
        assert!(pending.try_merge_with(&[shaders], &[depth], true));
        let mut queued = Vec::new();
        record_ordered(&pending.globals, &pending.textures, pending.prefix, |groups| {
            queued.extend(groups.iter().map(|g| (g.Type, g.NumBarriers)));
        });
        let mut direct = Vec::new();
        record_ordered(&[shaders], &[depth], 0, |groups| {
            direct.extend(groups.iter().map(|g| (g.Type, g.NumBarriers)));
        });
        assert_eq!(queued, direct);
        assert_eq!(direct.len(), 2);
    }
}

#[cfg(test)]
mod copy_source_layout_tests {
    use super::*;

    #[test]
    fn copy_source_holds_only_compatible_layouts() {
        for layout in [LAYOUT_COMMON, LAYOUT_GENERIC_READ, LAYOUT_COPY_SOURCE, LAYOUT_DIRECT_GENERIC_READ] {
            assert!(holds(layout, ACCESS_COPY_SOURCE), "layout {layout} should allow COPY_SOURCE");
        }
        for layout in [
            LAYOUT_RENDER_TARGET,
            LAYOUT_UNORDERED_ACCESS,
            LAYOUT_COPY_DEST,
            LAYOUT_SHADER_RESOURCE,
            LAYOUT_UNDEFINED,
        ] {
            assert!(!holds(layout, ACCESS_COPY_SOURCE), "layout {layout} must be bracketed before COPY_SOURCE");
        }
    }

    #[test]
    fn multi_subresource_nonzero_mip_and_slice_layouts_require_copy_source_bracket() {
        // 4 mips x 3 array slices x 1 plane (12 subresources total)
        let shape = [4, 3, 1];
        let mip2_slice0 = 2; // mip 2, slice 0
        let mip1_slice2 = 1 + 2 * 4; // mip 1, slice 2 => flattened index 9

        let entries = [
            // Whole texture starts in shader resource
            (WHOLE, LAYOUT_SHADER_RESOURCE),
            // Transition mip 2, slice 0 (single-subresource index) to render target
            ([mip2_slice0, 0, 0, 0, 0, 0], LAYOUT_RENDER_TARGET),
            // Transition mips 1..3 of slices 1..3 (range) to UAV
            ([1, 2, 1, 2, 0, 1], LAYOUT_UNORDERED_ACCESS),
            // Unrelated transition on slice 0 mip 0 must not overwrite mip 2 or slice 2
            ([0, 0, 0, 0, 0, 0], LAYOUT_COPY_SOURCE),
        ];

        let rt_layout = resolve_subresource_layout(shape, LAYOUT_COMMON, entries, mip2_slice0).unwrap();
        assert_eq!(rt_layout, LAYOUT_RENDER_TARGET);
        assert!(!holds(rt_layout, ACCESS_COPY_SOURCE));

        let uav_layout = resolve_subresource_layout(shape, LAYOUT_COMMON, entries, mip1_slice2).unwrap();
        assert_eq!(uav_layout, LAYOUT_UNORDERED_ACCESS);
        assert!(!holds(uav_layout, ACCESS_COPY_SOURCE));

        // Mip 0, slice 0 was moved to COPY_SOURCE and needs no layout bracket
        let copy_layout = resolve_subresource_layout(shape, LAYOUT_COMMON, entries, 0).unwrap();
        assert_eq!(copy_layout, LAYOUT_COPY_SOURCE);
        assert!(holds(copy_layout, ACCESS_COPY_SOURCE));

        // Out-of-bounds subresource returns None
        assert_eq!(resolve_subresource_layout(shape, LAYOUT_COMMON, entries, 12), None);
    }

    #[test]
    fn compute_barrier_sanitization_avoids_invalid_combinations() {
        // Global barrier with graphics-only access (RENDER_TARGET=0x8) must not turn
        // into ACCESS_COMMON paired with COMPUTE_SHADING.
        let g = sanitize_compute_global(&Global {
            sync: [0x40, SYNC_COMPUTE_SHADING],
            access: [0x8, ACCESS_SHADER_RESOURCE],
        });
        assert_eq!(g.sync, [SYNC_NONE, SYNC_COMPUTE_SHADING]);
        assert_eq!(g.access, [ACCESS_NO_ACCESS, ACCESS_SHADER_RESOURCE]);

        // Texture barrier with graphics-only access (DEPTH_STENCIL_READ=0x40) on a
        // non-COMMON layout (GENERIC_READ) must not emit ACCESS_COMMON(0).
        let t = sanitize_compute_texture(&Texture {
            sync: [SYNC_DEPTH_STENCIL, SYNC_COMPUTE_SHADING],
            access: [0x40, ACCESS_UNORDERED_ACCESS],
            layout: [LAYOUT_GENERIC_READ, LAYOUT_UNORDERED_ACCESS],
            resource: std::ptr::null_mut(),
            sub: WHOLE,
            flags: 0,
        });
        assert_eq!(t.sync, [SYNC_NONE, SYNC_COMPUTE_SHADING]);
        assert_eq!(t.access, [ACCESS_NO_ACCESS, ACCESS_UNORDERED_ACCESS]);
        assert_eq!(t.layout, [LAYOUT_GENERIC_READ, LAYOUT_UNORDERED_ACCESS]);

        // LAYOUT_UNDEFINED forces SYNC_NONE + ACCESS_NO_ACCESS.
        let u = sanitize_compute_texture(&Texture {
            sync: [SYNC_ALL, SYNC_COMPUTE_SHADING],
            access: [ACCESS_COMMON, ACCESS_UNORDERED_ACCESS],
            layout: [LAYOUT_UNDEFINED, LAYOUT_UNORDERED_ACCESS],
            resource: std::ptr::null_mut(),
            sub: WHOLE,
            flags: 0,
        });
        assert_eq!(u.sync, [SYNC_NONE, SYNC_COMPUTE_SHADING]);
        assert_eq!(u.access, [ACCESS_NO_ACCESS, ACCESS_UNORDERED_ACCESS]);

        // DIRECT_QUEUE_GENERIC_READ (19) maps to COMPUTE_QUEUE_GENERIC_READ (25) and
        // strips graphics-only access bits while keeping SHADER_RESOURCE.
        let d = sanitize_compute_texture(&Texture {
            sync: [0x10, SYNC_COPY],
            access: [0x40 | ACCESS_SHADER_RESOURCE, ACCESS_COPY_DEST],
            layout: [LAYOUT_DIRECT_GENERIC_READ, LAYOUT_COPY_DEST],
            resource: std::ptr::null_mut(),
            sub: WHOLE,
            flags: 0,
        });
        assert_eq!(d.sync, [SYNC_COMPUTE_SHADING, SYNC_COPY]);
        assert_eq!(d.access, [ACCESS_SHADER_RESOURCE, ACCESS_COPY_DEST]);
        assert_eq!(d.layout, [25, LAYOUT_COPY_DEST]);
    }

    #[test]
    fn compute_layouts_and_access_masks_match_the_sdk() {
        use windows::Win32::Graphics::Direct3D12::*;
        let read = ACCESS_SHADER_RESOURCE | ACCESS_COPY_SOURCE;
        let common = read | ACCESS_COPY_DEST;
        let pairs = [
            (D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_COMMON, D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_COMMON, common | ACCESS_UNORDERED_ACCESS),
            (D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_GENERIC_READ, D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_GENERIC_READ, read),
            (D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS, D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS),
            (D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_SHADER_RESOURCE, D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE),
            (D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_COPY_SOURCE, D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_COPY_SOURCE, ACCESS_COPY_SOURCE),
            (D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_COPY_DEST, D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_COPY_DEST, ACCESS_COPY_DEST),
        ];
        for (direct, compute, mask) in pairs {
            let expected = compute.0 as u32;
            for layout in [direct.0 as u32, expected] {
                assert_eq!(compute_texture_side(SYNC_ALL, ACCESS_IMAGE, layout), (SYNC_ALL, mask, expected));
                assert_eq!(written_layout(layout), matches!(expected, 26 | 29));
                for access in [ACCESS_SHADER_RESOURCE, ACCESS_UNORDERED_ACCESS, ACCESS_COPY_SOURCE, ACCESS_COPY_DEST] {
                    assert_eq!(holds(layout, access), mask & access != 0);
                }
            }
        }
        for layout in [LAYOUT_COMMON, D3D12_BARRIER_LAYOUT_VIDEO_ENCODE_READ.0 as u32, D3D12_BARRIER_LAYOUT_VIDEO_ENCODE_WRITE.0 as u32] {
            assert_eq!(compute_texture_side(SYNC_ALL, ACCESS_IMAGE, layout), (SYNC_ALL, common, LAYOUT_COMMON));
        }
        assert!(!holds(LAYOUT_COMMON, ACCESS_UNORDERED_ACCESS));
        assert_eq!(compute_texture_side(SYNC_COMPUTE_SHADING, ACCESS_COMMON, 19), (SYNC_COMPUTE_SHADING | SYNC_COPY, read, 25));
        assert_eq!(compute_global_side(SYNC_ALL, 0x30_c000), (SYNC_ALL, 0xc000));
        assert_eq!(compute_sync(D3D12_BARRIER_SYNC_CLEAR_UNORDERED_ACCESS_VIEW.0 as u32), 0x8000);
    }

    #[test]
    fn direct_compute_direct_tracks_emitted_mips_and_folded_batches() {
        // Each side is (sync, access, layout). Queue-specific layouts stay
        // local to their queue. Both handoffs use a shared layout.
        type Side = (u32, u32, u32);
        let mut layouts = [LAYOUT_RENDER_TARGET; 3];
        let mut submit = |compute: bool, sub: [u32; 6], input: [Side; 2], expected: [Side; 2], written: bool| {
            let record = TextureRecord {
                sync: input.map(|s| s.0),
                access: input.map(|s| s.1),
                layout: input.map(|s| s.2),
                resource: 1,
                sub,
                flags: 0,
                _pad: 0,
            };
            let mut read = Read::default();
            read.push_texture(0, std::ptr::null_mut(), &record, false);
            read.prepare_for_list(compute);
            let folded = Batch::new(&read.kept, &read.textures);
            assert!(!folded.full());
            let (at, stated, write) = read.statements().next().unwrap();
            assert_eq!((at, write), (0, written));
            for texture in [stated, &folded.textures[0]] {
                assert_eq!(texture.sync, expected.map(|s| s.0));
                assert_eq!(texture.access, expected.map(|s| s.1));
                assert_eq!(texture.layout, expected.map(|s| s.2));
                assert_eq!(texture.sub, sub);
            }
            let shape = [3, 1, 1];
            for (mip, layout) in layouts.iter_mut().enumerate() {
                if subresource_in_range(shape, sub, mip as u32) {
                    assert_eq!(*layout, stated.layout[0], "mip {mip} before transition");
                }
                let entries = [(stated.sub, stated.layout[1])];
                *layout = resolve_subresource_layout(shape, *layout, entries, mip as u32).unwrap();
            }
            layouts
        };
        let target = (SYNC_RENDER_TARGET, 0x8, LAYOUT_RENDER_TARGET);
        let common = (SYNC_ALL, ACCESS_COMMON, LAYOUT_COMMON);
        let first_two = [0, 2, 0, 1, 0, 1];
        let mip0 = [0; 6];
        let mip1 = [1, 0, 0, 0, 0, 0];
        let uav = (SYNC_PIXEL_SHADING, ACCESS_UNORDERED_ACCESS, 20);
        let srv = (SYNC_PIXEL_SHADING, ACCESS_SHADER_RESOURCE, 21);
        let src = (SYNC_COPY, ACCESS_COPY_SOURCE, 22);
        let dst = (SYNC_COPY, ACCESS_COPY_DEST, 23);
        let cuav = (SYNC_COMPUTE_SHADING, ACCESS_UNORDERED_ACCESS, 26);
        let csrv = (SYNC_COMPUTE_SHADING, ACCESS_SHADER_RESOURCE, 27);
        let csrc = (SYNC_COPY, ACCESS_COPY_SOURCE, 28);
        let cdst = (SYNC_COPY, ACCESS_COPY_DEST, 29);
        assert_eq!(submit(false, WHOLE, [target, common], [target, common], false), [0; 3]);
        assert_eq!(submit(true, first_two, [common, uav], [common, cuav], true), [26, 26, 0]);
        assert_eq!(submit(true, mip0, [uav, srv], [cuav, csrv], false), [27, 26, 0]);
        assert_eq!(submit(true, mip0, [srv, src], [csrv, csrc], false), [28, 26, 0]);
        assert_eq!(submit(true, mip1, [uav, dst], [cuav, cdst], true), [28, 29, 0]);
        assert_eq!(submit(true, mip0, [src, common], [csrc, common], false), [0, 29, 0]);
        assert_eq!(submit(true, mip1, [dst, common], [cdst, common], false), [0; 3]);
        assert_eq!(submit(false, WHOLE, [common, uav], [common, uav], true), [20; 3]);
        assert_eq!(submit(false, WHOLE, [uav, srv], [uav, srv], false), [21; 3]);
    }

    #[test]
    fn scoped_copy_waits_cover_both_buffers_and_leave_self_copies_global() {
        let src = std::ptr::without_provenance_mut(1);
        let dst = std::ptr::without_provenance_mut(2);
        let (before, n) = copy_scope(Wait::CopyBefore, src, Some(dst)).unwrap();
        let (after, m) = copy_scope(Wait::CopyAfter, src, Some(dst)).unwrap();
        assert_eq!((n, m), (2, 2));
        for (i, (resource, access)) in [(src, ACCESS_COPY_SOURCE), (dst, ACCESS_COPY_DEST)].into_iter().enumerate() {
            let (a, b) = (before[i], after[i]);
            assert_eq!((a.resource, b.resource), (resource, resource));
            assert_eq!((a.offset, a.size, b.offset, b.size), (0, u64::MAX, 0, u64::MAX));
            assert_eq!(a.sync, [SYNC_ALL, SYNC_COPY]);
            assert_eq!(b.sync, [SYNC_COPY, SYNC_ALL]);
            assert_eq!(a.access, [ACCESS_COMMON, access]);
            assert_eq!(b.access, [access, ACCESS_COMMON]);
            assert_eq!(compute_global_side(SYNC_COPY, access), (SYNC_COPY, access));
        }
        let (read, n) = copy_scope(Wait::CopyBefore, src, None).unwrap();
        assert_eq!((n, read[0].resource, read[0].access), (1, src, [ACCESS_COMMON, ACCESS_COPY_SOURCE]));
        for wait in [Wait::CopyBefore, Wait::CopyBetween, Wait::CopyAfter] {
            assert!(copy_scope(wait, src, Some(src)).is_none());
        }
    }

    #[test]
    fn prepended_common_upload_cannot_leave_all_before_a_narrow_title_barrier() {
        let resource = std::ptr::without_provenance_mut(1);
        let untouched = [1, 0, 0, 0, 0, 0];
        for layout in [LAYOUT_COMMON, 18] {
            for sub in [WHOLE, untouched] {
                // The helper and the title list share one ExecuteCommandLists.
                // Only mip 0 was copied, but layouts() can also name mip 1.
                let back = bracket_range(resource, sub, layout, ACCESS_COPY_DEST).map(|[_, from]| from);
                assert!(can_prepend_upload(back.as_slice(), true));
                let mut title = Read::default();
                let record = TextureRecord {
                    sync: [SYNC_PIXEL_SHADING, SYNC_RENDER_TARGET],
                    access: [ACCESS_SHADER_RESOURCE, ACCESS_RENDER_TARGET],
                    layout: [layout, LAYOUT_RENDER_TARGET],
                    resource: 1,
                    sub: untouched,
                    flags: 0,
                    _pad: 0,
                };
                title.push_texture(0, resource, &record, false);
                title.prepare_for_list(false);
                // The global copy wait must leave the title's narrow barrier
                // as the first texture barrier on this mip in the batch.
                let mut sequence = back.iter().chain(&title.textures)
                    .filter(|t| t.resource == resource && subresources_overlap(t.sub, untouched));
                let first = sequence.next().unwrap();
                assert_eq!(first.sync[0], SYNC_PIXEL_SHADING);
                assert!(!sync_covers(first.sync[0], SYNC_ALL));
                assert!(sequence.next().is_none());
            }
        }
    }

    #[test]
    fn scoped_barriers_default_off_and_follow_runtime_override() {
        let value = std::env::var("VODKA_SCOPED_BARRIERS").unwrap_or_default();
        assert_eq!(
            scoped_barriers(),
            matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes")
        );
    }

    #[test]
    fn twin_scoping_defaults_off_and_keeps_its_overrides() {
        // Unset: the wider switch decides (off by default).
        assert!(twin_scoped_for(None, || true));
        assert!(!twin_scoped_for(None, || false));
        // Asked by name: the wider switch is not consulted.
        for v in ["1", "on", "true", " TRUE ", "yes"] {
            assert!(twin_scoped_for(Some(v), || panic!("not consulted")), "{v:?}");
            assert!(twin_scoped_for(Some(v), || false), "{v:?} wins over the wider opt-out");
        }
        for v in ["0", "off", "false", "no", " Off "] {
            assert!(!twin_scoped_for(Some(v), || true), "{v:?}");
        }
        let asked = std::env::var("LARP_TWIN_SCOPED").ok();
        assert_eq!(scoped_twins(), twin_scoped_for(asked.as_deref(), scoped_barriers));
        if asked.is_none() && std::env::var_os("VODKA_SCOPED_BARRIERS").is_none() {
            assert!(!scoped_twins(), "both unset: off");
        }
    }

    #[test]
    fn scoped_upload_with_a_required_layout_return_stays_out_of_the_title_batch() {
        let resource = std::ptr::without_provenance_mut(1);
        for layout in [LAYOUT_COMMON, 18, 24, LAYOUT_COPY_DEST, 23, 29] {
            assert!(bracket_range(resource, WHOLE, layout, ACCESS_COPY_DEST).is_none());
        }
        let mip = [1, 0, 0, 0, 0, 0];
        let [to, back] = bracket_range(resource, mip, LAYOUT_GENERIC_READ, ACCESS_COPY_DEST).unwrap();
        assert_eq!(to.layout, [LAYOUT_GENERIC_READ, LAYOUT_COPY_DEST]);
        assert_eq!(back.layout, [LAYOUT_COPY_DEST, LAYOUT_GENERIC_READ]);
        assert_eq!(back.sub, mip);
        let (_, _, before) = side(LAYOUT_GENERIC_READ, ACCESS_SHADER_RESOURCE, SYNC_PIXEL_SHADING, false);
        assert!(!sync_covers(before, back.sync[1]));
        assert!(!can_prepend_upload(&[back], true));
        assert!(can_prepend_upload(&[back], false));
    }

    #[test]
    fn resting_scopes_preserve_common_undefined_and_queue_specific_layouts() {
        for scoped in [true, false] {
            assert_eq!(resting_scope(LAYOUT_UNDEFINED, scoped), (SYNC_NONE, ACCESS_NO_ACCESS));
            for layout in [LAYOUT_COMMON, LAYOUT_GENERIC_READ, 18, 19, 24, 25, 31] {
                assert_eq!(resting_scope(layout, scoped), (SYNC_ALL, ACCESS_COMMON));
            }
        }
        for (layout, sync, access) in [
            (LAYOUT_RENDER_TARGET, SYNC_RENDER_TARGET, ACCESS_RENDER_TARGET),
            (LAYOUT_DEPTH_STENCIL_WRITE, SYNC_DEPTH_STENCIL, ACCESS_DEPTH_STENCIL_WRITE | ACCESS_DEPTH_STENCIL_READ),
            (LAYOUT_DEPTH_STENCIL_READ, SYNC_DEPTH_STENCIL, ACCESS_DEPTH_STENCIL_READ),
            (LAYOUT_RESOLVE_SOURCE, SYNC_RESOLVE, ACCESS_RESOLVE_SOURCE),
            (LAYOUT_RESOLVE_DEST, SYNC_RESOLVE, ACCESS_RESOLVE_DEST),
            (LAYOUT_SHADER_RESOURCE, SYNC_ALL_SHADING, ACCESS_SHADER_RESOURCE),
            (LAYOUT_UNORDERED_ACCESS, SYNC_ALL_SHADING | SYNC_CLEAR_UAV, ACCESS_UNORDERED_ACCESS),
            (LAYOUT_COPY_DEST, SYNC_COPY, ACCESS_COPY_DEST),
            (LAYOUT_COPY_SOURCE, SYNC_COPY, ACCESS_COPY_SOURCE),
        ] {
            assert_eq!(resting_scope(layout, false), (SYNC_ALL, ACCESS_COMMON));
            assert_eq!(resting_scope(layout, true), (sync, access));
        }
        for layout in 20..=23 {
            let (sync, access) = resting_scope(layout, true);
            assert_eq!(access, texture_access_mask(layout));
            assert_eq!(compute_texture_side(sync, access, layout), (sync, access, layout + 6));
            assert_eq!(resting_scope(layout + 6, true), (sync, access));
        }
    }

    #[test]
    fn mutual_coverage_globals_keep_earliest_in_both_orders() {
        let a = Global { sync: [0x1000; 2], access: [ACCESS_UNORDERED_ACCESS; 2] };
        let b = Global { sync: [0x1080; 2], access: [ACCESS_UNORDERED_ACCESS; 2] };
        let mut ab = vec![a, b];
        dedup_globals_with(&mut ab, true);
        assert_eq!(ab, vec![a]);
        let mut ba = vec![b, a];
        dedup_globals_with(&mut ba, true);
        assert_eq!(ba, vec![b]);
    }

    #[test]
    fn card_copy_never_drains_all_stages_or_flushes_common_access() {
        use windows::Win32::Graphics::Direct3D12::{D3D12_BARRIER_ACCESS_COMMON, D3D12_BARRIER_SYNC_ALL};
        let src = 0x1000usize as *mut core::ffi::c_void;
        let dst = 0x2000usize as *mut core::ffi::c_void;
        for compute in [false, true] {
            for source in [None, Some(src)] {
                for (buffers, count) in [
                    card_copy_barriers_before(compute, source, dst, false),
                    card_copy_barriers_before(compute, source, dst, true),
                    card_copy_barriers_after(compute, source, dst),
                ] {
                    for barrier in &buffers[..count] {
                        for side in 0..2 {
                            assert_eq!(barrier.sync[side] & D3D12_BARRIER_SYNC_ALL.0 as u32, 0);
                            // COMMON is zero, not a flag that can be masked off.
                            assert_ne!(barrier.access[side], D3D12_BARRIER_ACCESS_COMMON.0 as u32);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn host_card_copies_bracket_every_copy_with_scoped_barriers() {
        let host = include_str!("host.rs");
        for name in ["card_constants_at", "card_srv_padded"] {
            let (_, tail) = host.split_once(&format!("fn {name}(")).unwrap();
            let (body, _) = tail.split_once("\n    }").unwrap();
            let (before, rest) = body.split_once("crate::barriers::card_copy_before(").unwrap();
            let (copies, after) = rest.split_once("crate::barriers::card_copy_after(").unwrap();
            assert!(copies.contains("CopyBufferRegion("), "{name}");
            assert!(!before.contains("CopyBufferRegion(") && !after.contains("CopyBufferRegion("), "{name}");
            for legacy in ["ResourceBarrier(", "uav_barrier_for", "order_uav_inputs", "SYNC_ALL"] {
                assert!(!body.contains(legacy), "{name} uses {legacy}");
            }
        }
    }

    #[test]
    fn card_copy_barriers_synchronize_source_and_slab_for_direct_and_compute_lists() {
        use windows::Win32::Graphics::Direct3D12::*;
        let src = 0x1000usize as *mut core::ffi::c_void;
        let dst = 0x2000usize as *mut core::ffi::c_void;
        let readable = (D3D12_BARRIER_ACCESS_CONSTANT_BUFFER | D3D12_BARRIER_ACCESS_SHADER_RESOURCE).0 as u32;
        // Anchor the 4-byte UAV counter and DATA_STATIC_WHILE_SET_AT_EXECUTE
        // descriptor scopes to the SDK independently of the local bit constants.
        let writer_access = (D3D12_BARRIER_ACCESS_UNORDERED_ACCESS | D3D12_BARRIER_ACCESS_COPY_DEST).0 as u32;
        let shading = D3D12_BARRIER_SYNC_ALL_SHADING.0 as u32;
        let dispatch = D3D12_BARRIER_SYNC_COMPUTE_SHADING.0 as u32;
        assert_eq!(SYNC_COPY, D3D12_BARRIER_SYNC_COPY.0 as u32);
        assert_eq!(ACCESS_COPY_SOURCE, D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32);

        for (compute, expected_shader_sync, expected_dst_read_sync) in [
            (false, shading, D3D12_BARRIER_SYNC_DRAW.0 as u32 | shading),
            (true, dispatch, dispatch),
        ] {
            let expected_writer_sync = expected_shader_sync | D3D12_BARRIER_SYNC_CLEAR_UNORDERED_ACCESS_VIEW.0 as u32 | SYNC_COPY;

            // Fresh slab + GPU shadow source: scoped buffer-writer -> COPY/COPY_SOURCE (no SYNC_ALL).
            let (before, n) = card_copy_barriers_before(compute, Some(src), dst, false);
            assert_eq!(n, 1);
            assert_eq!(before[0].resource, src);
            assert_eq!(before[0].sync, [expected_writer_sync, SYNC_COPY]);
            assert_eq!(before[0].access, [writer_access, ACCESS_COPY_SOURCE]);

            // Already-readable slab + GPU shadow source: both dst and src synchronized without SYNC_ALL.
            let (before, n) = card_copy_barriers_before(compute, Some(src), dst, true);
            assert_eq!(n, 2);
            assert_eq!(before[0].resource, dst);
            assert_eq!(before[0].sync, [expected_dst_read_sync, SYNC_COPY]);
            assert_eq!(before[0].access, [readable, ACCESS_COPY_DEST]);
            assert_eq!(before[1].resource, src);
            assert_eq!(before[1].sync, [expected_writer_sync, SYNC_COPY]);
            assert_eq!(before[1].access, [writer_access, ACCESS_COPY_SOURCE]);

            // Zero-pad-only fill (no shadow source): nothing before on fresh slab, only dst on reused slab.
            assert_eq!(card_copy_barriers_before(compute, None, dst, false).1, 0);
            let (before, n) = card_copy_barriers_before(compute, None, dst, true);
            assert_eq!(n, 1);
            assert_eq!(before[0].resource, dst);
            assert_eq!(before[0].sync, [expected_dst_read_sync, SYNC_COPY]);
            assert_eq!(before[0].access, [readable, ACCESS_COPY_DEST]);

            // After copy with shadow source: dst becomes readable and src gets WAR barrier for GPU buffer writers only.
            let (after, n) = card_copy_barriers_after(compute, Some(src), dst);
            assert_eq!(n, 2);
            assert_eq!(after[0].resource, dst);
            assert_eq!(after[0].sync, [SYNC_COPY, expected_dst_read_sync]);
            assert_eq!(after[0].access, [ACCESS_COPY_DEST, readable]);
            assert_eq!(after[1].resource, src);
            assert_eq!(after[1].sync, [SYNC_COPY, expected_writer_sync]);
            assert_eq!(after[1].access, [ACCESS_COPY_SOURCE, writer_access]);

            // After zero-pad-only copy: only dst transitions to shader readable.
            let (after, n) = card_copy_barriers_after(compute, None, dst);
            assert_eq!(n, 1);
            assert_eq!(after[0].resource, dst);
            assert_eq!(after[0].sync, [SYNC_COPY, expected_dst_read_sync]);
            assert_eq!(after[0].access, [ACCESS_COPY_DEST, readable]);
        }
    }
}

#[cfg(test)]
mod wave4_tests {
    use super::*;

    const DEPTH: usize = 0x1000;
    const OTHER: usize = 0x2000;
    const MIP1: [u32; 6] = [1, 1, 0, 1, 0, 1];

    /// One title call's twin entries, each from `from` to `to`, as
    /// [`Read::texture`] reads them; then the ledger's step and the copies
    /// into twins it leaves out. `copied` marks which twin copies actually
    /// executed (not gated out by `LARP_TWIN_ASKED_GATE` or skipped).
    fn call_with_copied(
        ledger: &mut TwinLedger,
        entries: &[(usize, u32, u32, [u32; 6], u32, bool)],
        copied: &[bool],
    ) -> Vec<bool> {
        let mut twins = 0;
        let steps: Vec<TwinStep> = entries
            .iter()
            .map(|&(depth, from, to, sub, flags, eligible)| {
                let twin = twin_barrier_actions(from, to, flags).1.map(|into| {
                    twins += 1;
                    (into, twins - 1)
                });
                TwinStep { depth, colour: depth + 1, eligible, layout: [from, to], sub, flags, twin }
            })
            .collect();
        let mut skip = vec![false; twins];
        ledger.step(&steps, copied, &mut skip);
        skip
    }

    fn call(ledger: &mut TwinLedger, entries: &[(usize, u32, u32, [u32; 6], u32, bool)]) -> Vec<bool> {
        let copied = vec![true; entries.len()];
        call_with_copied(ledger, entries, &copied)
    }

    fn one(ledger: &mut TwinLedger, from: u32, to: u32) -> Vec<bool> {
        call(ledger, &[(DEPTH, from, to, WHOLE, 0, true)])
    }

    const UAV: u32 = LAYOUT_UNORDERED_ACCESS;
    const SRV: u32 = LAYOUT_SHADER_RESOURCE;
    const DSR: u32 = LAYOUT_DEPTH_STENCIL_READ;
    const DSW: u32 = LAYOUT_DEPTH_STENCIL_WRITE;

    #[test]
    fn copy_batches_keep_direction_depth_twin_and_planes_apart() {
        let flat = |i| [i, 0, 0, 0, 0, 0];
        let mut copies = Vec::new();
        for into in [true, false] {
            for i in 0..6 {
                copies.push((into, 1, 2, flat(i)));
            }
        }
        let separate = [
            (false, 1, 2, flat(0)), (true, 1, 2, flat(1)),
            (true, 2, 2, flat(2)), (true, 2, 3, flat(3)),
            (true, 4, 5, flat(0)), (true, 4, 5, flat(1)),
        ];
        copies.extend(separate);
        compact_twin_copies(&mut copies, |depth, a, b| (a == b && depth != 4).then_some([3, 2, 1]));
        assert_eq!(copies[..2], [(true, 1, 2, WHOLE), (false, 1, 2, WHOLE)]);
        assert_eq!(copies[2..], separate);
    }

    #[test]
    fn direct_copies_join_only_complete_valid_one_plane_rectangles() {
        let shape = [3, 2, 1];
        let flat = |i| [i, 0, 0, 0, 0, 0];
        let row = |s| [0, 3, s, 1, 0, 1];
        assert_eq!(direct_range(shape, flat(4)), Some([1, 1, 1, 1, 0, 1]));
        assert_eq!(join_direct_copies(shape, row(0), row(1)), Some(WHOLE));
        assert_eq!(join_direct_copies(shape, flat(0), flat(1)), Some([0, 2, 0, 1, 0, 1]));
        assert_eq!(join_direct_copies(shape, flat(0), flat(3)), Some([0, 1, 0, 2, 0, 1]));
        for (a, b) in [(0, 0), (0, 2), (1, 0), (2, 3), (1, 5), (5, 6)] {
            assert_eq!(join_direct_copies(shape, flat(a), flat(b)), None);
        }
        for bad in [flat(6), [0, 1, 0, 0, 0, 1], [1, u32::MAX, 0, 1, 0, 1],
            [0, 1, 1, u32::MAX, 0, 1], [0, 1, 0, 1, 1, 1], [0, 1, 0, 1, 0, 2]] {
            assert_eq!(direct_range(shape, bad), None);
        }
        for shape in [[0, 1, 1], [1, 0, 1], [3, 2, 2], [u32::MAX, 2, 1]] {
            assert_eq!(direct_range(shape, WHOLE), None);
            assert_eq!(join_direct_copies(shape, row(0), row(1)), None);
        }
    }

    #[test]
    fn ledger_requires_the_same_colour_and_a_contained_range() {
        let mut ledger = TwinLedger::default();
        let shape = [4, 4, 1];
        ledger.synced(DEPTH, OTHER, [1, 2, 1, 2, 0, 1]);
        for i in 0..16 {
            let range = direct_range(shape, [i, 0, 0, 0, 0, 0]).unwrap();
            assert_eq!(ledger.covers_pair(DEPTH, OTHER, range), matches!(i, 5 | 6 | 9 | 10));
            assert!(!ledger.covers_pair(DEPTH, OTHER + 1, range));
        }
        assert!(!ledger.covers_pair(DEPTH, OTHER, WHOLE));
        assert!(!ledger.covers_pair(DEPTH, OTHER, [1, 2, 1, 2, 1, 1]));
        assert_eq!(one(&mut ledger, SRV, UAV), [false]);
    }

    #[test]
    fn out_of_band_writes_and_list_reset_break_even_whole_proofs() {
        for (id, epoch, uses) in [(2, 7, 9), (1, 8, 9), (1, 7, 10), (1, 8, 10)] {
            let mut list = ListLedger::default();
            list.begin(1, 7, 9);
            one(&mut list.twins, UAV, SRV);
            list.begin(id, epoch, uses);
            assert_eq!(one(&mut list.twins, SRV, UAV), [false]);
        }
        let mut list = ListLedger::default();
        list.begin(1, 7, 9);
        one(&mut list.twins, UAV, SRV);
        list.begin(1, 7, 9);
        assert_eq!(one(&mut list.twins, SRV, UAV), [true]);
    }

    #[test]
    fn write_capable_before_layout_or_access_never_reuses_a_proof() {
        for from in [DSW, LAYOUT_RENDER_TARGET, LAYOUT_COPY_DEST, LAYOUT_RESOLVE_DEST, LAYOUT_COMMON,
            18, 23, 24, 29, 0x7447] {
            let mut ledger = TwinLedger::default();
            one(&mut ledger, UAV, SRV);
            assert_eq!(one(&mut ledger, from, UAV), [false]);
            one(&mut ledger, UAV, SRV);
            one(&mut ledger, from, DSR);
            assert_eq!(one(&mut ledger, DSR, UAV), [false]);
        }
        let mut record = TextureRecord {
            layout: [SRV, UAV], sync: [SYNC_COMPUTE_SHADING; 2],
            access: [ACCESS_SHADER_RESOURCE, ACCESS_UNORDERED_ACCESS],
            resource: DEPTH, sub: WHOLE, flags: 0, _pad: 0,
        };
        assert!(ledger_access(&record));
        for access in [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_RENDER_TARGET, ACCESS_COPY_DEST,
            ACCESS_RESOLVE_DEST, ACCESS_UNORDERED_ACCESS, ACCESS_NO_ACCESS, ACCESS_COMMON, 0x4000_0000] {
            record.access[0] = access;
            assert!(!ledger_access(&record));
        }
        record.access[0] = ACCESS_SHADER_RESOURCE;
        record.sync[1] = SYNC_SPLIT;
        assert!(!ledger_access(&record));
        record.sync[1] = SYNC_COMPUTE_SHADING;
        record.flags = BARRIER_FLAG_DISCARD;
        assert!(!ledger_access(&record));
    }

    #[test]
    fn compute_downgrade_to_common_does_not_prove_a_read_only_pair() {
        for (compute, to, skip) in [(false, DSR, true), (true, DSR, false), (true, SRV, true)] {
            let mut read = Read::default();
            read.twin_steps.push(TwinStep {
                depth: DEPTH, colour: DEPTH + 1, eligible: true, layout: [UAV, to],
                sub: WHOLE, flags: 0, twin: Some((false, 0)),
            });
            read.prepare_for_list(compute);
            let mut ledger = TwinLedger::default();
            ledger.step(&read.twin_steps, &[true], &mut [false]);
            assert_eq!(one(&mut ledger, to, UAV), [skip]);
        }
    }

    #[test]
    fn discards_end_only_their_own_pairs_proofs_where_memory_is_their_own() {
        // Nothing discarded: every proof stands.
        for (versioned, pooled) in [(false, false), (true, false), (true, true)] {
            assert_eq!(twin_discard_scope(0, versioned, pooled), TwinDiscard::Untouched);
        }
        // Per-pair proofs and memory of its own: only the discarded
        // textures' pairs are forgotten.
        assert_eq!(twin_discard_scope(1, true, false), TwinDiscard::Named);
        assert_eq!(twin_discard_scope(3, true, false), TwinDiscard::Named);
        // An alias-pooled texture may share memory with a depth texture or
        // twin; without per-pair proofs there is no narrower scope: all.
        assert_eq!(twin_discard_scope(1, true, true), TwinDiscard::Every);
        assert_eq!(twin_discard_scope(1, false, false), TwinDiscard::Every);
        assert_eq!(twin_discard_scope(2, false, true), TwinDiscard::Every);
    }

    #[test]
    fn copy_into_twin_comes_back_after_each_kind_of_depth_write() {
        // Each layout the depth texture is written in (a depth target or
        // clear, a copy's or resolve's destination, COMMON) and a discard
        // in a read layout end the proof: the next copy in runs.
        for (to, flags) in [
            (DSW, 0),
            (LAYOUT_COPY_DEST, 0),
            (LAYOUT_RESOLVE_DEST, 0),
            (LAYOUT_COMMON, 0),
            (LAYOUT_RENDER_TARGET, 0),
            (SRV, BARRIER_FLAG_DISCARD),
        ] {
            let mut ledger = TwinLedger::default();
            assert_eq!(one(&mut ledger, UAV, SRV), [false]);
            assert_eq!(one(&mut ledger, SRV, UAV), [true], "clean: the copy in is left out");
            assert_eq!(one(&mut ledger, UAV, SRV), [false]);
            call(&mut ledger, &[(DEPTH, SRV, to, WHOLE, flags, true)]);
            assert!(!ledger.covers_pair(DEPTH, DEPTH + 1, WHOLE), "-> {to} flags {flags}");
            assert_eq!(one(&mut ledger, to, UAV), [false], "written: the copy in runs ({to})");
        }
    }

    #[test]
    fn pairs_are_tracked_apart_and_stencil_ranges_prove_nothing() {
        let mut ledger = TwinLedger::default();
        // Two depth textures proved; a write to one leaves the other's proof.
        call(&mut ledger, &[(DEPTH, UAV, SRV, WHOLE, 0, true), (OTHER, UAV, SRV, WHOLE, 0, true)]);
        call(&mut ledger, &[(OTHER, SRV, DSW, WHOLE, 0, true)]);
        assert!(ledger.covers_pair(DEPTH, DEPTH + 1, WHOLE));
        assert!(!ledger.covers_pair(OTHER, OTHER + 1, WHOLE));
        assert_eq!(
            call(&mut ledger, &[(DEPTH, SRV, UAV, WHOLE, 0, true), (OTHER, DSW, UAV, WHOLE, 0, true)]),
            [true, false]
        );
        // A stencil plane's twin copied through a buffer: a range of it is
        // no proof (`Twin::copies_keep_pair`), only the whole texture.
        let mut ledger = TwinLedger::default();
        call(&mut ledger, &[(DEPTH, UAV, SRV, MIP1, 0, false)]);
        assert!(!ledger.covers_pair(DEPTH, DEPTH + 1, MIP1));
        assert_eq!(call(&mut ledger, &[(DEPTH, SRV, UAV, MIP1, 0, false)]), [false]);
        call(&mut ledger, &[(DEPTH, UAV, SRV, WHOLE, 0, true)]);
        assert_eq!(call(&mut ledger, &[(DEPTH, SRV, UAV, WHOLE, 0, true)]), [true]);
    }

    #[test]
    fn copy_into_twin_left_out_only_behind_read_only_layouts_since_the_copy_out() {
        let mut ledger = TwinLedger::default();
        // The first copy in: nothing proved.
        assert_eq!(one(&mut ledger, DSW, UAV), [false]);
        // Out of UAV into a read layout: the copy out (never left out)
        // proves the pair.
        assert_eq!(one(&mut ledger, UAV, SRV), [false]);
        assert!(ledger.covers_pair(DEPTH, DEPTH + 1, WHOLE));
        // Read layouts only (a depth test that reads, copies out): kept.
        assert!(one(&mut ledger, SRV, DSR).is_empty());
        assert!(one(&mut ledger, DSR, LAYOUT_COPY_SOURCE).is_empty());
        assert!(one(&mut ledger, LAYOUT_COPY_SOURCE, 21).is_empty());
        // Back into UAV: the copy in would copy what the twin holds.
        assert_eq!(one(&mut ledger, 21, UAV), [true]);
        // In UAV the shaders write the twin: forgotten.
        assert!(!ledger.covers_pair(DEPTH, DEPTH + 1, WHOLE));
        // Out (copied, proved), written as depth, back in: copied.
        assert_eq!(one(&mut ledger, UAV, SRV), [false]);
        assert!(one(&mut ledger, SRV, DSW).is_empty());
        assert_eq!(one(&mut ledger, DSW, UAV), [false]);
    }

    #[test]
    fn any_layout_that_may_write_or_discard_forgets_the_texture() {
        for (from, to, flags) in [
            (SRV, DSW, 0),
            (SRV, LAYOUT_COMMON, 0),
            (SRV, 18, 0),
            (SRV, 24, 0),
            (SRV, LAYOUT_COPY_DEST, 0),
            (SRV, LAYOUT_RENDER_TARGET, 0),
            (SRV, LAYOUT_RESOLVE_DEST, 0),
            (SRV, LAYOUT_UNDEFINED, 0),
            (LAYOUT_UNDEFINED, SRV, 0),
            (SRV, DSR, BARRIER_FLAG_DISCARD),
            (SRV, 0x7777, 0),
        ] {
            let mut ledger = TwinLedger::default();
            one(&mut ledger, UAV, SRV);
            assert!(ledger.covers_pair(DEPTH, DEPTH + 1, WHOLE));
            call(&mut ledger, &[(DEPTH, from, to, WHOLE, flags, true)]);
            assert!(!ledger.covers_pair(DEPTH, DEPTH + 1, WHOLE), "{from} -> {to} flags {flags} must forget");
            assert_eq!(one(&mut ledger, SRV, UAV), [false]);
        }
        // A copy out into a layout that writes proves nothing.
        let mut ledger = TwinLedger::default();
        one(&mut ledger, UAV, DSW);
        assert_eq!(one(&mut ledger, DSW, UAV), [false]);
        // A discarded copy out is no copy, and forgets.
        let mut ledger = TwinLedger::default();
        one(&mut ledger, UAV, SRV);
        call(&mut ledger, &[(DEPTH, UAV, SRV, WHOLE, BARRIER_FLAG_DISCARD, true)]);
        assert_eq!(one(&mut ledger, SRV, UAV), [false]);
    }

    #[test]
    fn ranges_twice_named_and_unproved_twins_never_skip() {
        // A range is covered by itself or by the whole texture, not the
        // other way; other textures are their own.
        let mut ledger = TwinLedger::default();
        call(&mut ledger, &[(DEPTH, UAV, SRV, MIP1, 0, true)]);
        assert_eq!(one(&mut ledger, SRV, UAV), [false]);
        let mut ledger = TwinLedger::default();
        one(&mut ledger, UAV, SRV);
        call(&mut ledger, &[(OTHER, SRV, DSW, WHOLE, 0, true)]);
        assert_eq!(call(&mut ledger, &[(DEPTH, SRV, UAV, MIP1, 0, true)]), [true]);
        // The texture named twice in one call: no skip, forgotten.
        let mut ledger = TwinLedger::default();
        one(&mut ledger, UAV, SRV);
        let skip = call(&mut ledger, &[(DEPTH, SRV, UAV, MIP1, 0, true), (DEPTH, SRV, DSR, [0, 1, 0, 1, 0, 1], 0, true)]);
        assert_eq!(skip, [false]);
        assert!(!ledger.covers_pair(DEPTH, DEPTH + 1, MIP1));
        // A twin whose copies of the range may not run (a stencil plane's
        // range) proves nothing and forgets.
        let mut ledger = TwinLedger::default();
        call(&mut ledger, &[(DEPTH, UAV, SRV, MIP1, 0, false)]);
        assert_eq!(call(&mut ledger, &[(DEPTH, SRV, UAV, MIP1, 0, false)]), [false]);
        one(&mut ledger, UAV, SRV);
        call(&mut ledger, &[(DEPTH, SRV, DSR, MIP1, 0, false)]);
        assert_eq!(one(&mut ledger, DSR, UAV), [false]);
    }

    #[test]
    fn discards_end_the_ledgers_proofs_as_they_end_the_hosts() {
        let proved = || {
            let mut ledger = TwinLedger::default();
            call(&mut ledger, &[(DEPTH, UAV, SRV, WHOLE, 0, true), (OTHER, UAV, SRV, WHOLE, 0, true)]);
            assert!(ledger.covers_pair(DEPTH, DEPTH + 1, WHOLE) && ledger.covers_pair(OTHER, OTHER + 1, WHOLE));
            ledger
        };
        // A call discarding nothing keeps every proof.
        let mut ledger = proved();
        ledger.discards(&[], twin_discard_scope(0, true, false));
        assert!(ledger.covers_pair(DEPTH, DEPTH + 1, WHOLE) && ledger.covers_pair(OTHER, OTHER + 1, WHOLE));
        // A texture of memory of its own: only its own proof ends (here an
        // unrelated texture: none).
        let mut ledger = proved();
        ledger.discards(&[0x9000], twin_discard_scope(1, true, false));
        assert!(ledger.covers_pair(DEPTH, DEPTH + 1, WHOLE) && ledger.covers_pair(OTHER, OTHER + 1, WHOLE));
        ledger.discards(&[DEPTH], twin_discard_scope(1, true, false));
        assert!(!ledger.covers_pair(DEPTH, DEPTH + 1, WHOLE) && ledger.covers_pair(OTHER, OTHER + 1, WHOLE));
        // An alias-pooled texture of another call (no twin named), or no
        // per-pair proofs: it may share a depth texture's memory, so every
        // proof ends and the next copy into each twin runs.
        for (versioned, pooled) in [(true, true), (false, false)] {
            let mut ledger = proved();
            ledger.discards(&[0x9000], twin_discard_scope(1, versioned, pooled));
            assert!(ledger.clean.is_empty(), "versioned {versioned} pooled {pooled}");
            assert_eq!(
                call(&mut ledger, &[(DEPTH, SRV, UAV, WHOLE, 0, true), (OTHER, SRV, UAV, WHOLE, 0, true)]),
                [false, false]
            );
        }
    }

    #[test]
    fn repeated_depth_twin_round_trips_skip_only_behind_read_only_layouts() {
        // The pattern the zone counts: a depth texture into UAV and back to
        // be read, several times in one list. Each round trip after the
        // first copy out skips its copy in while the texture was only read
        // between; a depth write in between brings the copy back.
        let mut ledger = TwinLedger::default();
        assert_eq!(one(&mut ledger, DSW, UAV), [false]);
        let mut skipped = 0;
        for _ in 0..4 {
            assert_eq!(one(&mut ledger, UAV, SRV), [false], "the copy out is never left out");
            assert!(one(&mut ledger, SRV, DSR).is_empty());
            let skip = one(&mut ledger, DSR, UAV);
            skipped += usize::from(skip == [true]);
        }
        assert_eq!(skipped, 4);
        assert_eq!(one(&mut ledger, UAV, SRV), [false]);
        assert!(one(&mut ledger, SRV, DSW).is_empty());
        assert_eq!(one(&mut ledger, DSW, UAV), [false]);
    }

    #[test]
    fn gated_twin_out_never_marks_pair_clean_while_executed_twin_out_does() {
        // LARP_TWIN_ASKED_GATE skipped twin_out (`copied = false`): the pair
        // must NOT be marked clean, so once a UAV is created later the next
        // SRV -> UAV (`twin_in`) still executes.
        let mut ledger = TwinLedger::default();
        assert_eq!(call_with_copied(&mut ledger, &[(DEPTH, UAV, SRV, WHOLE, 0, true)], &[false]), [false]);
        assert!(!ledger.covers_pair(DEPTH, DEPTH + 1, WHOLE));
        assert!(one(&mut ledger, SRV, DSR).is_empty());
        assert_eq!(one(&mut ledger, DSR, UAV), [false]);

        // Once the twin is asked and twin_out actually runs (`copied = true`),
        // read-only barriers keep the proof and the next twin_in is skipped.
        assert_eq!(call_with_copied(&mut ledger, &[(DEPTH, UAV, SRV, WHOLE, 0, true)], &[true]), [false]);
        assert!(ledger.covers_pair(DEPTH, DEPTH + 1, WHOLE));
        assert!(one(&mut ledger, SRV, DSR).is_empty());
        assert_eq!(one(&mut ledger, DSR, UAV), [true]);
        assert!(!ledger.covers_pair(DEPTH, DEPTH + 1, WHOLE));

        // Mixed batch: only the texture whose colour twin_out actually copied
        // is marked clean; the gated-out texture stays dirty.
        let mut ledger = TwinLedger::default();
        assert_eq!(
            call_with_copied(
                &mut ledger,
                &[(DEPTH, UAV, SRV, WHOLE, 0, true), (OTHER, UAV, SRV, WHOLE, 0, true)],
                &[true, false],
            ),
            [false, false]
        );
        assert!(ledger.covers_pair(DEPTH, DEPTH + 1, WHOLE));
        assert!(!ledger.covers_pair(OTHER, OTHER + 1, WHOLE));
        assert_eq!(
            call_with_copied(
                &mut ledger,
                &[(DEPTH, SRV, UAV, WHOLE, 0, true), (OTHER, SRV, UAV, WHOLE, 0, true)],
                &[false, true],
            ),
            [true, false]
        );
    }

    #[test]
    fn twin_in_never_marks_pair_clean_whether_executed_or_gated() {
        for copied in [false, true] {
            let mut ledger = TwinLedger::default();
            assert_eq!(call_with_copied(&mut ledger, &[(DEPTH, SRV, UAV, WHOLE, 0, true)], &[copied]), [false]);
            assert!(!ledger.covers_pair(DEPTH, DEPTH + 1, WHOLE));
            // Even a repeated SRV -> UAV must not skip after entering UAV.
            assert_eq!(call_with_copied(&mut ledger, &[(DEPTH, SRV, UAV, WHOLE, 0, true)], &[copied]), [false]);
        }
    }

    #[test]
    fn list_ledger_clear_drops_proofs_and_identity() {
        let mut list = ListLedger::default();
        list.begin(4, 10, 20);
        one(&mut list.twins, UAV, SRV);
        assert!(list.twins.covers_pair(DEPTH, DEPTH + 1, WHOLE));
        list.clear();
        assert!(!list.twins.covers_pair(DEPTH, DEPTH + 1, WHOLE));
        assert_eq!((list.id, list.epoch, list.uses), (0, 0, 0));
    }

    #[test]
    fn collapse_never_drops_a_repeated_split_half() {
        let begin = texture([SYNC_PIXEL_SHADING, SYNC_SPLIT], [ACCESS_SHADER_RESOURCE; 2], [LAYOUT_GENERIC_READ; 2], 0);
        assert!(begin.ordering_boundary());
        assert!(!repeats_earlier(&[begin, begin], 1));
        let end = texture([SYNC_SPLIT, SYNC_PIXEL_SHADING], [ACCESS_SHADER_RESOURCE; 2], [LAYOUT_GENERIC_READ; 2], 0);
        assert!(!repeats_earlier(&[end, end], 1));
        // NO_ACCESS repeats are boundaries too.
        let none = texture([SYNC_PIXEL_SHADING; 2], [ACCESS_NO_ACCESS; 2], [LAYOUT_GENERIC_READ; 2], 0);
        assert!(!repeats_earlier(&[none, none], 1));
        let (mut g, mut t) = (vec![], vec![begin, begin, end, end]);
        assert_eq!(refine_call(&mut g, &mut t, true, true), [0, 0]);
        assert_eq!(t.len(), 4, "every split half stays, deep or collapsed");
        // An ordinary exact repeat still collapses.
        let read = texture([SYNC_PIXEL_SHADING; 2], [ACCESS_SHADER_RESOURCE; 2], [LAYOUT_GENERIC_READ, SRV], 0);
        let stay = texture([SYNC_COMPUTE_SHADING; 2], [ACCESS_UNORDERED_ACCESS; 2], [UAV; 2], 0);
        assert!(!repeats_earlier(&[read, read], 1), "a layout change is no repeat");
        assert!(repeats_earlier(&[stay, stay], 1));
    }

    #[test]
    fn deep_barriers_never_leave_out_a_depth_twin_entry() {
        // Every entry that copies between a depth texture and its twin
        // changes the host layout or names any access on the twin's side
        // (COMMON): deep and collapse leave it in place.
        for (from, to) in [(SRV, UAV), (DSR, UAV), (UAV, SRV), (UAV, DSR), (LAYOUT_COMMON, UAV), (UAV, LAYOUT_COMMON)] {
            assert!(twin_barrier_actions(from, to, 0).1.is_some(), "{from} -> {to}");
            let [before, after] = [from, to].map(|layout| {
                side(layout, if unordered_layout(layout) { ACCESS_UNORDERED_ACCESS } else { ACCESS_SHADER_RESOURCE }, SYNC_COMPUTE_SHADING, true)
            });
            let entry = Texture {
                sync: [before.2, after.2],
                access: [before.1, after.1],
                layout: [before.0, after.0],
                resource: 0x40 as *mut _,
                sub: WHOLE,
                flags: 0,
            };
            assert!(!texture_orders_nothing(&entry), "{from} -> {to}");
            let (mut g, mut t) = (vec![], vec![entry, entry]);
            refine_call(&mut g, &mut t, true, false);
            assert_eq!(t.len(), 2);
        }
    }

    #[test]
    fn the_ledger_starts_over_past_its_pairs() {
        let mut ledger = TwinLedger::default();
        for depth in 0..LEDGER_PAIRS {
            ledger.synced(depth, depth + 1, WHOLE);
        }
        assert!(ledger.covers_pair(0, 0 + 1, WHOLE));
        ledger.synced(LEDGER_PAIRS, LEDGER_PAIRS + 1, WHOLE);
        assert!(!ledger.covers_pair(0, 0 + 1, WHOLE));
        assert!(ledger.covers_pair(LEDGER_PAIRS, LEDGER_PAIRS + 1, WHOLE));
        ledger.synced(LEDGER_PAIRS, LEDGER_PAIRS + 1, MIP1);
        assert_eq!(ledger.clean.len(), 1, "a covered range adds nothing");
    }

    fn texture(sync: [u32; 2], access: [u32; 2], layout: [u32; 2], flags: u32) -> Texture {
        Texture { sync, access, layout, resource: 0x40 as *mut _, sub: WHOLE, flags }
    }

    #[test]
    fn only_one_stage_read_to_read_barriers_order_nothing() {
        let read = [ACCESS_SHADER_RESOURCE; 2];
        let generic = [LAYOUT_GENERIC_READ; 2];
        for stage in [SYNC_PIXEL_SHADING, SYNC_COMPUTE_SHADING, SYNC_COPY, SYNC_DEPTH_STENCIL, SYNC_VERTEX_SHADING] {
            assert!(texture_orders_nothing(&texture([stage; 2], read, generic, 0)));
            assert!(orders_nothing([stage; 2], [ACCESS_CONSTANT_BUFFER, ACCESS_SHADER_RESOURCE]));
        }
        assert!(texture_orders_nothing(&texture([SYNC_DEPTH_STENCIL; 2], [ACCESS_DEPTH_STENCIL_READ; 2], [DSR; 2], 0)));
        // Two stages chain one's work to the other's; aggregates and
        // several stages may be reached by a later wait in part.
        for sync in [
            [SYNC_PIXEL_SHADING, SYNC_COMPUTE_SHADING],
            [SYNC_PIXEL_SHADING | SYNC_COPY; 2],
            [SYNC_ALL_SHADING; 2],
            [SYNC_ALL; 2],
            [SYNC_DRAW; 2],
            [0x2000; 2],
            [SYNC_NONE; 2],
            [SYNC_PIXEL_SHADING | SYNC_SPLIT; 2],
        ] {
            assert!(!orders_nothing(sync, read), "{sync:?}");
        }
        // Writes, any access and no access order.
        for access in [
            [ACCESS_SHADER_RESOURCE, ACCESS_UNORDERED_ACCESS],
            [ACCESS_UNORDERED_ACCESS; 2],
            [ACCESS_COMMON; 2],
            [ACCESS_NO_ACCESS; 2],
            [ACCESS_COPY_DEST; 2],
            [ACCESS_SHADER_RESOURCE, ACCESS_DEPTH_STENCIL_WRITE],
        ] {
            assert!(!orders_nothing([SYNC_PIXEL_SHADING; 2], access), "{access:?}");
        }
        // A layout change, UNDEFINED, a discard: kept.
        assert!(!texture_orders_nothing(&texture([SYNC_PIXEL_SHADING; 2], read, [LAYOUT_GENERIC_READ, SRV], 0)));
        assert!(!texture_orders_nothing(&texture([SYNC_PIXEL_SHADING; 2], read, [LAYOUT_UNDEFINED; 2], 0)));
        assert!(!texture_orders_nothing(&texture([SYNC_PIXEL_SHADING; 2], read, generic, BARRIER_FLAG_DISCARD)));
    }

    #[test]
    fn refining_a_call_leaves_out_only_no_ops_and_exact_repeats() {
        let noop = texture([SYNC_COPY; 2], [ACCESS_COPY_SOURCE; 2], [LAYOUT_COPY_SOURCE; 2], 0);
        let change = texture([SYNC_RENDER_TARGET, SYNC_PIXEL_SHADING], [ACCESS_RENDER_TARGET, ACCESS_SHADER_RESOURCE], [LAYOUT_RENDER_TARGET, SRV], 0);
        let mut uav = texture([SYNC_COMPUTE_SHADING; 2], [ACCESS_UNORDERED_ACCESS; 2], [UAV; 2], 0);
        uav.resource = 0x80 as *mut _;
        let noop_global = Global { sync: [SYNC_PIXEL_SHADING; 2], access: [ACCESS_SHADER_RESOURCE; 2] };
        let full = FULL;
        let start = || (vec![noop_global, full], vec![noop, change, uav, uav]);
        // Both off: untouched.
        let (mut g, mut t) = start();
        assert_eq!(refine_call(&mut g, &mut t, false, false), [0, 0]);
        assert_eq!((g.len(), t.len()), (2, 4));
        // Deep: the read-to-read no-ops go.
        let (mut g, mut t) = start();
        assert_eq!(refine_call(&mut g, &mut t, true, false), [2, 0]);
        assert_eq!(g, [full]);
        assert_eq!(t.len(), 3);
        assert!(same_texture_barrier(&t[0], &change));
        // Collapse: the repeated UAV wait goes, the first stays.
        let (mut g, mut t) = start();
        assert_eq!(refine_call(&mut g, &mut t, false, true), [0, 1]);
        assert_eq!(t.len(), 3);
        assert!(same_texture_barrier(&t[2], &uav));
        // A layout change is never a repeat, nor a barrier behind another
        // that changes its texture's layout.
        let mut t = vec![change, change];
        assert!(!repeats_earlier(&t, 1));
        let mut leave = texture([SYNC_COMPUTE_SHADING, SYNC_PIXEL_SHADING], [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE], [UAV, SRV], 0);
        leave.resource = uav.resource;
        t = vec![uav, leave, uav];
        assert!(!repeats_earlier(&t, 2));
        // Another texture's barriers between do not matter.
        assert!(repeats_earlier(&[uav, change, uav], 2));
        let mut other = uav;
        other.sub = MIP1;
        assert!(!repeats_earlier(&[uav, other], 1));
    }

    #[test]
    fn wave4_switches_leave_discard_zero_auto_and_twin_read_layouts_exact() {
        // `LARP_DISCARD_ZERO` defaults to `Auto` (pooled textures only)
        // whatever Wave 4 does.
        assert_eq!(parse_discard_zero_mode(None), DiscardZeroMode::Auto);
        for layout in [1, 5, 6, 7, 9, 11, 19, 21, 22, 25, 27, 28] {
            assert!(twin_read_only_layout(layout), "{layout}");
        }
        for layout in [0, 2, 3, 4, 8, 10, 18, 20, 23, 24, 26, 29, 31, LAYOUT_UNDEFINED, 12, 100] {
            assert!(!twin_read_only_layout(layout), "{layout}");
        }
    }
}
