//! The benchmark of the menu's advisor: finds the settings that reach a goal on this PC. A scene that goes on by what it measures.
//!
//! From Darner's `optimise.rs` and `bench_run.rs`: the goals, their limits, the values tried and how one is picked are its. It flies a camera along a
//! route; here the player stands at [`STOPS`] on that route, put there as in any scene, and every value is measured at each of them.
//!
//! `LARP_BENCHMARK=<goal>` runs it instead of a scene, and only with a data folder that is a copy: [`ready`] makes that and says how the game has to be
//! started. The settings are tried out, none is written. What came of it is in `benchmark.txt` there, as lines for `settings.ini` ([`results`]).
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::go::{Height, Stop};
use super::Step;

/// By their place in the menu's list.
pub(crate) const GOALS: [&str; 7] = ["Stable 30", "Best FPS", "Balanced", "Max quality", "Native", "Low latency", "Stable 60"];
const MOST_FPS: usize = 1;
const MAX_QUALITY: usize = 3;
const NATIVE: usize = 4;
const LOW_LATENCY: usize = 5;

/// Places on Darner's route through the city: x, y, which way (degrees; 0 is north). The height is found by falling.
const STOPS: [(f32, f32, f32); 3] = [(-668.0, 125.0, 180.0), (-666.0, -93.0, 180.0), (-440.3, -431.1, 0.0)];
/// The data folder's copy, beside the player's.
const FOLDER: &str = "benchmark";
const RESULTS: &str = "benchmark.txt";
/// Says that the folder is a copy of ours.
const COPY: &str = "this is a copy.txt";
/// After a change, before it is measured; how long each value is; the check of what was picked.
const SETTLES: u128 = 6_000;
const MEASURES: u128 = 10_000;
const CHECKS: u128 = 20_000;

type Value = &'static [(&'static str, &'static str)];

/// Something that is tuned: its values from the best picture down, and what a step down costs the picture.
#[derive(Clone, Copy)]
struct Tuned {
    weight: f32,
    values: &'static [Value],
}

const MODES: Tuned = Tuned {
    weight: 1.0,
    values: &[&[("upscaler_mode", "quality")], &[("upscaler_mode", "balanced")], &[("upscaler_mode", "performance")], &[("upscaler_mode", "ultra performance")]],
};
const BEST_MODES: Tuned = Tuned {
    weight: 1.0,
    values: &[&[("upscaler_mode", "native")], &[("upscaler_mode", "quality")], &[("upscaler_mode", "balanced")], &[("upscaler_mode", "performance")]],
};
const OTHERS: [Tuned; 3] = [
    Tuned { weight: 0.8, values: &[&[("texture_detail", "full")], &[("texture_detail", "1 level down")], &[("texture_detail", "2 levels down")]] },
    Tuned { weight: 0.7, values: &[&[("draw_scale", "100%")], &[("draw_scale", "80%")], &[("draw_scale", "60%")]] },
    Tuned {
        weight: 0.6,
        values: &[
            &[("crowd_density", "100%"), ("traffic_density", "100%")],
            &[("crowd_density", "65%"), ("traffic_density", "65%")],
            &[("crowd_density", "40%"), ("traffic_density", "40%")],
        ],
    },
];

/// What the frames of one value were like: how many a second, and in milliseconds the slowest hundredth's fastest and the slowest.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Measure {
    fps: f32,
    p99: f32,
    worst: f32,
}

impl Measure {
    fn of(times: &[f32]) -> Option<Measure> {
        let mut sorted: Vec<f32> = times.iter().copied().filter(|t| t.is_finite() && *t > 0.0).collect();
        if sorted.len() < 100 {
            return None;
        }
        sorted.sort_unstable_by(f32::total_cmp);
        let n = sorted.len();
        Some(Measure { fps: 1000.0 * n as f32 / sorted.iter().sum::<f32>(), p99: sorted[(n * 99).div_ceil(100) - 1], worst: sorted[n - 1] })
    }

    /// Whether that is good enough for a goal. (Two hundredths are noise.)
    fn passes(&self, goal: usize) -> bool {
        const SLACK: f32 = 1.02;
        let within = |fps: f32, p99: f32, worst: f32| self.fps * SLACK >= fps && self.p99 <= p99 * SLACK && self.worst <= worst * SLACK;
        match goal {
            0 => within(30.0, 36.0, 50.0),
            2 => within(45.0, 33.4, f32::INFINITY),
            // (With the upscaler off it wants the same.)
            MAX_QUALITY | NATIVE => within(30.0, 50.0, f32::INFINITY),
            6 => within(60.0, 20.0, 33.4),
            MOST_FPS => self.p99 <= 2.0 * SLACK * 1000.0 / self.fps,
            _ => self.p99 <= 1.5 * SLACK * 1000.0 / self.fps,
        }
    }
}

/// The usual "1% low" and "0.1% low": what the slowest hundredth and thousandth of the frames took on average, in milliseconds.
fn lows(times: &[f32]) -> Option<[f32; 2]> {
    let mut sorted: Vec<f32> = times.iter().copied().filter(|t| t.is_finite() && *t > 0.0).collect();
    if sorted.len() < 100 {
        return None;
    }
    sorted.sort_unstable_by(|a, b| b.total_cmp(a));
    let mean = |n: usize| sorted[..n].iter().sum::<f32>() / n as f32;
    Some([mean(sorted.len().div_ceil(100)), mean(sorted.len().div_ceil(1000))])
}

/// A run: what was measured of the first values together, of each other one in the place of its first, and of what was picked.
pub(super) struct Bench {
    goal: usize,
    tuned: Vec<Tuned>,
    fixed: Vec<(&'static str, &'static str)>,
    times: Vec<((usize, usize), Vec<f32>)>,
    checks: Vec<f32>,
    picks: Option<Vec<usize>>,
    file: PathBuf,
}

impl Bench {
    /// `can`: whether an option of this program can be changed here.
    fn new(goal: usize, file: PathBuf, can: impl Fn(&str) -> bool) -> Bench {
        let modes = match goal {
            NATIVE => None,
            MAX_QUALITY => Some(BEST_MODES),
            _ => Some(MODES),
        };
        let tuned: Vec<_> = modes.into_iter().chain(OTHERS).filter(|t| t.values[0].iter().all(|(key, _)| can(key))).collect();
        // The title needs a positive rate for its game clock. Use the highest menu
        // choice for the temporary benchmark, without writing the player's settings.
        let mut fixed = vec![("frame_rate", "240"), ("frame_generation", "off")];
        match goal {
            NATIVE => fixed.push(("upscaler_mode", "native")),
            LOW_LATENCY => fixed.push(("reflex", "on")),
            _ => {}
        }
        fixed.retain(|(key, _)| can(key));
        let others = tuned.iter().enumerate().flat_map(|(i, t)| (1..t.values.len()).map(move |v| (i, v)));
        let times = std::iter::once((0, 0)).chain(others).map(|which| (which, Vec::new())).collect();
        Bench { goal, tuned, fixed, times, checks: Vec::new(), picks: None, file }
    }

    /// All first values but for one.
    fn with(&self, (which, value): (usize, usize)) -> Vec<usize> {
        let mut picks = vec![0; self.tuned.len()];
        if let Some(pick) = picks.get_mut(which) {
            *pick = value;
        }
        picks
    }

    fn values(&self, picks: &[usize]) -> impl Iterator<Item = (&'static str, &'static str)> {
        self.tuned.iter().zip(picks).flat_map(|(t, &pick)| t.values[pick]).copied().collect::<Vec<_>>().into_iter()
    }

    fn sets(&self, picks: &[usize]) -> impl Iterator<Item = Step> {
        self.values(picks).map(|(key, value)| Step::Set(key.into(), value.into()))
    }

    fn go(at: usize) -> Step {
        let (x, y, heading) = STOPS[at];
        Step::Go(Stop { name: format!("stop{}", at + 1), x, y, z: Height::Air(Some(20.0)), heading: Some(heading) })
    }

    /// The time of day of every measure. (It goes on, and the light and the streets change with it.)
    const NOON: Step = Step::Clock(12, 0);

    /// Measures what was set just before, once it has settled. What it asked for while it did is waited for too.
    fn measure(name: String, ms: u128) -> [Step; 4] {
        [Step::Ready(30_000), Step::Wait(SETTLES), Step::Ready(30_000), Step::Measure(name, ms)]
    }

    /// The steps up to where it is decided.
    pub(super) fn steps(&self) -> Vec<Step> {
        let mut steps = vec![Self::NOON, Step::Weather("am_sunny".into())];
        steps.extend(self.fixed.iter().map(|&(key, value)| Step::Set(key.into(), value.into())));
        for at in 0..STOPS.len() {
            // (The first values are measured first: the place is not to be still coming in then.)
            steps.extend([Self::go(at), Step::Ready(120_000), Step::Wait(SETTLES)]);
            for (i, &(which, _)) in self.times.iter().enumerate() {
                steps.push(Self::NOON);
                steps.extend(self.sets(&self.with(which)));
                steps.extend(Self::measure(i.to_string(), MEASURES));
            }
        }
        steps.push(Step::Decide);
        steps
    }

    /// The frames of one measure.
    pub(super) fn takes(&mut self, name: &str, times: Vec<f32>) {
        match name.parse::<usize>().ok().and_then(|i| self.times.get_mut(i)) {
            Some((_, all)) => all.extend(times),
            None => self.checks.extend(times),
        }
    }

    fn measured(&self, which: (usize, usize)) -> Option<Measure> {
        // (The first value of anything is the first of all.)
        let which = if which.1 == 0 { (0, 0) } else { which };
        self.times.iter().find(|(w, _)| *w == which).and_then(|(_, times)| Measure::of(times))
    }

    /// How many times as good a value is as the first: in frames a second, or for the least delay in the slow frames' time.
    fn gain(&self, which: (usize, usize)) -> Option<f32> {
        let (first, this) = (self.measured((0, 0))?, self.measured(which)?);
        Some(if self.goal == LOW_LATENCY { first.p99 / this.p99 } else { this.fps / first.fps })
    }

    /// What is expected of these together.
    fn expected(&self, picks: &[usize]) -> Option<Measure> {
        let first = self.measured((0, 0))?;
        let all: f32 = picks.iter().enumerate().filter_map(|(i, &v)| self.gain((i, v))).product();
        Some(Measure { fps: first.fps * all, p99: first.p99 / all, worst: first.worst / all })
    }

    /// The best picture that reaches the goal; for the most frames and the least delay, whatever gains three hundredths or more.
    fn choose(&self) -> Vec<usize> {
        let mut picks = vec![0; self.tuned.len()];
        if matches!(self.goal, MOST_FPS | LOW_LATENCY) {
            for (i, t) in self.tuned.iter().enumerate() {
                let mut kept = 1.0;
                for v in 1..t.values.len() {
                    if let Some(gain) = self.gain((i, v)).filter(|gain| *gain >= kept * 1.03) {
                        (picks[i], kept) = (v, gain);
                    }
                }
            }
            return picks;
        }
        while self.expected(&picks).is_some_and(|m| !m.passes(self.goal)) {
            // (The most frames for what the picture loses.)
            let mut best: Option<(f32, usize, usize)> = None;
            for (i, t) in self.tuned.iter().enumerate() {
                let Some(now) = self.gain((i, picks[i])) else { continue };
                for v in picks[i] + 1..t.values.len() {
                    let Some(gain) = self.gain((i, v)).map(|gain| gain / now).filter(|gain| *gain > 1.01) else { continue };
                    let worth = gain.ln() / (t.weight * (v - picks[i]) as f32);
                    if best.is_none_or(|(most, ..)| worth > most) {
                        best = Some((worth, i, v));
                    }
                }
            }
            let Some((_, i, v)) = best else { break };
            picks[i] = v;
        }
        // (That may be more than was needed: each goes back up as far as the goal lets it. What costs the picture most is first.)
        for i in 0..picks.len() {
            let enough = |v: &usize| {
                let mut other = picks.clone();
                other[i] = *v;
                self.expected(&other).is_some_and(|m| m.passes(self.goal))
            };
            if let Some(v) = (0..picks[i]).find(enough) {
                picks[i] = v;
            }
        }
        picks
    }

    /// Everything was measured: what is to be checked, or, once it was, what came of it. An error: too little was measured.
    pub(super) fn decide(&mut self) -> Result<Vec<Step>, String> {
        if self.picks.is_some() {
            return self.write().map(|()| Vec::new());
        }
        if self.measured((0, 0)).is_none() {
            return Err("the benchmark has too few frames of its first values".into());
        }
        let picks = self.choose();
        let mut steps: Vec<_> = self.sets(&picks).collect();
        for at in 0..STOPS.len() {
            steps.extend([Self::go(at), Step::Ready(60_000), Self::NOON]);
            steps.extend(Self::measure("check".into(), CHECKS));
        }
        steps.push(Step::Decide);
        self.picks = Some(picks);
        Ok(steps)
    }

    /// The lines of `benchmark.txt`. The menu reads those of [`Measure`]s word by word (`f1/bench_run.rs`) and passes over others with a `#`.
    fn text(&self) -> Result<(String, Measure), String> {
        let picks = self.picks.as_deref().unwrap_or_default();
        let checked = Measure::of(&self.checks).ok_or("the benchmark has too few frames of what it picked")?;
        let reached = if checked.passes(self.goal) { "reached" } else { "not reached" };
        let says = |m: Measure| format!("{:.1} fps, 99 of 100 frames within {:.1} ms, the longest {:.1} ms", m.fps, m.p99, m.worst);
        let slow = |name: &str, times: &[f32]| {
            lows(times).map_or(String::new(), |[one, tenth]| {
                format!("# lows, {name}: 1% {:.1} fps ({one:.1} ms), 0.1% {:.1} fps ({tenth:.1} ms), of {} frames\n", 1000.0 / one, 1000.0 / tenth, times.len())
            })
        };
        let mut text = format!("# {}: {reached}\n# picked: {}\n", GOALS[self.goal], says(checked));
        text += &slow("picked", &self.checks);
        for (which, times) in &self.times {
            let which = *which;
            let name = match which {
                (0, 0) => "the best picture".into(),
                (i, v) => self.tuned[i].values[v].iter().map(|(key, value)| format!("{key} = {value}")).collect::<Vec<_>>().join(", "),
            };
            text += &format!("# {name}: {}\n", self.measured(which).map_or("too few frames".into(), says));
            text += &slow(&name, times);
        }
        for (key, value) in self.values(picks) {
            text += &format!("{key} = {value}\n");
        }
        Ok((text, checked))
    }

    fn write(&self) -> Result<(), String> {
        let (text, checked) = self.text()?;
        let reached = if checked.passes(self.goal) { "reached" } else { "not reached" };
        text.lines().for_each(|line| tracing::info!("benchmark: {line}"));
        std::fs::write(&self.file, &text).map_err(|e| format!("{}: {e}", self.file.display()))?;
        crate::panels::notice("Benchmark", format!("{} {reached}: {:.0} fps", GOALS[self.goal], checked.fps));
        Ok(())
    }
}

/// The player's data folder of this game.
static DATA: OnceLock<PathBuf> = OnceLock::new();

/// The run that `LARP_BENCHMARK` asks for. `data`: the data folder of this game. An error: it is not run.
pub(super) fn asked(data: &Path) -> Option<Result<Bench, String>> {
    let _ = DATA.set(data.to_owned());
    let goal = std::env::var("LARP_BENCHMARK").ok().filter(|text| !text.trim().is_empty())?;
    Some((|| {
        let goal = goal.trim().parse::<usize>().ok().filter(|&goal| goal < GOALS.len()).ok_or_else(|| format!("LARP_BENCHMARK={goal}: want 0 to {}", GOALS.len() - 1))?;
        // (The player is put elsewhere, and the title may save.)
        if !data.join(COPY).is_file() {
            return Err(format!("{} is no copy made for the benchmark", data.display()));
        }
        let there = crate::settings::shown();
        Ok(Bench::new(goal, data.join(RESULTS), |key| there.iter().any(|o| o.def.key == key && o.fixed.is_none())))
    })())
}

fn copy_folder(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let to = to.join(entry.file_name());
        if entry.file_type()?.is_dir() { copy_folder(&entry.path(), &to)? } else { std::fs::copy(entry.path(), &to).map(|_| ())? }
    }
    Ok(())
}

/// Where the copy of `data` is, the folder all of the player's profiles share.
fn place(data: &Path) -> Option<PathBuf> {
    Some(data.parent()?.join(FOLDER).join(data.file_name()?))
}

/// Copies the saves of the profile in `own` and the settings in `data` to where the benchmark plays, and gives the root of that data folder.
fn copy(own: &Path, data: &Path) -> Result<PathBuf, String> {
    let to = place(data).ok_or("the data folder is in no other")?;
    let root = to.parent().ok_or("the data folder is in no other")?.to_owned();
    let said = |e: std::io::Error| format!("{}: {e}", to.display());
    let mark = to.join(COPY);
    if to.exists() && !mark.is_file() {
        return Err(format!("{} is there, and no copy of ours", to.display()));
    }
    std::fs::create_dir_all(&to).map_err(said)?;
    std::fs::write(&mark, "Made for the benchmark of the settings advisor, anew for each run.\n").map_err(said)?;
    // (What is left of the run before would be mixed with it.)
    for old in [to.join("saves"), to.join("temp")].iter().filter(|old| old.is_dir()) {
        std::fs::remove_dir_all(old).map_err(said)?;
    }
    let _ = std::fs::remove_file(to.join(RESULTS));
    copy_folder(&own.join("saves"), &to.join("saves")).map_err(said)?;
    if data.join("settings.ini").is_file() {
        std::fs::copy(data.join("settings.ini"), to.join("settings.ini")).map_err(said)?;
    }
    Ok(root)
}

/// Makes the copy the benchmark plays in, and says with which variables the game has to be started for it. It ends by itself. The player's own data
/// is only read.
pub fn ready(goal: usize) -> Result<Vec<(&'static str, String)>, String> {
    if goal >= GOALS.len() {
        return Err("there is no such goal".into());
    }
    let own = DATA.get().ok_or("the game has no data folder yet")?;
    let root = copy(own, &shared().ok_or("the game has no data folder yet")?)?;
    let text = |path: OsString| path.into_string().map_err(|path| format!("{} has letters that cannot be handed on", path.display()));
    let back = text(std::env::var_os("LARP_DATA_DIR").unwrap_or_default())?;
    Ok(vec![("LARP_DATA_DIR", text(root.into())?), (BACK, back), (RUN, goal.to_string()), ("LARP_SCENE_END", "quit".into())])
}

const RUN: &str = "LARP_BENCHMARK";
/// The player's `LARP_DATA_DIR`, for the way back; empty: there was none.
const BACK: &str = "LARP_BENCHMARK_BACK";
/// The results of a run the player ended.
pub(crate) const CANCELLED: &str = "# cancelled\n";

fn shared() -> Option<PathBuf> {
    crate::player::profiles::data_folder().or_else(|| DATA.get().cloned())
}

/// The copy that [`ready`] made.
pub(crate) fn copied() -> Option<PathBuf> {
    place(&shared()?).filter(|to| to.join(COPY).is_file())
}

/// Whether this run is the benchmark's, begun by [`ready`].
pub(crate) fn runs() -> bool {
    static RUNS: OnceLock<bool> = OnceLock::new();
    *RUNS.get_or_init(|| std::env::var_os(RUN).is_some_and(|goal| !goal.is_empty()) && std::env::var_os(BACK).is_some())
}

/// The run is over: the player's game begins again.
pub(super) fn goes_back() {
    let back = std::env::var(BACK).ok().filter(|root| !root.is_empty()).map(|root| ("LARP_DATA_DIR", root));
    crate::system::again(back.into_iter().collect(), ["LARP_DATA_DIR", BACK, RUN, "LARP_SCENE_END"].map(String::from).to_vec());
}

/// The player ends the run.
pub(crate) fn cancel() {
    if let Some(data) = DATA.get() {
        if let Err(e) = std::fs::write(data.join(RESULTS), CANCELLED) {
            tracing::warn!("benchmark: {e}");
        }
    }
    goes_back();
}

/// What the last run found: a text whose lines with a `#` tell of it, and whose others are lines of `settings.ini`.
pub fn results() -> Option<String> {
    std::fs::read_to_string(place(&shared()?)?.join(RESULTS)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two hundred frames for each value: `ms(which)`.
    fn bench(goal: usize, ms: impl Fn((usize, usize)) -> f32) -> Bench {
        let mut b = Bench::new(goal, PathBuf::new(), |_| true);
        for i in 0..b.times.len() {
            let t = ms(b.times[i].0);
            b.takes(&i.to_string(), vec![t; 200]);
        }
        b
    }

    #[test]
    fn benchmark_steps_use_choices_accepted_by_the_live_settings_parser() {
        for goal in 0..GOALS.len() {
            let mut b = bench(goal, |_| 33.0);
            assert!(b.fixed.contains(&("frame_rate", "240")));
            for step in b.steps().into_iter().chain(b.decide().unwrap()) {
                if let Step::Set(key, value) = step {
                    assert!(crate::settings::named(&key, &value).unwrap().is_some(), "{key} = {value}");
                }
            }
            // The results contain only the picks, never the temporary frame cap or generation setting.
            assert!(!b.values(b.picks.as_ref().unwrap()).any(|(key, _)| matches!(key, "frame_rate" | "frame_generation")));
        }
        let mut locked = Bench::new(NATIVE, PathBuf::new(), |_| false);
        locked.takes("0", vec![30.0; 200]);
        let steps = locked.steps();
        assert!(!steps.iter().any(|s| matches!(s, Step::Set(..))));
        assert_eq!(steps.iter().filter(|s| matches!(s, Step::Measure(..))).count(), STOPS.len());
        assert_eq!(locked.decide().unwrap().iter().filter(|s| matches!(s, Step::Measure(..))).count(), STOPS.len());
    }

    #[test]
    fn the_best_picture_that_reaches_the_goal_is_picked() {
        // 25 frames a second at first: half the pixels give a third more, and textures nothing.
        let ms = |which| match which {
            (0, 1) => 36.0,
            (0, 2) => 30.0,
            (0, 3) => 25.0,
            _ => 40.0,
        };
        assert_eq!(bench(0, ms).choose(), [2, 0, 0, 0]);
        assert_eq!(bench(0, |_| 30.0).choose(), [0; 4], "it was reached at once");
        assert_eq!(bench(0, |_| 60.0).choose(), [0; 4], "nothing helps, so the picture stays");
        assert_eq!(bench(MOST_FPS, ms).choose(), [3, 0, 0, 0]);
        // (Without the upscaler's modes.)
        assert_eq!(bench(NATIVE, |which| if which == (1, 2) { 20.0 } else { 40.0 }).choose(), [0, 2, 0]);
    }

    #[test]
    fn it_measures_all_decides_and_checks() {
        let mut b = bench(0, |_| 30.0);
        let measures = b.steps().iter().filter(|s| matches!(s, Step::Measure(..))).count();
        assert_eq!(measures, STOPS.len() * (1 + 3 + 2 + 2 + 2));
        assert_eq!(b.steps().last(), Some(&Step::Decide));
        let checks = b.decide().unwrap();
        assert_eq!(checks.iter().filter(|s| matches!(s, Step::Measure(name, _) if name == "check")).count(), STOPS.len());
        assert!(b.decide().is_err(), "nothing was checked");
        assert!(Bench::new(0, PathBuf::new(), |_| true).decide().is_err(), "nothing was measured");
        // What cannot be changed here is left out.
        assert_eq!(Bench::new(0, PathBuf::new(), |key| key == "draw_scale").times.len(), 3);
    }

    #[test]
    fn every_measure_is_at_noon_and_begins_with_nothing_left_to_make() {
        let mut b = bench(0, |_| 30.0);
        for steps in [b.steps(), b.decide().unwrap()] {
            let mut from = 0;
            for at in (0..steps.len()).filter(|&i| matches!(steps[i], Step::Measure(..))) {
                assert!(steps[from..at].contains(&Step::Clock(12, 0)));
                assert!(steps[from..at].contains(&Step::Wait(SETTLES)));
                assert!(matches!(steps[at - 1], Step::Ready(_)));
                from = at + 1;
            }
        }
    }

    #[test]
    fn the_lows_are_means_of_the_slowest_frames() {
        assert_eq!(lows(&[10.0; 99]), None);
        let mut times = vec![10.0; 2000];
        times[..20].fill(30.0);
        times[500] = 100.0;
        times[7] = 60.0;
        times[8] = f32::NAN;
        // (1999 are left: twenty of them, and two.)
        assert_eq!(lows(&times), Some([(100.0 + 60.0 + 18.0 * 30.0) / 20.0, 80.0]));
    }

    #[test]
    fn the_results_keep_their_lines_and_get_the_lows_beside_them() {
        let mut b = bench(0, |_| 25.0);
        b.decide().unwrap();
        b.takes("check", vec![20.0; 200]);
        let text = b.text().unwrap().0;
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines[..3], [
            "# Stable 30: reached",
            "# picked: 50.0 fps, 99 of 100 frames within 20.0 ms, the longest 20.0 ms",
            "# lows, picked: 1% 50.0 fps (20.0 ms), 0.1% 50.0 fps (20.0 ms), of 200 frames",
        ]);
        assert!(lines.contains(&"# the best picture: 40.0 fps, 99 of 100 frames within 25.0 ms, the longest 25.0 ms"));
        assert!(lines.contains(&"# lows, draw_scale = 80%: 1% 40.0 fps (25.0 ms), 0.1% 40.0 fps (25.0 ms), of 200 frames"));
        assert!(lines.iter().filter(|line| !line.starts_with('#')).all(|line| line.contains(" = ")));
    }

    #[test]
    fn it_plays_in_a_copy_and_leaves_other_folders_alone() {
        let root = std::env::temp_dir().join(format!("tequila-bench-{}", std::process::id()));
        let data = root.join("0000ABCD");
        std::fs::create_dir_all(data.join("saves/a")).unwrap();
        std::fs::write(data.join("saves/a/0"), "one").unwrap();
        let settings = "frame_rate = 60\nframe_generation = 2x\n";
        std::fs::write(data.join("settings.ini"), settings).unwrap();
        let to = copy(&data, &data).unwrap().join("0000ABCD");
        assert_eq!(std::fs::read_to_string(to.join("saves/a/0")).unwrap(), "one");
        // A cancelled run leaves its settings and result in the copy alone.
        std::fs::write(to.join("settings.ini"), "frame_rate = 240\nframe_generation = off\n").unwrap();
        std::fs::write(to.join(RESULTS), CANCELLED).unwrap();
        assert_eq!(std::fs::read_to_string(data.join("settings.ini")).unwrap(), settings);
        assert!(!data.join(RESULTS).exists());
        // What the run left in the copy is gone the next time, and the player's own is as it was.
        std::fs::write(to.join("saves/a/1"), "two").unwrap();
        copy(&data, &data).unwrap();
        assert!(!to.join(RESULTS).exists());
        assert_eq!(std::fs::read_to_string(to.join("settings.ini")).unwrap(), settings);
        assert!(!to.join("saves/a/1").exists() && data.join("saves/a/0").is_file());
        std::fs::remove_file(to.join(COPY)).unwrap();
        assert!(copy(&data, &data).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
