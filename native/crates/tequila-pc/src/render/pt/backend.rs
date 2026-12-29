// Adapted from larp-more-better v0.9.0, GPL-3.0-or-later
//! Bridge between the optional verified title hooks and Native's recorder.
//! Only the startup thread may patch the title. A cold Off start never does.
use super::*;
use crate::engine::pt as title;

struct Native;
static BACKEND: Native = Native;
// The hook installer deliberately returns Ok on a safe refusal. Its final
// edit dedicates the flags texture. Only publish if the whole transaction
// committed, including that edit. An unreadable image cannot activate PT.
fn flags_instruction(base: usize) -> Option<[u8; 5]> {
    use windows_sys::Win32::System::{Diagnostics::Debug::ReadProcessMemory, Threading::GetCurrentProcess};
    let mut bytes = [0; 5];
    let at = base.checked_add(0xcd17a0)?;
    // SAFETY: the OS checks the source and the destination is exactly five bytes.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            at as _,
            bytes.as_mut_ptr().cast(),
            bytes.len(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(bytes)
}

/// # Safety
/// After settings and before render::hooks::install, while the title is idle.
pub(in crate::render) unsafe fn register(base: usize) -> Result<(), String> {
    if !light_tracing_asked() && !rtao_asked() {
        return Ok(());
    }
    if let Err(why) = check_hardware_support() {
        tracing::warn!(why, "Native PT unavailable");
        return Ok(());
    }
    frontdoor::hooks_tried();
    if flags_instruction(base) != Some([0xb9, 0x46, 0, 0x55, 0]) {
        tracing::warn!("Native PT unavailable on this title image");
        return Ok(());
    }
    frontdoor::starting(true);
    // SAFETY: same preconditions as register. The backend is static.
    let installed = unsafe { title::install(base, &BACKEND) };
    frontdoor::starting(false);
    installed?;
    if flags_instruction(base) != Some([0xb9, 0, 0, 0, 0]) {
        tracing::warn!("Native PT hooks were not installed");
        return Ok(());
    }
    hit_scene_hooked();
    lights_hooked();
    publish();
    Ok(())
}

fn camera(c: title::Camera) -> Camera {
    Camera {
        matrix: c.matrix,
        near: c.near,
        far: c.far,
        fov_degrees: c.fov_degrees,
        aspect: c.aspect,
    }
}
fn key(k: title::KeyLight) -> KeyLight {
    KeyLight {
        direction: k.direction,
        radiance: k.radiance,
        is_sun: k.is_sun,
    }
}
fn scene(s: title::Scene) -> Option<SceneHandle> {
    resolve_scene(s.handles, s.roots, s.near_radius)
}
fn exposure(e: title::LiveExposure) -> LiveExposure {
    LiveExposure {
        view_handle: e.view_handle,
        bytes: e.bytes,
    }
}
fn hit(h: title::PinnedHitScene) -> PinnedHitScene {
    PinnedHitScene {
        generation: h.generation,
        reset_epoch: h.reset_epoch,
        tlas_roots: h.tlas_roots,
        hit_records_title_va: h.hit_records_title_va,
        hit_records_bytes: h.hit_records_bytes,
        hit_record_count: h.hit_record_count,
        ring_index: h.ring_index,
        material_table_title_va: h.material_table_title_va,
    }
}

impl title::PtBackend for Native {
    fn is_active(&self) -> bool {
        frontdoor::backend_active()
    }
    fn work_mode(&self) -> title::PtWorkMode {
        if !owns_indirect() {
            return Default::default();
        }
        // The retail collector resolves the live exposure only when requested
        // by real_bounce. The standard diffuse bounce also consumes it.
        let bounce =
            indirect_owner().is_some_and(|owner| config::current(crate::render::frames::now(), owner).bounces());
        title::PtWorkMode {
            lighting: lighting_enabled(crate::render::frames::now()),
            materials: reads_material(),
            uncapped_lights: uncapped_lights_enabled(),
            hit_records: hit_scene_needed(),
            real_bounce: bounce,
            retire_probes: real_bounce_enabled() && retire_probe_resolve_requested(),
            full_estimator: pt_bounce_full_estimator_enabled(),
            reservoirs: pt_reservoirs_enabled(),
            radiance_cache: pt_radiance_cache_enabled(),
            live_irradiance_cache: sun::has_cache(),
        }
    }
    fn current_epoch(&self) -> u64 {
        current_epoch()
    }
    fn reset(&self) {
        reset()
    }
    fn targets(&self, _size: [u32; 2], ids: title::TargetIds) {
        // Native tracks title objects through Tex identities and recorder visits.
        // Do not hold an old texture across the title's resource reset.
        if ids.outputs == [0; 2] {
            clear_work();
        }
    }
    fn begin(&self, viewport: u32) {
        begin(viewport)
    }
    fn publish_lights(&self, records: &mut Vec<title::LightRecord>, origin: [f32; 3], generation: u64, sources: usize) {
        // Identical repr(C) arrays with no padding, pointers or drop glue.
        const _: () = assert!(
            size_of::<title::LightRecord>() == size_of::<lights::PcLightRecord>()
                && align_of::<title::LightRecord>() == align_of::<lights::PcLightRecord>()
        );
        // Transfer the allocation without making assumptions about Vec's layout.
        let (ptr, len, cap) = std::mem::take(records).into_raw_parts();
        // SAFETY: both repr(C) element types contain the same six arrays in
        // the same order. The original vector relinquished this allocation.
        let mut staging = unsafe { Vec::from_raw_parts(ptr.cast::<lights::PcLightRecord>(), len, cap) };
        let published = lights::publish_pc_lights_swap(&mut staging, origin, generation, sources as u64);
        let (ptr, len, cap) = staging.into_raw_parts();
        // SAFETY: inverse transfer, including when the swap returned a spare.
        *records = unsafe { Vec::from_raw_parts(ptr.cast::<title::LightRecord>(), len, cap) };
        if !published {
            tracing::warn!(generation, "Native PT light upload exceeded the shader limit");
        }
    }
    fn second_collector(&self) {
        lights::record_second_collector_call()
    }
    // Native RR derives its own material guides. The original masks always run.
    fn before_masks(&self, _command: usize, m: &title::MaterialFrame) -> bool {
        reads_material() && current_view(m.viewport, m.render_id) && !m.ids.contains(&0)
    }
    fn after_masks(&self, _command: usize, _m: &title::MaterialFrame) {}
    fn material(&self, _command: usize, m: &title::MaterialFrame) -> bool {
        material(Material {
            viewport: m.viewport,
            size: m.size,
            ids: m.ids,
            index: m.index,
        })
    }
    fn lighting_policy(&self, id: u64, light: Option<title::KeyLight>) -> [bool; 2] {
        lighting_policy(id, light.map(key))
    }
    fn lighting(&self, command: usize, input: &title::LightingFrame) -> bool {
        let f = input.frame;
        let snapshot = f.hit.map(hit);
        if let Some(h) = snapshot {
            publish_hit_scene(h);
        }
        lighting(
            command,
            Light {
                viewport: f.viewport,
                render_id: f.render_id,
                size: f.size,
                ids: input.ids,
                handles: input.handles,
                scene: f.scene.and_then(scene),
                camera: camera(f.camera),
                jitter: f.jitter,
                sun: f.key.map(|k| k.direction),
                sun_radiance: f.key.map(|k| k.radiance),
                exposure: f.exposure.map(exposure),
                hit_scene: snapshot,
                is_sun: input.is_sun,
            },
        )
    }
    fn lighting_fallback(&self, command: usize, input: &title::LightingFrame) -> bool {
        lighting_fallback(
            command,
            LightFallback {
                size: input.frame.size,
                ids: input.ids,
                handles: input.handles,
                scene: input.frame.scene.and_then(scene),
                is_sun: input.is_sun,
            },
        )
        .is_ok()
    }
    fn pinned_hit_scene(&self) -> Option<title::PinnedHitScene> {
        let h = pinned_hit_scene()?;
        Some(title::PinnedHitScene {
            generation: h.generation,
            reset_epoch: h.reset_epoch,
            tlas_roots: h.tlas_roots,
            hit_records_title_va: h.hit_records_title_va,
            hit_records_bytes: h.hit_records_bytes,
            hit_record_count: h.hit_record_count,
            ring_index: h.ring_index,
            material_table_title_va: h.material_table_title_va,
        })
    }
    fn resolve_probes(&self, command: usize, input: &title::ProbeFrame) -> bool {
        let f = input.frame;
        let (Some(scene), Some(exp)) = (f.scene.and_then(scene), f.exposure) else {
            return false;
        };
        probe_step1::dispatch_title(
            command,
            probe_step1::ProbeStep1Input {
                viewport: f.viewport,
                render_id: f.render_id,
                size: f.size,
                half_size: input.half_size,
                history_parities: input.history_parities,
                read_ids: input.read_ids,
                write_ids: input.write_ids,
                scene,
                hit_scene: f.hit.map(hit),
                camera: camera(f.camera),
                jitter: f.jitter,
                sun: f.key.map(|k| k.direction),
                sun_radiance: f.key.map(|k| k.radiance),
                exposure: exposure(exp),
                cam_linear: None,
                tile_reject_enable: false,
            },
        )
        .is_ok()
    }
    fn clear_histories(
        &self,
        command: usize,
        size: [u32; 2],
        half_size: Option<[u32; 2]>,
        far: f32,
        ids: [usize; 6],
    ) -> bool {
        probe_step1::clear_stock_histories(command, size, half_size, far, ids).is_ok()
    }
    fn cancel_reuse(&self, viewport: u32) {
        probe_step1::cancel_reuse(Some(viewport))
    }
}
