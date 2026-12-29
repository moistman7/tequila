// Adapted from larp-more-better v0.9.0, GPL-3.0-or-later
//! Temporal reservoirs, world-space light cells and radiance cache, per viewport.
use super::{
    camera::{Frame, Lens},
    gpu,
    lights::{PC_LIGHT_BYTES, PcLightRecord},
    radiance_cache::{self, ENTRIES},
    reservoir::{self, GiReservoir, LIGHT_CELLS, LIGHTS_PER_CELL, LightReservoir},
    scene::PtSceneMetaCbv,
};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use windows::Win32::Graphics::Direct3D12::*;
const FIRST_REUSE_UAV: u32 = reservoir::SCENE_ROOT_PARAMETER_START;
const META_BYTES: u64 = 512;
const CELL_GRID: [i32; 3] = [64, 64, 16];
const CELL_WIDTH: f32 = 8.0;
const CELL_RESERVOIRS: u64 = LIGHT_CELLS as u64 * LIGHTS_PER_CELL as u64;
const ANCHOR_STEP: f64 = 256.0;
const ANCHOR_REACH: f64 = 1024.0;
const CUT_DISTANCE: f64 = 10.0;
const CUT_FACING: f32 = 0.5;
const RELIT_FACING: f32 = 0.995;
const RELIT_RATIO: f32 = 1.5;
const LONGEST_GAP: u64 = 8;
const NEW_LIGHT: u32 = 1 << 31;
const GONE: u32 = u32::MAX;
const FOLLOWED_LIGHT_MOVE: f32 = 2.0;
const STILL_LIGHT_MOVE: f32 = 0.05;
const STILL_LIGHT_POWER: f32 = 0.1;
const MOST_DISTURBED: usize = 128;
const ALL_DISTURBED: u32 = 1;
const _: () = assert!(CELL_GRID[0] * CELL_GRID[1] * CELL_GRID[2] == LIGHT_CELLS as i32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Mode {
    pub(super) reservoirs: bool,
    pub(super) cache: bool,
}

impl Mode {
    pub(super) const OFF: Self = Self {
        reservoirs: false,
        cache: false,
    };

    pub(super) fn asked() -> Self {
        Self {
            reservoirs: reservoir::pt_reservoirs_enabled(),
            cache: radiance_cache::pt_radiance_cache_enabled(),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum Reset {
    First,
    Epoch,
    Lost,
    Switched,
    Resized,
    Rebased,
    Stalled,
    Cut,
    Relit,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(super) enum Stage {
    ClearCache,
    LightCells,
    InitialPath,
    TemporalGi,
    SpatialGi,
    ResolveCache,
    WriteGi,
}

const STAGES: [Stage; 7] = [
    Stage::ClearCache,
    Stage::LightCells,
    Stage::InitialPath,
    Stage::TemporalGi,
    Stage::SpatialGi,
    Stage::ResolveCache,
    Stage::WriteGi,
];

const KERNELS: [&[u8]; 10] = [
    include_bytes!("../../../shaders/pt/pt_reuse_cache_clear.dxil"),
    include_bytes!("../../../shaders/pt/pt_reuse_cells.dxil"),
    include_bytes!("../../../shaders/pt/pt_reuse_initial_r.dxil"),
    include_bytes!("../../../shaders/pt/pt_reuse_initial_c.dxil"),
    include_bytes!("../../../shaders/pt/pt_reuse_initial_rc.dxil"),
    include_bytes!("../../../shaders/pt/pt_reuse_temporal.dxil"),
    include_bytes!("../../../shaders/pt/pt_reuse_spatial.dxil"),
    include_bytes!("../../../shaders/pt/pt_reuse_cache_resolve.dxil"),
    include_bytes!("../../../shaders/pt/pt_reuse_write_r.dxil"),
    include_bytes!("../../../shaders/pt/pt_reuse_write_c.dxil"),
];

const KERNEL_NAMES: [&str; KERNELS.len()] = [
    "pt_reuse_cache_clear",
    "pt_reuse_cells",
    "pt_reuse_initial_r",
    "pt_reuse_initial_c",
    "pt_reuse_initial_rc",
    "pt_reuse_temporal",
    "pt_reuse_spatial",
    "pt_reuse_cache_resolve",
    "pt_reuse_write_r",
    "pt_reuse_write_c",
];

pub(super) fn live_shaders() -> impl Iterator<Item = (&'static str, &'static [u8])> {
    KERNEL_NAMES.into_iter().zip(KERNELS)
}

impl Stage {
    fn runs(self, mode: Mode, clears_cache: bool) -> bool {
        match self {
            Self::ClearCache => mode.cache && clears_cache,
            Self::LightCells | Self::TemporalGi | Self::SpatialGi => mode.reservoirs,
            Self::ResolveCache => mode.cache,
            Self::InitialPath | Self::WriteGi => true,
        }
    }

    fn kernel(self, mode: Mode) -> usize {
        match self {
            Self::ClearCache => 0,
            Self::LightCells => 1,
            Self::InitialPath if !mode.cache => 2,
            Self::InitialPath if !mode.reservoirs => 3,
            Self::InitialPath => 4,
            Self::TemporalGi => 5,
            Self::SpatialGi => 6,
            Self::ResolveCache => 7,
            Self::WriteGi if mode.reservoirs => 8,
            Self::WriteGi => 9,
        }
    }

    fn groups(self, size: [u32; 2], mode: Mode) -> [u32; 3] {
        let size = match self {
            Self::InitialPath | Self::TemporalGi | Self::SpatialGi if mode.reservoirs => {
                super::camera::trace_size(size)
            }
            _ => size,
        };
        match self {
            Self::ClearCache | Self::ResolveCache => [1024, (ENTRIES / 64).div_ceil(1024), 1],
            Self::LightCells => [(CELL_RESERVOIRS / 64) as u32, 1, 1],
            _ => [size[0].div_ceil(8), size[1].div_ceil(8), 1],
        }
    }
}
type Sizes = [u64; 4];
const NO_BUFFERS: Sizes = [0; 4];
const RESERVOIRS: usize = 0;
const CACHE: usize = 1;
const PATH: usize = 2;

fn wanted(mode: Mode, size: [u32; 2]) -> [Sizes; 3] {
    let pixels = u64::from(size[0]) * u64::from(size[1]);
    let [w, h] = super::camera::trace_size(size);
    let traced = u64::from(w) * u64::from(h);
    let gi = (traced + 1) * size_of::<GiReservoir>() as u64;
    let cells = (CELL_RESERVOIRS + 1) * size_of::<LightReservoir>() as u64;
    let [keys, accumulated, resolved] = radiance_cache::BUFFER_SIZES;
    let pick = |on: bool, sizes: Sizes| if on { sizes } else { NO_BUFFERS };
    [
        pick(mode.reservoirs, [gi, gi, cells, cells]),
        pick(mode.cache, [keys + 8, accumulated, resolved, 0]),
        [
            if mode.reservoirs {
                traced * 4
            } else if mode.cache {
                pixels * 4
            } else {
                0
            },
            0,
            0,
            0,
        ],
    ]
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Camera {
    pub(super) eye: [f32; 3],
    pub(super) lens: Lens,
}

#[derive(Clone, Copy)]
struct Past {
    serial: u32,
    index: u32,
    epoch: u64,
    lost: u64,
    switch: [u64; 2],
    size: [u32; 2],
    frame: u64,
    anchor: [f64; 3],
    camera: Camera,
    sun: [[f32; 3]; 2],
    first_cell: [i32; 3],
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

fn cosine(a: [f32; 3], b: [f32; 3]) -> f32 {
    dot(a, b) / (dot(a, a) * dot(b, b)).sqrt()
}

fn relit(before: [[f32; 3]; 2], after: [[f32; 3]; 2]) -> bool {
    let [was, is] = [before, after].map(|[to_sun, color]| {
        if dot(to_sun, to_sun) > 0.5 {
            color.iter().sum::<f32>()
        } else {
            0.0
        }
    });
    if was <= 0.0 && is <= 0.0 {
        return false;
    }
    was.max(is) > RELIT_RATIO * was.min(is) || cosine(before[0], after[0]) < RELIT_FACING
}

impl Past {
    fn eye(&self) -> [f64; 3] {
        self.camera.eye.map(f64::from)
    }

    fn anchored_eye(&self) -> [f32; 3] {
        let eye = self.eye();
        std::array::from_fn(|axis| (eye[axis] - self.anchor[axis]) as f32)
    }

    fn was_cut(&self, next: &Self) -> bool {
        let (from, to) = (self.eye(), next.eye());
        let apart: f64 = from.iter().zip(to).map(|(a, b)| (a - b) * (a - b)).sum();
        let facing = cosine(self.camera.lens.rays[2], next.camera.lens.rays[2]);
        !(apart <= CUT_DISTANCE * CUT_DISTANCE) || !(facing >= CUT_FACING)
    }

    fn reset_for(past: Option<&Self>, next: &Self, part: usize) -> Option<Reset> {
        let Some(past) = past else {
            return Some(Reset::First);
        };
        [
            (past.epoch != next.epoch, Reset::Epoch),
            (past.lost != next.lost, Reset::Lost),
            (past.switch[part] != next.switch[part], Reset::Switched),
            (past.size != next.size, Reset::Resized),
            (past.anchor != next.anchor, Reset::Rebased),
            (next.frame.saturating_sub(past.frame) > LONGEST_GAP, Reset::Stalled),
            (past.was_cut(next), Reset::Cut),
            (part == RESERVOIRS && relit(past.sun, next.sun), Reset::Relit),
        ]
        .into_iter()
        .find_map(|(happened, why)| happened.then_some(why))
    }
}

fn anchor_for(anchor: Option<[f64; 3]>, eye: [f64; 3]) -> [f64; 3] {
    anchor
        .filter(|anchor| anchor.iter().zip(eye).all(|(a, e)| (e - a).abs() < ANCHOR_REACH))
        .unwrap_or_else(|| eye.map(|v| (v / ANCHOR_STEP).floor() * ANCHOR_STEP))
}

fn first_cell(anchored_eye: [f32; 3]) -> [i32; 3] {
    std::array::from_fn(|axis| (anchored_eye[axis] / CELL_WIDTH).floor() as i32 - CELL_GRID[axis] / 2)
}

#[derive(Clone, Copy, Debug)]
struct KnownLight {
    id: u32,
    index: u32,
    at: [f32; 3],
    radius: f32,
    power: [f32; 3],
    cone: [f32; 4],
    inv_width: f32,
}

impl KnownLight {
    fn unchanged(&self, next: &Self, moved: f32) -> bool {
        // Steering can sweep a beam across an entire wall without moving
        // its emitter. Measure the change at the end of the beam in metres.
        let delta: [f32; 3] = std::array::from_fn(|i| self.cone[i] - next.cone[i]);
        let sweep = dot(delta, delta) * self.radius.max(next.radius).powi(2);
        moved <= STILL_LIGHT_MOVE
            && sweep <= STILL_LIGHT_MOVE * STILL_LIGHT_MOVE
            && self.cone[3] == next.cone[3]
            && self.inv_width == next.inv_width
            && self
                .power
                .iter()
                .zip(next.power)
                .all(|(&a, b)| (a - b).abs() <= STILL_LIGHT_POWER * a.max(b))
    }
}

#[derive(Default)]
struct LightBook {
    known: Vec<KnownLight>,
    next: Vec<KnownLight>,
    remap: Vec<u32>,
    is_new: Vec<bool>,
    disturbed: Vec<[f32; 4]>,
}

impl LightBook {
    fn follow(&mut self, records: &[PcLightRecord], from_anchor: [f64; 3], continues: bool) {
        self.next.clear();
        self.next.extend(records.iter().enumerate().map(|(index, light)| {
            let [r, g, b, intensity] = light.rgb_intensity;
            KnownLight {
                id: light.meta[2],
                index: index as u32,
                at: std::array::from_fn(|axis| (f64::from(light.pos_radius[axis]) + from_anchor[axis]) as f32),
                radius: light.pos_radius[3],
                power: [r, g, b].map(|v| v * intensity),
                cone: light.dir_cos_outer,
                inv_width: light.basis_inv_width[3],
            }
        }));
        self.next.sort_unstable_by_key(|light| (light.id, light.index));
        self.disturbed.clear();
        self.is_new.clear();
        self.is_new.resize(records.len(), true);
        if !continues {
            self.known.clear();
        }
        self.remap.clear();
        self.remap.resize(self.known.len(), GONE);
        if continues {
            self.match_known();
        }
        std::mem::swap(&mut self.known, &mut self.next);
    }

    fn match_known(&mut self) {
        let (mut old, mut new) = (0, 0);
        while old < self.known.len() || new < self.next.len() {
            let ids =
                [self.known.get(old), self.next.get(new)].map(|light| light.map_or(u64::MAX, |l| u64::from(l.id)));
            let was = (ids[0] <= ids[1]).then(|| self.known[old]);
            let is = (ids[1] <= ids[0]).then(|| self.next[new]);
            old += usize::from(was.is_some());
            new += usize::from(is.is_some());
            if let (Some(was), Some(is)) = (was, is) {
                let step: [f32; 3] = std::array::from_fn(|axis| is.at[axis] - was.at[axis]);
                let moved = dot(step, step).sqrt() + (is.radius - was.radius).abs();
                if moved <= FOLLOWED_LIGHT_MOVE {
                    self.remap[was.index as usize] = is.index;
                    self.is_new[is.index as usize] = false;
                }
                if was.unchanged(&is, moved) {
                    continue;
                }
            }
            for light in [was, is].into_iter().flatten() {
                if self.disturbed.len() <= MOST_DISTURBED {
                    let [x, y, z] = light.at;
                    self.disturbed.push([x, y, z, light.radius]);
                }
            }
        }
    }

    fn all_disturbed(&self) -> bool {
        self.disturbed.len() > MOST_DISTURBED
    }

    fn listed_disturbed(&self) -> &[[f32; 4]] {
        if self.all_disturbed() { &[] } else { &self.disturbed }
    }
}
#[derive(Clone, Copy)]
#[repr(C)]
struct ReuseMeta {
    scene: PtSceneMetaCbv,
    eye: [f32; 3],
    serial: u32,
    prev_eye: [f32; 3],
    prev_serial: u32,
    prev_ray_x: [f32; 3],
    prev_jitter_x: f32,
    prev_ray_y: [f32; 3],
    prev_jitter_y: f32,
    prev_ray_z: [f32; 3],
    cell_width: f32,
    cell_first: [i32; 3],
    prev_light_count: u32,
    cell_shift: [i32; 3],
    prev_cells_serial: u32,
    cache_epoch: u32,
    cache_entries: u32,
    remap_offset: u32,
    disturbed_offset: u32,
    disturbed_count: u32,
    flags: u32,
    prev_offset: [u32; 2],
}

const _: () = assert!(size_of::<ReuseMeta>() == 368 && size_of::<ReuseMeta>() as u64 <= META_BYTES);

static LOST: AtomicU64 = AtomicU64::new(1);
pub(super) fn release_unasked() {
    LOST.fetch_add(1, Relaxed);
    gpu::forget_history();
}

#[derive(Default)]
pub(super) struct History {
    sizes: [Sizes; 3],
    resources: Vec<Option<ID3D12Resource>>,
    past: Option<Past>,
    parity: usize,
    cache_epoch: u32,
    book: LightBook,
}

pub(super) struct Work {
    pub programs: Vec<(usize, [u32; 3])>,
    pub addresses: [u64; 8],
}
impl Work {
    pub fn bind(&self, list: &ID3D12GraphicsCommandList) {
        for (root, address) in (FIRST_REUSE_UAV..).zip(self.addresses) {
            unsafe {
                list.SetComputeRootUnorderedAccessView(root, address);
            }
        }
    }
}

impl History {
    pub(super) fn prepare(
        &mut self,
        device: &ID3D12Device,
        frame: &Frame<'_>,
        mut scene: PtSceneMetaCbv,
        slot: &mut gpu::Slot,
        mode: Mode,
        split: bool,
    ) -> Result<Option<Work>, String> {
        let eye = frame.eye.ok_or("missing eye")?;
        let wanted = wanted(mode, frame.size);
        if mode.cache {
            radiance_cache::check_int64(device).map_err(|e| format!("{e:?}"))?;
        }
        if wanted != self.sizes {
            let bytes: u64 = wanted.iter().flatten().sum();
            if bytes > reservoir::Budget::Quality.bytes() {
                return Err("PT reuse budget exceeded".into());
            }
            self.resources = wanted
                .into_iter()
                .flatten()
                .map(|size| (size != 0).then(|| gpu::uav(device, size)).transpose())
                .collect::<Result<_, _>>()?;
            self.sizes = wanted;
            self.past = None;
        }
        let anchor = anchor_for(self.past.map(|p| p.anchor), eye.map(f64::from));
        let mut now = Past {
            serial: self.past.map_or(1, |p| p.serial.wrapping_add(1).max(1)),
            index: frame.index,
            epoch: super::current_epoch(),
            lost: LOST.load(Relaxed),
            switch: [reservoir::switch_state(), radiance_cache::switch_state()],
            size: frame.size,
            frame: crate::render::frames::now(),
            anchor,
            camera: Camera { eye, lens: frame.lens },
            sun: [frame.to_sun, frame.sun_color],
            first_cell: [0; 3],
        };
        now.first_cell = first_cell(now.anchored_eye());
        let clears = mode.cache && Past::reset_for(self.past.as_ref(), &now, CACHE).is_some();
        if clears {
            self.cache_epoch = now.serial;
        }
        let before = self
            .past
            .filter(|p| mode.reservoirs && Past::reset_for(Some(p), &now, RESERVOIRS).is_none());
        let from = before.unwrap_or(now);
        let mut programs = Vec::new();
        if mode != Mode::OFF {
            for stage in STAGES.into_iter().filter(|s| s.runs(mode, clears)) {
                programs.push((stage.kernel(mode), stage.groups(frame.size, mode)));
            }
            scene.scene_flags |= super::scene::PT_SCENE_FLAG_FULL_ESTIMATOR;
        }
        let mut meta = ReuseMeta {
            scene,
            eye: now.anchored_eye(),
            serial: now.serial,
            prev_eye: from.anchored_eye(),
            prev_serial: before.map_or(0, |p| p.serial),
            prev_ray_x: from.camera.lens.rays[0],
            prev_ray_y: from.camera.lens.rays[1],
            prev_ray_z: from.camera.lens.rays[2],
            prev_jitter_x: from.camera.lens.jitter[0],
            prev_jitter_y: from.camera.lens.jitter[1],
            cell_width: CELL_WIDTH,
            cell_first: now.first_cell,
            prev_light_count: 0,
            cell_shift: std::array::from_fn(|i| now.first_cell[i] - from.first_cell[i]),
            prev_cells_serial: before.map_or(0, |p| p.serial),
            cache_epoch: if mode.cache { self.cache_epoch } else { 0 },
            cache_entries: ENTRIES,
            remap_offset: 0,
            disturbed_offset: 0,
            disturbed_count: 0,
            flags: 0,
            prev_offset: super::camera::block_offset(from.index),
        };
        if let Some(lights) = super::lights::staged_lights()
            .filter(|l| super::uncapped_lights_enabled() && l.frame == now.frame && !l.records.is_empty())
        {
            let origin = lights.camera_origin.map(f64::from);
            let from_eye: [f32; 3] = std::array::from_fn(|i| (origin[i] - now.eye()[i]) as f32);
            let book = &mut self.book;
            book.follow(
                &lights.records,
                std::array::from_fn(|i| origin[i] - anchor[i]),
                before.is_some(),
            );
            let remap_offset = lights.records.len() * PC_LIGHT_BYTES;
            let disturbed_offset = remap_offset + 4 * book.remap.len();
            let disturbed = book.listed_disturbed();
            let memory = slot.lights(device, disturbed_offset + size_of_val(disturbed))?;
            // SAFETY: every write is within the checked, private upload allocation.
            unsafe {
                let data = memory.cpu as *mut u8;
                for (index, record) in lights.records.iter().enumerate() {
                    let mut record = *record;
                    for (at, step) in record.pos_radius.iter_mut().zip(from_eye) {
                        *at += step;
                    }
                    if mode.reservoirs && book.is_new[index] {
                        record.meta[1] |= NEW_LIGHT;
                    }
                    data.cast::<PcLightRecord>().add(index).write_unaligned(record);
                }
                std::ptr::copy_nonoverlapping(book.remap.as_ptr(), data.add(remap_offset).cast(), book.remap.len());
                let spheres = data.add(disturbed_offset).cast::<[f32; 4]>();
                let [ex, ey, ez] = now.anchored_eye();
                for (i, [x, y, z, r]) in disturbed.iter().copied().enumerate() {
                    spheres.add(i).write_unaligned([x - ex, y - ey, z - ez, r]);
                }
            }
            meta.scene.pc_light_count = lights.records.len() as u32;
            meta.scene.scene_flags |= super::scene::PT_SCENE_FLAG_LIGHTS_BOUND;
            meta.prev_light_count = book.remap.len() as u32;
            meta.remap_offset = remap_offset as u32;
            meta.disturbed_offset = disturbed_offset as u32;
            meta.disturbed_count = disturbed.len() as u32;
            if book.all_disturbed() {
                meta.flags |= ALL_DISTURBED;
            }
        } else {
            // No upload means there is no sphere list for the GPU to read.
            // Drop GI history on the transition to no lights, once only.
            if !self.book.known.is_empty() {
                meta.prev_serial = 0;
                meta.prev_cells_serial = 0;
                self.book = LightBook::default();
            }
        }
        if split {
            meta.flags |= 2;
        }
        // SAFETY: 368 bytes fit in the 512-byte, CBV-aligned metadata area.
        unsafe {
            (slot.upload.cpu as *mut u8)
                .add(256)
                .cast::<ReuseMeta>()
                .write_unaligned(meta);
        }
        if mode == Mode::OFF {
            return Ok(None);
        }
        let at = |part: usize, i: usize| {
            self.resources[4 * part + i]
                .as_ref()
                .map(|r| unsafe { r.GetGPUVirtualAddress() })
        };
        let (n, p) = (self.parity, 1 - self.parity);
        let addresses = [
            at(RESERVOIRS, n).or(at(PATH, 0)),
            at(RESERVOIRS, p),
            at(RESERVOIRS, 2 + n),
            at(RESERVOIRS, 2 + p),
            at(CACHE, 0),
            at(CACHE, 1),
            at(CACHE, 2),
            at(PATH, 0),
        ]
        .map(|a| a.unwrap_or(slot.stats_va()));
        slot.keep.extend(self.resources.iter().flatten().cloned());
        self.past = Some(now);
        self.parity = p;
        Ok(Some(Work { programs, addresses }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headlight_motion_and_colour_invalidate_gi_without_losing_the_light_id() {
        let mut book = LightBook::default();
        let mut lamp = PcLightRecord {
            pos_radius: [1., 2., 3., 40.],
            dir_cos_outer: [0., 0., -1., 0.9],
            rgb_intensity: [1., 0.5, 0.25, 10.],
            meta: [2, 0, 17, 255],
            ..Default::default()
        };
        let other = PcLightRecord {
            meta: [2, 0, 31, 255],
            ..lamp
        };
        book.follow(&[lamp, other], [0.; 3], false);
        book.follow(&[other, lamp], [0.; 3], true);
        assert_eq!(book.remap, [1, 0]);
        assert!(book.disturbed.is_empty());
        lamp.dir_cos_outer = [0.6, 0., -0.8, 0.9];
        book.follow(&[other, lamp], [0.; 3], true);
        assert_eq!(book.remap, [0, 1]);
        assert!(!book.is_new[1]);
        assert!(!book.disturbed.is_empty());
        lamp.rgb_intensity.swap(0, 1);
        book.follow(&[other, lamp], [0.; 3], true);
        assert!(!book.disturbed.is_empty());
        lamp.pos_radius[0] -= 1.;
        book.follow(&[lamp], [1., 0., 0.], true);
        assert_eq!(book.remap, [GONE, 0]);
        assert_eq!(book.disturbed, [other.pos_radius]);
    }

    #[test]
    fn reuse_uses_half_size_until_the_final_write_and_allocates_nothing_off() {
        let size = [1919, 1079];
        assert_eq!(wanted(Mode::OFF, size), [NO_BUFFERS; 3]);
        let both = Mode {
            reservoirs: true,
            cache: true,
        };
        let kernels = |clears| {
            STAGES
                .into_iter()
                .filter(|s| s.runs(both, clears))
                .map(|s| s.kernel(both))
                .collect::<Vec<_>>()
        };
        assert_eq!(kernels(true), [0, 1, 4, 5, 6, 7, 8]);
        assert_eq!(kernels(false), [1, 4, 5, 6, 7, 8]);
        for stage in [Stage::InitialPath, Stage::TemporalGi, Stage::SpatialGi] {
            assert_eq!(stage.groups(size, both), [120, 68, 1]);
        }
        assert_eq!(Stage::WriteGi.groups(size, both), [240, 135, 1]);
        let cache = Mode {
            reservoirs: false,
            cache: true,
        };
        assert_eq!(Stage::InitialPath.groups(size, cache), [240, 135, 1]);
        assert_eq!(wanted(cache, size)[RESERVOIRS], NO_BUFFERS);
    }

    #[test]
    fn stale_history_is_rejected_after_reset_resize_or_camera_cut() {
        let lens = Lens {
            rays: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            depth: [1., 1., 0.01],
            inv_size: [1. / 32.; 2],
            jitter: [0.; 2],
            depth_inverted: true,
        };
        let prev = Past {
            serial: 1,
            index: 1,
            epoch: 1,
            lost: 1,
            switch: [1; 2],
            size: [32; 2],
            frame: 1,
            anchor: [0.; 3],
            camera: Camera { eye: [0.; 3], lens },
            sun: [[0., 0., 1.], [1.; 3]],
            first_cell: [0; 3],
        };
        let mut next = Past {
            serial: 2,
            index: 2,
            frame: 2,
            ..prev
        };
        let reset = |n: &Past| Past::reset_for(Some(&prev), n, RESERVOIRS);
        assert_eq!(reset(&next), None);
        assert_eq!(reset(&Past { epoch: 2, ..next }), Some(Reset::Epoch));
        assert_eq!(reset(&Past { size: [64; 2], ..next }), Some(Reset::Resized));
        assert_eq!(reset(&Past { frame: 99, ..next }), Some(Reset::Stalled));
        next.camera.eye[0] = 100.;
        assert_eq!(reset(&next), Some(Reset::Cut));
    }
}
