//! Where the title's own programs run in the place of Tequila's: the pack has both (`docs/MAKING_THE_PACK.md`, form 82).
//!
//! The switches are Tequila's. `LARP_SHADER_REPLACE=0` (or `off`) asks for all of them, unless a folder has that name; a folder says nothing here, for
//! the programs in it are made for the classic version's bindings. `LARP_SHADER_REPLACE_SKIP=<hash>,<hash>` asks for some, and
//! `LARP_STEADY_SHADOW_EDGES=0` for the four that draw the edge of the sun's shadow. `LARP_PC_RENDER_TITLES` is the native version's own word: `1`, or hashes
//! with `+` between them. On NVIDIA's Blackwell cards the drivers 616 to 620 make one of Tequila's programs wrong; there the title's runs.
//! And where a driver's compiler crashes on one of the four of the shadow's edge ([`super::broken`]), the title's runs, too: with none at all the tiles of
//! 16 x 16 pixels it is for keep what was in them, and people stand in blocks of light and shadow. `LARP_SHADOW_CRASH_FALLBACK=0`: none, as before.
//!
//! The mesh programs written for the native version alone (`shaders/native`, form 83) stand beside the title's own, which have the usual form.
//! `LARP_NATIVE_MESHES=0` asks for those, and so do the words above.
//!
//! From Tequila's `crates/larp-gpu/src/shader_replace.rs` (GPL-3.0-or-later).
//!
//! What they need is compiled before play like all else: the names of kept pipelines come from the programs' code, and what says that nothing is
//! missing goes by [`named`] too.
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};

use super::pack::{NATIVE, Pack, TITLES};

/// They average the edge of the sun's shadow over two or four angles in each picture. The title takes one, and its edge flickers under a car that moves.
const EDGES: [u64; 4] = [SHADOW, 0x922e_1d0e_e1e1_9a85, SHADOW_ALPHA, 0xbe6c_e5d8_49d5_1127];
const SHADOW: u64 = 0x191e_caed_66ee_a3b1;
const SHADOW_ALPHA: u64 = 0xab54_55fc_6abb_804f;
const BLACKWELL_SHADOWS: [u64; 2] = [SHADOW, SHADOW_ALPHA];

static SHADOW_FAILS: AtomicBool = AtomicBool::new(false);
/// Those of [`EDGES`] the driver's compiler crashes on, a bit for each.
static CRASHED: AtomicU8 = AtomicU8::new(0);

#[derive(Debug, Default, PartialEq)]
struct Asked {
    all: bool,
    some: Vec<u64>,
    /// None of `shaders/native`.
    meshes: bool,
}

fn hashes(list: &str, between: char) -> impl Iterator<Item = u64> + '_ {
    list.split(between).map(str::trim).filter(|h| !h.is_empty()).filter_map(|h| {
        let hash = u64::from_str_radix(h.trim_start_matches("0x").trim_start_matches("0X"), 16).ok().filter(|&h| h > 1);
        if hash.is_none() && !matches!(h, "0" | "1") {
            tracing::warn!("PC renderer: {h:?} is no program's hash");
        }
        hash
    })
}

impl Asked {
    fn of(value: impl Fn(&str) -> Option<String>, is_folder: impl Fn(&Path) -> bool) -> Asked {
        let said = |name: &str| value(name).unwrap_or_default().trim().to_owned();
        let off = |v: &str| v == "0" || v.eq_ignore_ascii_case("off");
        let (replace, titles) = (said("LARP_SHADER_REPLACE"), said("LARP_PC_RENDER_TITLES"));
        let mut some: Vec<u64> = hashes(&titles, '+').chain(hashes(&said("LARP_SHADER_REPLACE_SKIP"), ',')).collect();
        if off(&said("LARP_STEADY_SHADOW_EDGES")) {
            some.extend(EDGES);
        }
        some.sort_unstable();
        some.dedup();
        Asked { all: titles == "1" || off(&replace) && !is_folder(Path::new(&replace)), some, meshes: off(&said("LARP_NATIVE_MESHES")) }
    }

    fn wants(&self, hash: u64) -> bool {
        self.all || self.some.binary_search(&hash).is_ok()
    }
}

fn asked() -> &'static Asked {
    static ASKED: OnceLock<Asked> = OnceLock::new();
    ASKED.get_or_init(|| Asked::of(|name| std::env::var(name).ok(), Path::is_dir))
}

/// Whether the title's own program is to run in the place of ours.
pub(super) fn wanted(hash: u64) -> bool {
    wanted_with(hash, asked(), SHADOW_FAILS.load(Relaxed)) || among(CRASHED.load(Relaxed), hash)
}

/// Whether `hash` is one of the [`EDGES`] whose bits are in `crashed`.
fn among(crashed: u8, hash: u64) -> bool {
    crashed != 0 && EDGES.iter().position(|&edge| edge == hash).is_some_and(|i| crashed >> i & 1 != 0)
}

/// Of the programs of pipelines the driver's compiler crashes on, as [`super::broken`] writes them: the bits of [`EDGES`].
fn edges_in<'a>(programs: impl IntoIterator<Item = &'a str>) -> u8 {
    let hashes = programs.into_iter().filter_map(|of| u64::from_str_radix(of.strip_prefix("compute ")?, 16).ok());
    hashes.filter_map(|hash| EDGES.iter().position(|&edge| edge == hash)).fold(0, |bits, i| bits | 1 << i)
}

fn falls_back(value: Option<&str>) -> bool {
    !value.is_some_and(|v| v.trim() == "0" || v.trim().eq_ignore_ascii_case("off"))
}

/// The list of what the driver's compiler crashes on was read, or has grown. (A crash on the title's own leaves its bit, too: then neither is made.)
pub(super) fn crashed_on(broken: &super::broken::Broken) {
    let on = falls_back(std::env::var("LARP_SHADOW_CRASH_FALLBACK").ok().as_deref());
    let programs = if on { broken.programs() } else { Vec::new() };
    CRASHED.store(edges_in(programs.iter().map(String::as_str)), Relaxed);
}

fn wanted_with(hash: u64, asked: &Asked, shadow_fails: bool) -> bool {
    asked.wants(hash) || shadow_fails && BLACKWELL_SHADOWS.contains(&hash)
}

/// Whether ours of `shaders/native` runs in the place of the title's own.
pub(super) fn instead(hash: u64) -> bool {
    !asked().meshes && !wanted(hash)
}

/// Another text for another choice; nothing for the usual one. (The card and its driver stand for the fault of theirs. What a compiler crashed on is
/// named: who has such a list from before has the title's own compiled before play, too.)
pub(super) fn named() -> String {
    let Asked { all, some, meshes } = asked();
    let meshes = if *meshes { "meshes" } else { "" };
    if *all { "titles".into() } else { some.iter().map(|hash| format!("{hash:016x}")).chain([meshes.to_owned()]).chain(crashed().map(|hash| format!("crashed {hash:016x}"))).collect() }
}

/// Those of [`EDGES`] whose title's own stand in for what the compiler crashes on.
fn crashed() -> impl Iterator<Item = u64> {
    let bits = CRASHED.load(Relaxed);
    EDGES.into_iter().filter(move |&hash| among(bits, hash))
}

/// For the log: how many of them run, once.
pub(super) fn says(pack: &Pack) {
    let asked = asked();
    let there: Vec<_> = pack.of_form(TITLES).filter(|&(hash, _)| wanted(hash)).collect();
    if asked.all || !asked.some.is_empty() {
        let without: Vec<_> = asked.some.iter().filter(|&hash| !there.iter().any(|(h, _)| h == hash)).map(|hash| format!("{hash:016x}")).collect();
        let without = if without.is_empty() { String::new() } else { format!("; the pack has none of the title's for {}", without.join(", ")) };
        tracing::info!("PC renderer: {} of the title's own programs run in the place of Tequila's{without}", there.len());
    }
    let native: Vec<_> = pack.of_form(NATIVE).map(|(hash, _)| hash).collect();
    if !native.is_empty() {
        let run = native.iter().filter(|&&hash| instead(hash)).count();
        tracing::info!("PC renderer: {run} of {} mesh programs written for this version run in the place of the title's own", native.len());
    }
    if SHADOW_FAILS.load(Relaxed) && BLACKWELL_SHADOWS.iter().any(|&hash| !asked.wants(hash)) {
        let missing = BLACKWELL_SHADOWS.iter().any(|&hash| !there.iter().any(|&(h, _)| h == hash));
        let which = if !missing { "the title's own runs" } else { "the pack has no other, and shadows may be wrong" };
        tracing::warn!("PC renderer: this driver makes Tequila's programs for the sun's shadow wrong on this card: {which}");
    }
    for hash in crashed() {
        let which = if there.iter().any(|&(h, _)| h == hash) { "the title's own runs (LARP_SHADOW_CRASH_FALLBACK=0: none)" } else { "the pack has no other, and shadows may stand in blocks" };
        tracing::warn!("PC renderer: this driver's compiler crashes on Tequila's program {hash:016x} for the sun's shadow: {which}");
    }
}

/// The card everything is drawn with. `driver`: its version, as Windows counts.
pub(super) fn for_card(vendor: u32, name: &str, driver: u64) {
    let fails = fails(vendor, name, driver) && !crate::panels::f1::base::rig::on_wine();
    SHADOW_FAILS.store(fails, Relaxed);
}

fn fails(vendor: u32, name: &str, driver: u64) -> bool {
    let name = name.to_ascii_uppercase();
    let mut words = name.split_ascii_whitespace();
    let blackwell = words.clone().any(|word| word == "BLACKWELL")
        || !words.clone().any(|word| matches!(word, "ADA" | "QUADRO"))
            && words.any(|word| word == "RTX")
            && words.next().is_some_and(|model| {
                let digits = model.strip_suffix("TI").or_else(|| model.strip_suffix('D')).unwrap_or(model);
                matches!(digits.as_bytes(), [b'5', b'0', b'1'..=b'9', b'0'..=b'9'])
            });
    // (32.0.16.1692 is NVIDIA's 616.92.)
    let (build, revision) = ((driver >> 16 & 0xffff) as u32, (driver & 0xffff) as u32);
    vendor == super::driver_profile::NVIDIA && blackwell && revision < 10_000 && (61600..62100).contains(&(build % 10 * 10_000 + revision))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(said: &[(&str, &str)]) -> Asked {
        Asked::of(|name| said.iter().find(|s| s.0 == name).map(|s| s.1.to_owned()), |path| path == Path::new("off") || path == Path::new(r"C:\replace"))
    }

    #[test]
    fn tequilas_switches_say_which_programs_are_the_titles() {
        assert_eq!(of(&[]), Asked::default());
        assert_eq!(of(&[("LARP_SHADER_REPLACE", r"C:\replace")]), Asked::default(), "the launcher always names a folder");
        assert_eq!(of(&[("LARP_SHADER_REPLACE", "off")]), Asked::default(), "a folder of that name");
        assert!(of(&[("LARP_SHADER_REPLACE", "0")]).all && of(&[("LARP_SHADER_REPLACE", " OFF ")]).all && of(&[("LARP_PC_RENDER_TITLES", "1")]).all);
        let some = of(&[("LARP_SHADER_REPLACE_SKIP", " 0x00000000000000AB, ,not,191ecaed66eea3b1"), ("LARP_PC_RENDER_TITLES", "cd+0000000000000009")]);
        assert_eq!(some, Asked { some: vec![9, 0xab, 0xcd, EDGES[0]], ..Asked::default() });
        assert!(of(&[("LARP_NATIVE_MESHES", "0")]).meshes && of(&[("LARP_NATIVE_MESHES", "off")]).meshes && !of(&[("LARP_NATIVE_MESHES", "1")]).meshes);
        assert!(some.wants(0xab) && !some.wants(0xac));
        let edges = of(&[("LARP_STEADY_SHADOW_EDGES", "0")]);
        assert!(!edges.all && EDGES.iter().all(|&hash| edges.wants(hash)));
    }

    /// (dreedpro's RTX 5070 Ti with 616.64: 922e1d0ee1e19a85 and be6ce5d849d51127, and people in blocks of light.)
    #[test]
    fn the_titles_own_stand_in_for_shadows_the_compiler_crashes_on() {
        let bits = edges_in(["compute 922e1d0ee1e19a85", "compute be6ce5d849d51127", "compute 0000000000000007", "mesh 191ecaed66eea3b1 with pixel ab5455fc6abb804f", "x"]);
        assert_eq!(EDGES.map(|hash| among(bits, hash)), [false, true, false, true]);
        assert!(!among(bits, 7) && !among(u8::MAX, 7) && EDGES.iter().all(|&hash| !among(0, hash)));
        assert_eq!(edges_in(EDGES.map(|hash| format!("compute {hash:016x}")).iter().map(String::as_str)), 0b1111);
        assert!(falls_back(None) && falls_back(Some("1")) && !falls_back(Some(" 0 ")) && !falls_back(Some("OFF")));
    }

    #[test]
    fn the_drivers_fault_is_known_by_card_and_version() {
        let version = |revision: u64| 32 << 48 | 16 << 16 | revision;
        for (revision, is) in [(1599, false), (1600, true), (1692, true), (2099, true), (2100, false)] {
            assert_eq!(fails(0x10de, "NVIDIA GeForce RTX 5070 Ti", version(revision)), is);
        }
        assert!(!fails(0x10de, "RTX 5090", 0) && !fails(0x10de, "RTX 5090", 15 << 16 | 9144) && !fails(0x1002, "RTX 5090", version(1692)));
        assert!(["RTX 4090", "Quadro RTX 5000", "RTX 5000 Ada Generation", "RTX 500", "RTX 50000"].iter().all(|name| !fails(0x10de, name, version(1692))));
        assert!(["RTX 5060 Ti", "RTX 5070TI", "RTX 5090 Laptop GPU", "RTX PRO 6000 Blackwell"].iter().all(|name| fails(0x10de, name, version(1692))));
    }

    #[test]
    fn blackwell_shadow_fallback_covers_both_flat_and_alpha_shaders() {
        let default = Asked::default();
        for hash in BLACKWELL_SHADOWS {
            assert!(!wanted_with(hash, &default, false));
            assert!(wanted_with(hash, &default, true));
        }
        assert!(!wanted_with(0x922e_1d0e_e1e1_9a85, &default, true));
        assert!(!wanted_with(0xbe6c_e5d8_49d5_1127, &default, true));
    }
}
