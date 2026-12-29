//! From Darner's `dlss/framewarp/predict.rs`, brought up to Tequila's `crates/larp-gpu/src/framewarp.rs` and `framewarp/pose.rs` of 0.6.0 (after
//! larp-more-better v0.6.3 and tomk134/vodka-fw Build 21; all GPL-3.0-or-later).
//!
//! How far Frame Warp turns a picture: the camera motion that comes after the input the
//! picture's frame took, foretold from the mouse's counts and the pad's stick.
//!
//! - The look hook and the pads' poll keep running totals of the mouse's counts and of the
//!   stick held over time; the frame's dispatch takes a snapshot of what the title had taken
//!   by then ([`ConsumedInput`]). At the present only what came after it is foretold.
//! - The mouse's scale (radians a count) is told by the look hook and checked against the
//!   camera's own turns ([`AxisCalibrator`]): trust in it eases in and out, so a frame where
//!   the camera did something else cannot shake the warp.
//! - The stick has no fixed scale: the title eases and speeds up its stick camera. The
//!   camera's own measured rate is carried on instead, by how far the stick stands now
//!   against its mean over the last frame ([`PoseTracker::stick_rate`]).
//! - Each turn is set to the even time from input to warp, fades out below a turn the eye
//!   cannot see, is smoothed, and stays within the reach: a soft knee keeps it below the
//!   angle where NVIDIA's runtime leaves its clean single-pass kernel.
//! - A cut, a look lock, a menu, a view switch or a missed present forgets all of it.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use super::super::generate::View;

/// Fixed-point scale of the integrated stick (`deflection * seconds`, 1e-6 steps).
pub(super) const STICK_SCALE: f64 = 1_000_000.0;

/// The longest interval over which one poll can stand for the held stick.
const STICK_FRESH_NS: u64 = 50_000_000;

static EPOCH: OnceLock<Instant> = OnceLock::new();

/// Nanoseconds since the first call (never 0 after the first).
pub(super) fn now_ns() -> u64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_nanos() as u64 + 1
}

/// The camera controls for the prediction only (training always sees the whole motion).
/// Both default to 0: moving the eye about the pivot uncovers a strip beside near things
/// (the character first) that the warp cannot fill, and a stick pushed sideways is rarely
/// level, so its foretold pitch would push a band without picture onto the top or bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CameraTuning {
    pub(super) orbit: f64,
    pub(super) stick_pitch: f64,
}

impl CameraTuning {
    pub(super) fn parse(orbit: Option<&str>, stick_pitch: Option<&str>) -> Self {
        fn fraction(value: Option<&str>) -> f64 {
            value
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite())
                .map_or(0.0, |v| v.clamp(0.0, 1.0))
        }
        Self { orbit: fraction(orbit), stick_pitch: fraction(stick_pitch) }
    }
}

/// What the title had taken of both devices when a frame read its camera.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ConsumedInput {
    pub(super) mouse_ts: u64,
    pub(super) stick_ts: u64,
    /// Another one when a poll begins a new run of the stick's reports.
    pub(super) stick_epoch: u64,
    /// Radians a count (right, up) as the look hook last said.
    pub(super) scale: [f64; 2],
    pub(super) generation: u64,
    pub(super) first: bool,
    pub(super) vehicle: bool,
    pub(super) frame_ns: u64,
    pub(super) mouse_x: i64,
    pub(super) mouse_y: i64,
    pub(super) stick_x: i64,
    pub(super) stick_y: i64,
}

impl ConsumedInput {
    pub(super) fn compatible(self, other: Self) -> bool {
        self.generation == other.generation && self.first == other.first && self.vehicle == other.vehicle
    }
}

/// A radial dead zone and a gentle curve for the stick.
pub(super) fn stick_curve(rx: f32, ry: f32) -> (f64, f64) {
    const DEADZONE: f64 = 0.12;
    let x = f64::from(rx);
    let y = f64::from(ry);
    let mag = (x * x + y * y).sqrt();
    if mag <= DEADZONE || !mag.is_finite() {
        return (0.0, 0.0);
    }
    let norm = ((mag - DEADZONE) / (1.0 - DEADZONE)).min(1.0);
    let shaped = norm * (0.45 + 0.55 * norm);
    let scale = shaped / mag;
    (x * scale, y * scale)
}

const CAL_WINDOW: usize = 15;
const CAL_MIN_SAMPLES: usize = 8;
const TRUST_MOST: i32 = 24;
const TRUST_ON: i32 = 10;
const TRUST_CUT: i32 = 3;

/// One mouse axis's scale, learned and checked from the camera's own turns: the median of
/// a window of turns per count, and a trust that each frame that agrees raises and each
/// that does not cuts.
#[derive(Clone, Debug)]
pub(super) struct AxisCalibrator {
    /// Radians a count (signed: the axis's sign and an inverted look are in it).
    per_unit: f64,
    known: bool,
    window: [f64; CAL_WINDOW],
    count: usize,
    next: usize,
    trust: i32,
    /// The weight the scale is used at (0 to 1): the trust's smoothstep, eased so trust won
    /// and lost a frame at a time does not shake the prediction.
    pub(super) eased: f64,
    min_delta: f64,
    max_delta: f64,
    min_abs_per_unit: f64,
}

impl AxisCalibrator {
    pub(super) fn new(min_delta: f64, max_delta: f64, min_abs_per_unit: f64) -> Self {
        Self {
            per_unit: 0.0,
            known: false,
            window: [0.0; CAL_WINDOW],
            count: 0,
            next: 0,
            trust: 0,
            eased: 0.0,
            min_delta,
            max_delta,
            min_abs_per_unit,
        }
    }

    pub(super) fn reset(&mut self) {
        *self = Self::new(self.min_delta, self.max_delta, self.min_abs_per_unit);
    }

    /// A frame's `delta` counts and the camera's `angle` radians; `scale` the look hook's
    /// radians a count at this frame and `old` at the frame before. A told scale that
    /// changed (sensitivity, zoom) starts the axis anew at it.
    pub(super) fn observe_mouse(&mut self, delta: f64, angle: f64, scale: f64, old: f64) {
        if (delta != 0.0 || self.known)
            && scale.is_finite()
            && scale.abs() >= self.min_abs_per_unit
            && (!self.known || (scale - old).abs() > 0.04 * old.abs())
        {
            self.reset();
            self.per_unit = scale;
            self.known = true;
            self.trust = 5;
        }
        self.measure(delta, angle);
    }

    pub(super) fn weighted_scale(&self) -> f64 {
        if !self.known {
            return 0.0;
        }
        self.per_unit * self.eased
    }

    /// One frame: `delta` counts turned the camera `angle` radians. Then the weight eases
    /// toward the trust's smoothstep: halfway down, 35% up a frame.
    pub(super) fn measure(&mut self, delta: f64, angle: f64) {
        self.judge(delta, angle);
        let weight = (self.trust as f64 / TRUST_ON as f64).clamp(0.0, 1.0);
        let weight = weight * weight * (3.0 - 2.0 * weight);
        self.eased += (weight - self.eased) * if weight < self.eased { 0.5 } else { 0.35 };
    }

    fn judge(&mut self, delta: f64, angle: f64) {
        if delta.abs() < 1e-9 {
            // The camera turned on its own (a cutscene, auto-centring, a vehicle, smoothing).
            if angle.abs() > 0.01 {
                self.trust = (self.trust - TRUST_CUT).max(0);
            }
            return;
        }
        if self.known {
            let told = self.per_unit * delta;
            let off = (angle - told).abs();
            // Up to 1.5 counts and a fifth of the turn: a frame's jitter passes, a wrong
            // sensitivity, an aim's zoom or a heavily lagging camera does not.
            let tol = (1.5 * self.per_unit.abs()).min(0.0025) + 0.20 * told.abs();
            if off <= tol {
                self.trust = (self.trust + 1).min(TRUST_MOST);
            } else {
                self.trust = (self.trust - TRUST_CUT).max(0);
            }
        }
        if delta.abs() < self.min_delta || delta.abs() > self.max_delta {
            return;
        }
        self.window[self.next] = angle / delta;
        self.next = (self.next + 1) % CAL_WINDOW;
        self.count = (self.count + 1).min(CAL_WINDOW);
        if self.count < CAL_MIN_SAMPLES {
            return;
        }
        let mut sorted = [0.0f64; CAL_WINDOW];
        sorted[..self.count].copy_from_slice(&self.window[..self.count]);
        sorted[..self.count].sort_by(f64::total_cmp);
        let middle = sorted[self.count / 2];
        let agree = sorted[..self.count].iter().filter(|&&v| (v - middle).abs() <= 0.15 * middle.abs()).count();
        if middle.abs() >= self.min_abs_per_unit && agree * 10 >= self.count * 6 {
            // A smoothed camera lags the input by frames: that must not reverse a known
            // mouse axis or blow it up.
            if self.known && self.min_delta >= 1.0 && !(0.15..=3.0).contains(&(middle / self.per_unit)) {
                return;
            }
            self.per_unit = middle;
            self.known = true;
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct MouseSample {
    ts_ns: u64,
    x: i64,
    y: i64,
}

pub(super) struct PoseTracker {
    pub(super) tuning: CameraTuning,
    pub(super) consumed: ConsumedInput,
    pub(super) live_mouse: (i64, i64),
    pub(super) correction: [f64; 2],
    pub(super) orbit: Orbit,
    /// The newest camera the render thread read, with its input snapshot.
    pub(super) latest: Option<(View, ConsumedInput)>,
    budget: f64,
    mouse_history: VecDeque<MouseSample>,
    pub(super) stick_generation: u64,
    pub(super) stick_rx: f32,
    pub(super) stick_ry: f32,
    /// The mouse's scales (right from x, up from y).
    pub(super) mouse_yaw: AxisCalibrator,
    pub(super) mouse_pitch: AxisCalibrator,
    /// The title camera's own turn rate (radians a second, right and up), smoothed the more
    /// the slower it turns, and when it was last measured. The stick is foretold from it.
    pub(super) cam_rate: [f64; 2],
    pub(super) cam_rate_ns: u64,
    /// The smoothed time between frames (seconds, 0 before the first).
    pub(super) frame_s: f64,
    /// The mean shaped stick over the last frame (right and up).
    pub(super) stick_mean: [f64; 2],
    /// `+1` or `-1` where the stick reversed while the camera still carried the old way:
    /// that way is held at no rate until the camera turns too or the stick stops.
    suppressed_cam_sign: [f64; 2],
    /// The smoothed time from a frame's input to its warp (seconds, 0 before the first).
    pub(super) span: f64,
    /// NVIDIA's library turns the picture: the soft knee keeps its reach; ours has none to fear, and a smoother one.
    pub(super) knee: bool,
    pub(super) prev_view: Option<View>,
    pub(super) prev_consumed: Option<ConsumedInput>,
}

impl PoseTracker {
    pub(super) fn new(tuning: CameraTuning) -> Self {
        Self {
            tuning,
            consumed: ConsumedInput::default(),
            live_mouse: (0, 0),
            correction: [0.0; 2],
            orbit: Orbit::default(),
            latest: None,
            budget: 0.7,
            mouse_history: VecDeque::with_capacity(512),
            stick_generation: 0,
            stick_rx: 0.0,
            stick_ry: 0.0,
            mouse_yaw: AxisCalibrator::new(6.0, 4000.0, 2e-5),
            mouse_pitch: AxisCalibrator::new(6.0, 4000.0, 2e-5),
            cam_rate: [0.0; 2],
            cam_rate_ns: 0,
            frame_s: 0.0,
            stick_mean: [0.0; 2],
            suppressed_cam_sign: [0.0; 2],
            span: 0.0,
            knee: false,
            prev_view: None,
            prev_consumed: None,
        }
    }

    pub(super) fn consume_mouse(&mut self, ts: u64) {
        (self.consumed.mouse_x, self.consumed.mouse_y) = self.live_mouse;
        self.consumed.mouse_ts = ts;
    }

    pub(super) fn push_mouse(&mut self, ts_ns: u64, x: i64, y: i64) {
        self.live_mouse = (x, y);
        if self.mouse_history.len() >= 512 {
            self.mouse_history.pop_front();
        }
        self.mouse_history.push_back(MouseSample { ts_ns, x, y });
    }

    pub(super) fn live_mouse_at(&self, target: u64, base: ConsumedInput) -> (i64, i64) {
        self.mouse_history
            .iter()
            .rev()
            .find(|s| s.ts_ns <= target && s.ts_ns > base.mouse_ts)
            .map_or((base.mouse_x, base.mouse_y), |s| (s.x, s.y))
    }

    /// The report before holds until this poll. The timestamp, the direction and both totals change together, so a snapshot sees them together.
    pub(super) fn integrate_stick(&mut self, ts_ns: u64, generation: u64, rx: f32, ry: f32) {
        let prev_ts = self.consumed.stick_ts;
        if ts_ns == 0 || ts_ns < prev_ts {
            return;
        }
        let elapsed = ts_ns - prev_ts;
        if prev_ts == 0 || generation != self.stick_generation || elapsed > STICK_FRESH_NS {
            // The old direction never counts across a pause or a look lock.
            self.consumed.stick_epoch = self.consumed.stick_epoch.wrapping_add(1);
        } else if elapsed != 0 {
            let dt = elapsed as f64 * 1e-9;
            let (sx, sy) = stick_curve(self.stick_rx, self.stick_ry);
            self.consumed.stick_x += (sx * dt * STICK_SCALE).round() as i64;
            self.consumed.stick_y += (sy * dt * STICK_SCALE).round() as i64;
        }
        self.consumed.stick_ts = ts_ns;
        self.stick_generation = generation;
        (self.stick_rx, self.stick_ry) = (rx, ry);
    }

    /// Forgets all that was learned of the camera's recent motion: the stick's rate, the
    /// frame time and the warp's timing too, so a missed present or a cut never lets a
    /// stale rate lead the next frame.
    pub(super) fn reset_prediction(&mut self) {
        self.orbit = Orbit::default();
        self.correction = [0.0; 2];
        self.cam_rate = [0.0; 2];
        self.cam_rate_ns = 0;
        self.frame_s = 0.0;
        self.stick_mean = [0.0; 2];
        self.suppressed_cam_sign = [0.0; 2];
        self.span = 0.0;
        self.mouse_history.clear();
        for a in [&mut self.mouse_yaw, &mut self.mouse_pitch] {
            a.reset();
        }
    }

    /// The mouse's turn rate (radians a second) from its last reports up to `cutoff`: over
    /// as many as make 16 counts and at least 8 ms, back to 150 ms, so a slow pan (a count
    /// every few milliseconds) reads as evenly as a fast one. `None` once they stopped.
    fn mouse_rate(&self, cutoff: u64) -> Option<[f64; 2]> {
        let mut iter = self.mouse_history.iter().rev().skip_while(|s| s.ts_ns > cutoff);
        let last = iter.next()?;
        let gap = cutoff.saturating_sub(last.ts_ns);
        if gap >= 80_000_000 {
            return None;
        }
        let mut first = last;
        let mut reports = 0u64;
        for s in iter {
            let span = last.ts_ns.saturating_sub(s.ts_ns);
            if span > 150_000_000 {
                break;
            }
            first = s;
            reports += 1;
            let travel = ((last.x - s.x) as f64).hypot((last.y - s.y) as f64);
            if travel >= 16.0 && span >= 8_000_000 {
                break;
            }
        }
        let span = last.ts_ns.saturating_sub(first.ts_ns);
        if reports == 0 || span < 8_000_000 {
            return None;
        }
        // Stopped: nothing for three report intervals (at least 12 ms).
        if gap > (3 * span / reports).max(12_000_000) {
            return None;
        }
        let counts = [(last.x - first.x) as f64, (last.y - first.y) as f64];
        if counts == [0.0; 2] {
            return None;
        }
        let seconds = span.max(cutoff.saturating_sub(first.ts_ns).saturating_sub(2_000_000)) as f64 * 1e-9;
        Some([self.mouse_yaw.weighted_scale() * counts[0] / seconds, self.mouse_pitch.weighted_scale() * counts[1] / seconds])
    }

    /// The stick's turn rate (radians a second): the camera's own last measured rate, each
    /// axis scaled by how the stick stands now against its mean over that frame. An axis let
    /// go, reversed or barely held foretells nothing; one pushed further at most a quarter
    /// more. A stick report older than 50 ms or a camera rate older than 150 ms: nothing.
    pub(super) fn stick_rate(&self, now: u64) -> [f64; 2] {
        if self.consumed.stick_ts == 0
            || now.saturating_sub(self.consumed.stick_ts) >= STICK_FRESH_NS
            || self.cam_rate_ns == 0
            || now.saturating_sub(self.cam_rate_ns) >= 150_000_000
        {
            return [0.0; 2];
        }
        let (sx, sy) = stick_curve(self.stick_rx, self.stick_ry);
        let held = |now: f64, mean: f64| if mean.abs() < 0.02 || now * mean <= 0.0 { 0.0 } else { (now / mean).min(1.25) };
        let rate = [
            self.cam_rate[0] * held(sx, self.stick_mean[0]),
            self.cam_rate[1] * held(sy, self.stick_mean[1]) * self.tuning.stick_pitch,
        ];
        let part = slow_fade(rate[0].hypot(rate[1]));
        rate.map(|r| r * part)
    }

    pub(super) fn missed_present(&mut self) {
        self.prev_view = None;
        self.prev_consumed = None;
        self.latest = None;
        self.reset_prediction();
    }

    /// The turn for the warp of the frame drawn with `view` after input `c`, at `now`;
    /// `delay` nanoseconds of input left out; `reset` forgets first. `reach_deg` is the
    /// most a frame turns before the camera's, frame rate's and zoom's shares.
    pub(super) fn predict(&mut self, view: &View, c: ConsumedInput, now: u64, delay: u64, reset: bool, reach_deg: f64) -> Prediction {
        let prev = self.prev_view.zip(self.prev_consumed);
        self.prev_view = Some(*view);
        self.prev_consumed = Some(c);
        let Some((v, p)) = prev else { return Prediction::default() };
        let (yaw, pitch, jump) = observed_camera_delta(&v, view);
        let dt = c.frame_ns.saturating_sub(p.frame_ns);
        if reset
            || !c.compatible(p)
            || dt == 0
            || dt > 120_000_000
            || yaw.hypot(pitch) > 0.61
            || jump > 6.0
            || (v.fov - view.fov).abs() > 0.12
            || dot3(axis(&v, 1), axis(view, 1)) < 0.9
        {
            self.reset_prediction();
            return Prediction::default();
        }
        let mouse = [(c.mouse_x - p.mouse_x) as f64, (c.mouse_y - p.mouse_y) as f64];
        let stick = [(c.stick_x - p.stick_x) as f64 / STICK_SCALE, (c.stick_y - p.stick_y) as f64 / STICK_SCALE];
        let observed = [yaw, pitch];
        let error = [yaw - self.correction[0], pitch - self.correction[1]];
        if stick == [0.0; 2] {
            self.mouse_yaw.observe_mouse(mouse[0], yaw, c.scale[0], p.scale[0]);
            self.mouse_pitch.observe_mouse(mouse[1], pitch, c.scale[1], p.scale[1]);
        }
        // The camera's own rate: a slow pan smoothed over about a quarter second, a fast turn
        // over about a frame. A slow pan's unevenness is all there is to see; a fast turn's
        // start and stop must be followed.
        let seconds = dt as f64 * 1e-9;
        self.frame_s = if self.frame_s == 0.0 { seconds } else { self.frame_s + (seconds - self.frame_s) * 0.1 };
        let frame_s = self.frame_s.max(1e-4);
        let seen = [yaw / frame_s, pitch / frame_s];
        let fresh = self.cam_rate_ns != 0 && now.saturating_sub(self.cam_rate_ns) < 150_000_000;
        let speed = seen[0].hypot(seen[1]).max(self.cam_rate[0].hypot(self.cam_rate[1])).to_degrees();
        let quick = ((speed - 4.0) / 36.0).clamp(0.0, 1.0);
        let follow = if fresh { 1.0 - (-seconds / (0.27 - 0.233 * quick)).exp() } else { 1.0 };
        let prev_stick_mean = self.stick_mean;
        // A frame can span two polls one time and three the next: only the mean goes by the reports' own times.
        let continuous = c.stick_epoch == p.stick_epoch && p.stick_ts != 0;
        let sampled = continuous && c.stick_ts > p.stick_ts;
        let unchanged = continuous && c.stick_ts == p.stick_ts && stick == [0.0; 2] && now.saturating_sub(c.stick_ts) < STICK_FRESH_NS;
        let new_stick_mean = if sampled {
            let stick_s = (c.stick_ts - p.stick_ts) as f64 * 1e-9;
            stick.map(|axis| axis / stick_s)
        } else if unchanged {
            // Nothing new was read, which is not letting go: the last direction stays, and foretells nothing again below.
            prev_stick_mean
        } else if p.stick_ts == 0 && c.stick_ts == 0 {
            stick.map(|axis| axis / seconds)
        } else {
            // The first poll, a clock that went back, an old report or a broken run.
            [0.0; 2]
        };
        for i in 0..2 {
            let stick_reversed = prev_stick_mean[i] * new_stick_mean[i] < 0.0;
            if self.suppressed_cam_sign[i] != 0.0 {
                if new_stick_mean[i].abs() < 0.02 || stick_reversed {
                    self.suppressed_cam_sign[i] = 0.0;
                } else if seen[i] * self.suppressed_cam_sign[i] > 0.0 || unchanged && seen[i] == 0.0 {
                    // The camera still carries the old way: no rate across frames.
                    self.cam_rate[i] = 0.0;
                    continue;
                } else {
                    self.suppressed_cam_sign[i] = 0.0;
                    self.cam_rate[i] = seen[i];
                    continue;
                }
            }
            if self.cam_rate[i] * seen[i] < 0.0 {
                // The camera reversed on this axis: at once, not eased the old way.
                self.cam_rate[i] = seen[i];
            } else if stick_reversed {
                // The stick reversed while the camera still carries the old way: that way
                // is held at no rate until the camera turns too.
                let old_sign = if self.cam_rate[i] != 0.0 {
                    self.cam_rate[i].signum()
                } else if seen[i] != 0.0 {
                    seen[i].signum()
                } else {
                    0.0
                };
                self.suppressed_cam_sign[i] = old_sign;
                self.cam_rate[i] = 0.0;
            } else {
                self.cam_rate[i] += (seen[i] - self.cam_rate[i]) * follow;
            }
        }
        self.cam_rate_ns = now;
        self.stick_mean = new_stick_mean;
        let input_turn = mouse != [0.0; 2] || stick != [0.0; 2];
        if !c.first && !c.vehicle {
            self.orbit.observe(&v, view, input_turn);
        }
        // A newer camera the render thread read, where it went on: its input snapshot stands
        // in for this frame's for what is still to come.
        let newer = self.latest.filter(|(n, b)| {
            let (x, y, d) = observed_camera_delta(view, n);
            delay == 0
                && b.compatible(c)
                && b.frame_ns > c.frame_ns
                && b.frame_ns <= now
                && b.frame_ns - c.frame_ns < 55_000_000
                && (n.fov - view.fov).abs() < 0.015
                && (b.mouse_x != c.mouse_x || b.mouse_y != c.mouse_y || b.stick_x != c.stick_x || b.stick_y != c.stick_y)
                && x.hypot(y) < 0.15
                && d < 0.6
                && dot3(axis(n, 1), axis(view, 1)) > 0.99
        });
        let (base, b) = newer.unwrap_or((*view, c));
        let (lx, ly, _) = observed_camera_delta(view, &base);
        let (mx, my) = if delay == 0 { self.live_mouse } else { self.live_mouse_at(now.saturating_sub(delay), b) };
        let remaining = [(mx - b.mouse_x) as f64, (my - b.mouse_y) as f64];
        // Polls not yet taken and the held stick carried on: whether the stick still drives
        // the camera, not how far it turns it.
        let mut pad = [(self.consumed.stick_x - b.stick_x) as f64 / STICK_SCALE, (self.consumed.stick_y - b.stick_y) as f64 / STICK_SCALE];
        let elapsed = now.saturating_sub(self.consumed.stick_ts);
        if self.consumed.stick_ts != 0 && elapsed < STICK_FRESH_NS {
            let (sx, sy) = stick_curve(self.stick_rx, self.stick_ry);
            let seconds = elapsed.min(35_000_000) as f64 * 1e-9;
            pad[0] += sx * seconds;
            pad[1] += sy * seconds;
        }
        let use_mouse = remaining != [0.0; 2] || (pad == [0.0; 2] && (mouse != [0.0; 2] || (stick == [0.0; 2] && b.mouse_ts >= b.stick_ts)));
        let ts = if use_mouse { b.mouse_ts } else { b.stick_ts };
        // The warp runs a few milliseconds earlier or later after the frame's input from one
        // frame to the next while frames show at an even pace: the turn of the even time.
        let consumed = if use_mouse { c.mouse_ts } else { c.stick_ts };
        let span = now.saturating_sub(consumed) as f64 * 1e-9;
        let mut even = 1.0;
        if consumed > 0 && span > 0.002 && span < 0.1 {
            self.span = if self.span == 0.0 { span } else { self.span + (span - self.span) * 0.08 };
            even = (self.span / span).clamp(0.6, 1.6);
        }
        let mut raw = [lx, ly];
        let valid = if use_mouse {
            // A camera that stood still while the mouse did needs only the newest anchor for the first flick after.
            let start = if p.mouse_ts == b.mouse_ts && observed == [0.0; 2] { b } else { p };
            anchors_valid(start, b, self.consumed.mouse_ts.max(b.mouse_ts), now)
        } else {
            ts > 0 && now.saturating_sub(ts) < 100_000_000
        };
        if valid {
            // The even time from the input foretold from (this frame's or a newer one's).
            let whole = if self.span > 0.0 { self.span } else { span.min(0.1) };
            let reach = if span > 0.0 { whole * (now.saturating_sub(ts) as f64 * 1e-9 / span).clamp(0.0, 1.0) } else { 0.0 };
            let turn = if use_mouse {
                // Many counts are the turn itself. A few are a count more or less from frame
                // to frame, a large part of a slow pan's step: there the turn is the mouse's
                // rate over the even time.
                let cutoff = now.saturating_sub(delay);
                let rate = self.mouse_rate(cutoff).unwrap_or([0.0; 2]);
                let phase = phase(&self.mouse_history, cutoff);
                let scale = [self.mouse_yaw.weighted_scale(), self.mouse_pitch.weighted_scale()];
                let turn: [f64; 2] = std::array::from_fn(|i| {
                    let late = mouse_lead(remaining[i], scale[i], even, rate[i] * reach, phase[i]);
                    residual(late, observed[i], b.mouse_ts == p.mouse_ts && mouse == [0.0; 2])
                });
                let part = if reach > 0.0 { slow_fade(turn[0].hypot(turn[1]) / reach) } else { 1.0 };
                turn.map(|t| t * part)
            } else if pad != [0.0; 2] && sampled && self.consumed.stick_epoch == c.stick_epoch {
                self.stick_rate(now).map(|r| r * reach)
            } else {
                [0.0; 2]
            };
            for i in 0..2 {
                raw[i] += turn[i];
            }
        }
        // Less reach at longer frames; the correction is smoothed, never the camera drawn.
        let response = if c.first {
            0.006
        } else if c.vehicle {
            0.022
        } else {
            0.013
        };
        let alpha = 1.0 - (-seconds / response).exp();
        let time_gain = (0.0167 / seconds).clamp(0.45, 1.0);
        self.budget += (time_gain - self.budget) * 0.2;
        let profile = if c.first {
            1.0
        } else if c.vehicle {
            0.36
        } else {
            0.68
        };
        let zoom = (f64::from(view.fov) / 0.95).clamp(0.45, 1.0);
        let limit = reach_deg.to_radians() * profile * self.budget * zoom;
        let goal = radial_clamp(raw, limit, self.knee);
        for i in 0..2 {
            let old = self.correction[i];
            let weight = if old * goal[i] < 0.0 || goal[i] == 0.0 { alpha.max(0.88) } else { alpha };
            self.correction[i] += (goal[i] - old) * weight;
        }
        let mag = self.correction[0].hypot(self.correction[1]);
        if mag > limit {
            self.correction = self.correction.map(|x| x * limit / mag);
        }
        // The stick needs no learning. The mouse does, until its scale is known and held.
        let trusted = newer.is_some() || !use_mouse || [&self.mouse_yaw, &self.mouse_pitch].iter().any(|a| a.known && a.eased > 0.05);
        // In the first person the eye is carried on too, instead of an orbit.
        let translation = if c.first && !c.vehicle { translation(&v, view, now.saturating_sub(c.frame_ns), dt) } else { [0.0; 3] };
        Prediction {
            translation,
            before: p.frame_ns,
            turn: self.correction,
            radius: self.orbit.effective() * self.tuning.orbit,
            trusted,
            // Only a mouse that ever moved can be learning.
            calibrating: !trusted && !self.mouse_history.is_empty(),
            age_ms: if ts == 0 { 0.0 } else { (now.saturating_sub(ts) as f64 * 1e-6).min(100.0) },
            observed,
            error,
            raw,
            newer: newer.is_some(),
        }
    }
}

#[derive(Default, Debug)]
pub(super) struct Prediction {
    /// How far the eye goes, in metres.
    pub(super) translation: [f64; 3],
    /// When the frame it was foretold from read its camera.
    pub(super) before: u64,
    /// Radians right and up.
    pub(super) turn: [f64; 2],
    pub(super) radius: f64,
    pub(super) age_ms: f64,
    // (This, `raw` and `newer` are for the tests to look at.)
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) trusted: bool,
    /// Mouse input in use, its scale not yet known.
    pub(super) calibrating: bool,
    pub(super) observed: [f64; 2],
    pub(super) error: [f64; 2],
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) raw: [f64; 2],
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) newer: bool,
}

/// The part of a foretold turn that is made, by its speed (radians a second): none under
/// 1 degree a second, all from 4, a smoothstep between. A lead that small cannot be seen,
/// and its unevenness can.
pub(super) fn slow_fade(speed: f64) -> f64 {
    let t = ((speed.to_degrees() - 1.0) / 3.0).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn radial_clamp(turn: [f64; 2], limit: f64, knee: bool) -> [f64; 2] {
    let mag = turn[0].hypot(turn[1]);
    if !mag.is_finite() || mag < 1e-10 {
        return [0.0; 2];
    }
    let angle = if knee { soft_clamp(mag, limit) } else { smooth_angle(mag, limit) };
    turn.map(|x| x * angle / mag)
}

pub(super) fn smooth_angle(angle: f64, limit: f64) -> f64 {
    if limit > 0.0 { limit * (angle / limit).tanh() } else { 0.0 }
}

fn fresh(anchor: u64, stamp: u64) -> bool {
    anchor != 0 && anchor <= stamp && stamp - anchor <= 100_000_000
}

/// The earlier anchor can well be over 100 ms old at the present: it only had to be good when its camera was read.
fn anchors_valid(a: ConsumedInput, b: ConsumedInput, live: u64, now: u64) -> bool {
    a.compatible(b)
        && fresh(a.mouse_ts, a.frame_ns)
        && fresh(b.mouse_ts, b.frame_ns)
        && b.frame_ns <= now
        && now - b.frame_ns <= 100_000_000
        && a.mouse_ts <= b.mouse_ts
        && fresh(live, now)
}

/// Where between two of the mouse's reports `cutoff` is, in counts, from the last eight intervals; never across a pause.
fn phase(history: &VecDeque<MouseSample>, cutoff: u64) -> [f64; 2] {
    let mut samples = history.iter().rev().skip_while(|s| s.ts_ns > cutoff);
    let Some(last) = samples.next() else { return [0.0; 2] };
    let lag = cutoff - last.ts_ns;
    if lag >= 6_000_000 {
        return [0.0; 2];
    }
    let Some(first) = samples.nth(7) else { return [0.0; 2] };
    let span = last.ts_ns.saturating_sub(first.ts_ns);
    if !(1..=100_000_000).contains(&span) {
        return [0.0; 2];
    }
    [last.x - first.x, last.y - first.y].map(|counts| (counts as f64 * lag as f64 / span as f64).clamp(-0.5, 0.5))
}

/// The turn of so many counts: with few of them the rate over the even time counts between two, and what is left of it tapers off from two to four.
fn mouse_lead(counts: f64, gain: f64, even: f64, rate_lead: f64, phase: f64) -> f64 {
    let exact = counts * gain * even;
    let taper = ((4.0 - counts.abs()) * 0.5).clamp(0.0, 1.0);
    if counts * phase > 0.0 {
        return (counts + phase * taper) * gain * even;
    }
    if exact * rate_lead < 0.0 {
        return exact;
    }
    exact * (1.0 - taper) + rate_lead * taper
}

/// Two frames that took the same counts: the drawn turn is part of them already, and does not count a second time.
fn residual(late: f64, observed: f64, stale: bool) -> f64 {
    if !stale || late == 0.0 {
        return late;
    }
    if late * observed > 0.0 && late.abs() < observed.abs() { 0.0 } else { late - observed }
}

/// How far an eye that moves on would have come, for two frames and 15 cm at the most. (A turn about the eye must never see this.)
fn translation(previous: &View, current: &View, elapsed: u64, interval: u64) -> [f64; 3] {
    if interval == 0 || elapsed > 100_000_000 {
        return [0.0; 3];
    }
    let delta: [f64; 3] = std::array::from_fn(|i| current.to_world[3][i] - previous.to_world[3][i]);
    let distance = dot3(delta, delta).sqrt();
    if distance > 2.5 {
        return [0.0; 3];
    }
    let k = (elapsed as f64 / interval as f64).min(2.0).min(0.15 / distance.max(1e-12));
    delta.map(|v| v * k)
}

pub(super) fn translate(view: &mut View, delta: [f64; 3]) {
    for (i, d) in delta.into_iter().enumerate() {
        view.to_world[3][i] += d;
    }
    for i in 0..3 {
        view.from_world[3][i] = -dot3(axis(view, 3), axis(view, i));
    }
}

/// Whether anybody would see it: what is nearest but for the player's own hands (0.75 m) moves by half a pixel. (The third axis points back.)
pub(super) fn visible_translation(delta: [f64; 3], view: &View, size: [u32; 2]) -> bool {
    let [x, y, back] = [0, 1, 2].map(|i| dot3(axis(view, i), delta));
    let dx = (view.to_clip[0][0] * x).abs() + back.abs();
    let dy = (view.to_clip[1][1] * y).abs() + back.abs();
    (dx * f64::from(size[0])).hypot(dy * f64::from(size[1])) >= 0.75 + back
}

pub(super) fn axis(v: &View, row: usize) -> [f64; 3] {
    std::array::from_fn(|i| v.to_world[row][i])
}

/// The pivot a third-person camera turns about: for an orbit, position = pivot + radius *
/// back. Poorly explained moves and radii that disagree lower the confidence.
#[derive(Default)]
pub(super) struct Orbit {
    pub(super) radius: f64,
    pub(super) confidence: f64,
}

impl Orbit {
    pub(super) fn observe(&mut self, prev: &View, cur: &View, driven: bool) {
        let back: [f64; 3] = std::array::from_fn(|i| cur.to_world[2][i] - prev.to_world[2][i]);
        let moved: [f64; 3] = std::array::from_fn(|i| cur.to_world[3][i] - prev.to_world[3][i]);
        let angle_sq = dot3(back, back);
        if !driven || angle_sq < 0.003_f64.powi(2) {
            if dot3(moved, moved) > 0.0004 {
                self.confidence *= 0.65;
            }
            return;
        }
        let r = dot3(moved, back) / angle_sq;
        let residual: [f64; 3] = std::array::from_fn(|i| moved[i] - r * back[i]);
        if !(0.45..=6.0).contains(&r) || dot3(residual, residual) > 0.12 * dot3(moved, moved) {
            self.confidence *= 0.55;
        } else if self.confidence < 0.05 {
            self.radius = r;
            self.confidence = 0.1;
        } else if (r - self.radius).abs() > 0.35 * self.radius {
            self.confidence *= 0.5;
        } else {
            self.radius += (r - self.radius) * 0.18;
            self.confidence = (self.confidence + 0.14).min(1.0);
        }
    }

    pub(super) fn effective(&self) -> f64 {
        self.radius * ((self.confidence - 0.25) / 0.75).clamp(0.0, 1.0)
    }
}

/// The one tracker, made at first use with the camera controls of the environment.
pub(super) static POSE: OnceLock<Mutex<PoseTracker>> = OnceLock::new();

pub(super) fn pose() -> std::sync::MutexGuard<'static, PoseTracker> {
    POSE.get_or_init(|| Mutex::new(PoseTracker::new(*super::camera_tuning()))).lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn norm3(v: [f64; 3]) -> [f64; 3] {
    let l = dot3(v, v).sqrt();
    if l > 1e-12 { v.map(|x| x / l) } else { [0.0; 3] }
}

/// `v` turned by `angle` radians about the unit axis `k` (counter-clockwise looking down `k`).
fn rotate_axis(v: [f64; 3], k: [f64; 3], angle: f64) -> [f64; 3] {
    let (s, c) = angle.sin_cos();
    let kxv = cross3(k, v);
    let kdv = dot3(k, v);
    std::array::from_fn(|i| v[i] * c + kxv[i] * s + k[i] * kdv * (1.0 - c))
}

/// A soft knee: a fast flick reaches `limit` smoothly and never passes it.
pub(super) fn soft_clamp(x: f64, limit: f64) -> f64 {
    if limit <= 0.0 {
        return 0.0;
    }
    let knee = limit * 0.75;
    let a = x.abs();
    if a <= knee {
        x
    } else {
        let excess = a - knee;
        let span = limit - knee;
        (knee + span * (excess / (excess + span))).copysign(x)
    }
}

/// The turn from camera `prev` to `cur`: heading right about the world's up axis (Z), pitch
/// up by elevation, and how far the eye moved.
pub(super) fn observed_camera_delta(prev: &View, cur: &View) -> (f64, f64, f64) {
    let f_prev = axis(prev, 2).map(|x| -x);
    let f_cur = axis(cur, 2).map(|x| -x);
    let dyaw = (f_prev[1] * f_cur[0] - f_prev[0] * f_cur[1]).atan2(f_prev[0] * f_cur[0] + f_prev[1] * f_cur[1]);
    let elevation = |f: [f64; 3]| f[2].atan2(f[0].hypot(f[1]));
    let dpitch = elevation(f_cur) - elevation(f_prev);
    let moved: [f64; 3] = std::array::from_fn(|i| cur.to_world[3][i] - prev.to_world[3][i]);
    (dyaw, dpitch, dot3(moved, moved).sqrt())
}

/// `rendered` turned right by `yaw` and up by `pitch` radians about its eye.
#[cfg(test)]
pub(super) fn build_target_view(rendered: &View, yaw: f64, pitch: f64) -> View {
    orbit_view(rendered, yaw, pitch, 0.0)
}

/// `rendered` turned right by `yaw_right_rad` and up by `pitch_up_rad` (heading about the
/// world's Z, pitch about the turned right axis), the eye kept or, with a `radius`, moved
/// about the pivot that far behind it (at most 5 cm).
pub(super) fn orbit_view(rendered: &View, yaw_right_rad: f64, pitch_up_rad: f64, radius: f64) -> View {
    let right0 = axis(rendered, 0);
    let back0 = axis(rendered, 2);
    let fwd0 = back0.map(|x| -x);
    let pos0 = axis(rendered, 3);
    let w_up = [0.0, 0.0, 1.0];
    let yaw_angle = -yaw_right_rad;
    let right1 = norm3(rotate_axis(right0, w_up, yaw_angle));
    let fwd1 = norm3(rotate_axis(fwd0, w_up, yaw_angle));
    let cur_pitch = dot3(fwd1, w_up).clamp(-1.0, 1.0).asin();
    const MAX_PITCH: f64 = 1.48;
    let bound = MAX_PITCH.max(cur_pitch.abs());
    let clamped_dp = (cur_pitch + pitch_up_rad).clamp(-bound, bound) - cur_pitch;
    let fwd2 = norm3(rotate_axis(fwd1, right1, clamped_dp));
    let up2 = norm3(cross3(right1, fwd2));
    let right2 = norm3(cross3(fwd2, up2));
    let back2 = fwd2.map(|x| -x);
    // The pivot stays; the eye moves at most 5 cm even where a noisy radius meets a fast turn.
    let shift: [f64; 3] = std::array::from_fn(|i| radius * (back2[i] - back0[i]));
    let gain = 0.05 / dot3(shift, shift).sqrt().max(0.05);
    let pos: [f64; 3] = std::array::from_fn(|i| pos0[i] + gain * shift[i]);
    let to_world = [
        [right2[0], right2[1], right2[2], 0.0],
        [up2[0], up2[1], up2[2], 0.0],
        [back2[0], back2[1], back2[2], 0.0],
        [pos[0], pos[1], pos[2], 1.0],
    ];
    let from_world = [
        [right2[0], up2[0], back2[0], 0.0],
        [right2[1], up2[1], back2[1], 0.0],
        [right2[2], up2[2], back2[2], 0.0],
        [-dot3(pos, right2), -dot3(pos, up2), -dot3(pos, back2), 1.0],
    ];
    View { to_world, from_world, ..*rendered }
}

#[cfg(test)]
#[path = "camera_tests.rs"]
mod camera_tests;
