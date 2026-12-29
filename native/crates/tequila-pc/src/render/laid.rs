//! What the player wants of the finished picture (`docs/PC_RENDER.md`, "Present"): the present's draw goes by it ([`super::screen`]).
use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use super::frames;
use super::textures::Shape;
use crate::engine::hud_width;

/// In EV, the bits of it.
static EXPOSURE: AtomicU32 = AtomicU32::new(0);
/// The bits of how large the radar is.
static RADAR: AtomicU32 = AtomicU32::new(1f32.to_bits());
static AT_EDGE: AtomicBool = AtomicBool::new(false);
/// How many frames had been shown when the engine last drew its radar, and one more; 0: never yet.
static DREW_RADAR: AtomicU64 = AtomicU64::new(0);

/// The picture under the interface is brighter by so many EV (0: as the engine made it).
pub(crate) fn set_exposure(ev: f32) {
    EXPOSURE.store(if ev.is_finite() { ev.clamp(-2.0, 2.0) } else { 0.0 }.to_bits(), Relaxed);
}

/// Scene tint from Darner's render/laid.rs (b71ed85, GPL-3.0-or-later).
static WARMTH: AtomicU32 = AtomicU32::new(0);

/// The picture under the interface is bluer (down to -1) or yellower (up to 1; 0: as the engine made it).
pub(crate) fn set_warmth(warmth: f32) {
    WARMTH.store(if warmth.is_finite() { warmth.clamp(-1.0, 1.0) } else { 0.0 }.to_bits(), Relaxed);
}

/// How large the radar is, of its usual size.
pub(crate) fn set_radar_scale(scale: f32) {
    RADAR.store(if scale.is_finite() { scale.clamp(0.5, 1.5) } else { 1.0 }.to_bits(), Relaxed);
}

/// The radar goes to the edge of a picture that is wider than the interface.
pub(crate) fn set_radar_at_edge(edge: bool) {
    AT_EDGE.store(edge, Relaxed);
}

/// The engine draws into a texture and into nothing else. The radar has one of its own, which no other is as large as (seen in a capture of the
/// console's program). While the engine draws into it there is a radar on the screen, and not a menu in its place.
pub(super) fn drawn_into(shape: &Shape) {
    if is_radar(shape.width as u32, shape.height, shape.format) {
        DREW_RADAR.store(frames::so_far() + 1, Relaxed);
        static FIRST: Once = Once::new();
        FIRST.call_once(|| tracing::info!("PC renderer: the engine draws its radar; hud_scale and hud_placement are for it"));
    }
}

fn is_radar(width: u32, height: u32, format: u32) -> bool {
    (width, height) == (994, 624) && matches!(format, 87 | 90 | 91)
}

/// How much lighter the dark parts of it get, the bits of it.
static LIFT: AtomicU32 = AtomicU32::new(0);

/// 0 (not at all) to 0.3: of the screen's white on an ordinary one, a tenth of how many times more light on one in HDR (`screen.hlsl`).
pub(crate) fn set_lift(lift: f32) {
    LIFT.store(if lift.is_finite() { lift.clamp(0.0, 0.3) } else { 0.0 }.to_bits(), Relaxed);
}

/// All of it, as it is for one present.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Wanted {
    /// EV.
    pub(super) exposure: f32,
    /// -1 to 1.
    pub(super) warmth: f32,
    pub(super) scale: f32,
    pub(super) at_edge: bool,
    /// There is a radar.
    pub(super) radar: bool,
    pub(super) lift: f32,
    /// The part of the interface's width that the player's safe zone takes.
    pub(super) zone: f32,
}

impl Wanted {
    pub(super) fn now() -> Wanted {
        // (Lists are recorded ahead of what the window shows.)
        const LATELY: u64 = 4;
        let drew = DREW_RADAR.load(Relaxed);
        Wanted {
            exposure: f32::from_bits(EXPOSURE.load(Relaxed)),
            warmth: f32::from_bits(WARMTH.load(Relaxed)),
            scale: f32::from_bits(RADAR.load(Relaxed)),
            at_edge: AT_EDGE.load(Relaxed),
            lift: f32::from_bits(LIFT.load(Relaxed)),
            zone: hud_width::zone(),
            radar: drew != 0 && frames::so_far() <= drew + LATELY,
        }
    }

    /// What light is multiplied by; exactly 1: nothing is done to it.
    pub(super) fn times(&self) -> f32 {
        self.exposure.exp2()
    }

    /// What its red, green and blue are multiplied by for how warm it is, as light; grey stays as bright as it was (BT.709's weights, or BT.2020's
    /// for a `bright` picture). Exactly 1 each: nothing is done to it.
    pub(super) fn tint(&self, bright: bool) -> [f32; 3] {
        if self.warmth == 0.0 {
            return [1.0; 3];
        }
        // At the ends red and blue are a little less than a stop apart.
        let red = (0.45 * self.warmth).exp2();
        let of = [red, 1.0, 1.0 / red];
        let weights = if bright { [0.2627, 0.6780, 0.0593] } else { [0.2126, 0.7152, 0.0722] };
        let grey: f32 = of.iter().zip(weights).map(|(c, w)| c * w).sum();
        of.map(|c| c / grey)
    }

    /// How an interface of the size `of` lies on a picture of `size`: how much of its width it takes (in the middle), how large the radar is
    /// (0: it is where it is), and where the radar's left end is.
    pub(super) fn places(&self, size: [u32; 2], of: [u32; 2]) -> [f32; 3] {
        let wide = |[w, h]: [u32; 2]| w as f32 / h.max(1) as f32;
        let fit = if wide(size) > wide(of) * 1.001 { wide(of) / wide(size) } else { 1.0 };
        let middle = (1.0 - fit) / 2.0;
        let edge = if self.at_edge { 0.0 } else { middle };
        let moved = self.radar && (self.scale != 1.0 || edge != middle);
        [fit, if moved { self.scale } else { 0.0 }, edge]
    }

    /// Where the radar and what belongs to it are in an interface of the size `of`, from and to, as parts of its width. In a zone narrower than the
    /// engine has it the radar is further in, and this is no wider than the radar needs: subtitles may be beside it.
    pub(super) fn across(&self, [width, height]: [u32; 2]) -> [f32; 2] {
        const PART: f32 = 0.2;
        if self.zone >= hud_width::SLIDER_LEAST {
            return [0.0, PART];
        }
        let edge = (1.0 - self.zone) / 2.0;
        let usual = 16.0 / 9.0 * height as f32 / width.max(1) as f32;
        [edge, edge + PART * usual.min(1.0)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tint_preserves_neutral_luminance_in_both_colour_spaces() {
        for (bright, weights) in [(false, [0.2126, 0.7152, 0.0722]), (true, [0.2627, 0.678, 0.0593])] {
            let tint = |warmth| Wanted { exposure: 0.0, warmth, lift: 0.0, scale: 1.0, at_edge: false, radar: false, zone: 1.0 }.tint(bright);
            assert_eq!(tint(0.0), [1.0; 3]);
            for warmth in [-1.0, -0.25, 0.25, 1.0] {
                let rgb = tint(warmth);
                let light: f32 = rgb.into_iter().zip(weights).map(|(c, w)| c * w).sum();
                assert!((light - 1.0).abs() < 1e-5);
                assert_eq!(rgb[0] > rgb[2], warmth > 0.0);
            }
        }
    }

    #[test]
    fn the_radar_moves_only_if_it_is_there_and_somebody_wants_it() {
        let w = |scale, at_edge, radar| Wanted { exposure: 0.0, warmth: 0.0, lift: 0.0, scale, at_edge, radar, zone: 1.0 };
        let (own, usual, ultra) = ([3840, 2160], [2560, 1440], [3440, 1440]);
        assert_eq!(w(1.0, false, true).places(usual, own), [1.0, 0.0, 0.0]);
        assert_eq!(w(1.0, true, true).places(usual, own), [1.0, 0.0, 0.0], "the edges are the same");
        assert_eq!(w(0.75, false, true).places(usual, own), [1.0, 0.75, 0.0]);
        assert_eq!(w(0.75, false, false).places(usual, own), [1.0, 0.0, 0.0], "a menu");
        let [fit, radar, edge] = w(1.0, false, true).places(ultra, own);
        assert!((fit - 2560.0 / 3440.0).abs() < 1e-5 && radar == 0.0 && (edge - 440.0 / 3440.0).abs() < 1e-5);
        assert_eq!(w(1.0, true, true).places(ultra, own)[1..], [1.0, 0.0]);
        // An interface laid out for the wide picture covers all of it.
        assert_eq!(w(1.0, false, true).places(ultra, [5160, 2160])[0], 1.0);
        assert!(is_radar(994, 624, 87) && !is_radar(994, 624, 28) && !is_radar(3840, 2160, 87));
    }

    #[test]
    fn the_radar_is_found_in_a_narrow_zone() {
        let across = |zone, of| Wanted { exposure: 0.0, warmth: 0.0, lift: 0.0, scale: 0.5, at_edge: false, radar: true, zone }.across(of);
        let wide = [7680, 2160];
        for zone in [1.0, 0.95, 0.93] {
            assert_eq!(across(zone, wide), [0.0, 0.2]);
        }
        // Seen at 5120x1440 in a zone of 43:18: the radar is from 0.172 to 0.254 of the width. In one of 16:9 it is as much further in.
        for (zone, from, to) in [(0.671875, 0.172, 0.254), (0.5, 0.258, 0.340)] {
            let [first, last] = across(zone, wide);
            assert!(first < from && to < last && last < 0.36, "{zone}: {first} to {last}");
            // Smaller, it is still at the zone's edge, below what else is there.
            assert!(from - (first + (from - first) * 0.75) < 0.005, "{zone}: {first}");
        }
    }
}
