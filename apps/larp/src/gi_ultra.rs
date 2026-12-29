//! Ultra GI reflection ranges, adapted from aqu1nex (VODKA #533),
//! Nerr/larp-nerr f73e22b and sov87's larp-rt-ultra.
//! Adapted from NEAT v0.2.0 (clemthohere/NEAT-Xbox-compatibility-layer), GPL-3.0-or-later
//! Each frame reset computes reciprocals of the three range lengths (`0x80`, `0x90`, `0xa0`).
//! The unused Ultra preset ships with three zero denominators (`[1.0; 4]`).
//! This loader pass sees only the table. The Screen Probes spacing latch is
//! patched in the mapped retail image by `larp_hle::rtultra::install`.
//!
//! `LARP_GI_ULTRA_RANGE` selects the repaired `[min, max]` roughness range written into Ultra:
//! - unset / `medium` (default): `[0.75, 1.0]` (console Medium ranges, reciprocal 4.0)
//! - `wide`: `[0.90, 1.0]` (keeps RT reflections active on rougher surfaces up to 0.90, reciprocal 10.0)
//! - `max`: `[0.95, 1.0]` (closest safe finite range to Ultra's shipped 1.0 cutoff, reciprocal 20.0)
//! - `<min>,<max>`: custom finite floats with `0.0 <= min < max <= 1.0` and `max - min >= 0.05`
//!
//! The same table says at which levels reflections are traced on half the grid. Full-detail
//! reflections (`full_reflections`, from VK v0.9.2, GPL-3.0-or-later) take that one choice of
//! Ultra's for the levels below it: no other cost of Ultra's, no code of the title's and no
//! shader changed. The switches were found by Beer and came by way of larp-more-better.

pub(super) const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
pub(super) const TABLE: u32 = 0x06b4_d760;
const ROW: usize = 0x100;
pub(super) const SIZE: usize = ROW * 4;

const RANGES: [usize; 3] = [0x80, 0x90, 0xa0];
const MIN_SPAN: f32 = 0.05;
const DEFAULT_RANGE: (f32, f32) = (0.75, 1.0);
const SHIPPED: [[f32; 4]; 4] = [
    [0.5, 1.0, 0.5, 0.5],
    [0.75, 1.0, 0.75, 0.75],
    [0.0, 0.25, 0.0, 0.0],
    [1.0; 4],
];

fn valid_range(min: f32, max: f32) -> bool {
    // Allow rounding at the 0.05 boundary after parsing decimal inputs.
    min.is_finite() && max.is_finite() && min >= 0.0 && max <= 1.0 && max - min >= MIN_SPAN - 1e-6
}

/// Parses `LARP_GI_ULTRA_RANGE` into a validated `(min, max)` pair.
fn parse_range(raw: &str) -> Option<(f32, f32)> {
    let s = raw.trim().to_ascii_lowercase();
    match s.as_str() {
        "" | "medium" | "default" => Some(DEFAULT_RANGE),
        "wide" => Some((0.90, 1.0)),
        "max" => Some((0.95, 1.0)),
        other => {
            let (a, b) = other.split_once(',')?;
            let min: f32 = a.trim().parse().ok()?;
            let max: f32 = b.trim().parse().ok()?;
            valid_range(min, max).then_some((min, max))
        }
    }
}

/// Configured `(min, max)` range from `LARP_GI_ULTRA_RANGE`, falling back to Medium (`0.75..1.0`).
fn configured_range() -> (f32, f32) {
    match std::env::var("LARP_GI_ULTRA_RANGE") {
        Ok(raw) => match parse_range(&raw) {
            Some(pair) => pair,
            None => {
                tracing::warn!(
                    value = raw,
                    "reflections: invalid LARP_GI_ULTRA_RANGE (expected medium|wide|max|min,max with span >= 0.05), using 0.75..1.0"
                );
                DEFAULT_RANGE
            }
        },
        Err(_) => DEFAULT_RANGE,
    }
}

/// Validate all twelve entries before changing the prepared copy, then write
/// `[min, max, min, min]` into Ultra's three reflection ranges without touching
/// Ultra's resolution or ray count.
fn repair_with(table: &mut [u8], min: f32, max: f32) -> bool {
    if table.len() != SIZE || !valid_range(min, max) {
        return false;
    }
    for (row, expected) in SHIPPED.iter().enumerate() {
        for range in RANGES {
            for (word, value) in expected.iter().enumerate() {
                let at = row * ROW + range + word * 4;
                if table[at..at + 4] != value.to_le_bytes() {
                    return false;
                }
            }
        }
    }
    let replacement = [min, max, min, min];
    for range in RANGES {
        let base = 3 * ROW + range;
        for (word, value) in replacement.iter().enumerate() {
            table[base + word * 4..base + word * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    true
}

/// Validate all twelve entries and repair Ultra using [`configured_range`].
/// Keeps the `bool` shape `run.rs` already calls (`table.is_some_and(repair)`).
pub(super) fn repair(table: &mut [u8]) -> bool {
    let (min, max) = configured_range();
    let repaired = repair_with(table, min, max);
    if repaired {
        tracing::debug!(min, max, "reflections: Ultra GI range (LARP_GI_ULTRA_RANGE)");
    }
    repaired
}

/// A level's three switches for the half grid, one for each kind of surface.
const HALF_GRID: usize = 0x20;
const HALF: [u8; 12] = [1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0];
const FULL: [u8; 12] = [0; 12];

/// The places in `table` to write [`FULL`] over [`HALF`]: every level below Ultra. None if a
/// level is not as shipped.
fn half_grids(table: &[u8]) -> Option<[usize; 3]> {
    let at = |row: usize| row * ROW + HALF_GRID;
    let is = |row: usize, grid: [u8; 12]| table.get(at(row)..at(row) + grid.len()) == Some(&grid[..]);
    ((0..3).all(|row| is(row, HALF)) && is(3, FULL)).then_some([at(0), at(1), at(2)])
}

/// Has reflections traced on the full grid at every level, if the option asks
/// (`full_reflections`, `LARP_FULL_REFLECTIONS`) and the title is the one we know.
///
/// # Safety
/// `base` is the title's mapped image with the hash `hash`; none of its threads runs yet.
pub(super) unsafe fn full_reflections(hash: &str, base: usize) {
    // Max Ray Tracing (`beer_rr`) has the full grid at every level already.
    if !larp_hle::settings::full_reflections() || larp_hle::rrtitle::armed() {
        return;
    }
    if hash != BUILD {
        tracing::warn!("reflections: full detail is not known for this game version");
        return;
    }
    let start = base + TABLE as usize;
    // SAFETY: the table is in the image, by contract; nothing writes it.
    let places = half_grids(unsafe { std::slice::from_raw_parts(start as *const u8, SIZE) });
    let Some(places) = places else {
        tracing::warn!("reflections: unrecognized quality table, left as it is");
        return;
    };
    // One level alone may change: each is whole by itself.
    // SAFETY: as above.
    match places.iter().try_for_each(|at| unsafe { larp_loader::patch(start + at, &HALF, &FULL) }) {
        Ok(()) => tracing::info!("reflections: full detail at every quality level"),
        Err(e) => tracing::warn!("reflections: full detail not set at every level: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_detail_changes_only_the_half_grids_below_ultra() {
        let mut table = fixture();
        assert_eq!(half_grids(&table), None, "not as shipped");
        for row in 0..4 {
            let at = row * ROW + HALF_GRID;
            table[at..at + 12].copy_from_slice(if row < 3 { &HALF } else { &FULL });
        }
        assert_eq!(half_grids(&table), Some([0x20, 0x120, 0x220]));
        assert_eq!(half_grids(&table[..SIZE - ROW]), None);
        for row in 0..4 {
            let mut other = table;
            other[row * ROW + HALF_GRID + 4] ^= 1;
            assert_eq!(half_grids(&other), None, "level {row}");
        }
        // The ranges repaired above are elsewhere, in either order.
        assert!(repair_with(&mut table, DEFAULT_RANGE.0, DEFAULT_RANGE.1));
        assert_eq!(half_grids(&table), Some([0x20, 0x120, 0x220]));
    }

    fn fixture() -> [u8; SIZE] {
        let mut table = [0xa5; SIZE];
        for (row, values) in SHIPPED.iter().enumerate() {
            for range in RANGES {
                for (word, value) in values.iter().enumerate() {
                    let at = row * ROW + range + word * 4;
                    table[at..at + 4].copy_from_slice(&value.to_le_bytes());
                }
            }
        }
        table
    }

    #[test]
    fn only_the_three_empty_ultra_ranges_change() {
        let mut table = fixture();
        let old = table;
        assert!(repair_with(&mut table, DEFAULT_RANGE.0, DEFAULT_RANGE.1));
        for offset in 0..SIZE {
            let expected = if (0x380..0x3b0).contains(&offset) {
                old[offset - 2 * ROW]
            } else {
                old[offset]
            };
            assert_eq!(table[offset], expected);
        }
        for range in RANGES {
            let at = 3 * ROW + range;
            let read = |i: usize| f32::from_le_bytes(table[i..i + 4].try_into().unwrap());
            assert_eq!((read(at + 4) - read(at)).recip(), 4.0);
        }
        let repaired = table;
        assert!(!repair_with(&mut table, DEFAULT_RANGE.0, DEFAULT_RANGE.1));
        assert_eq!(table, repaired);
    }

    #[test]
    fn wide_and_max_presets_write_finite_ultra_ranges() {
        assert_eq!(parse_range(""), Some((0.75, 1.0)));
        assert_eq!(parse_range("medium"), Some((0.75, 1.0)));
        assert_eq!(parse_range("wide"), Some((0.90, 1.0)));
        assert_eq!(parse_range("MAX"), Some((0.95, 1.0)));
        assert_eq!(parse_range("0.85, 1.0"), Some((0.85, 1.0)));
        assert_eq!(parse_range("1.0,1.0"), None);
        assert_eq!(parse_range("0.98,1.0"), None);
        assert_eq!(parse_range("-0.1,1.0"), None);
        assert_eq!(parse_range("0.5,1.2"), None);
        for invalid in ["bogus", "NaN,1", "0,inf", "1,0", "0,0.01"] {
            assert_eq!(parse_range(invalid), None);
        }

        for (name, min, reciprocal) in [("wide", 0.90, 10.0), ("max", 0.95, 20.0)] {
            let mut table = fixture();
            let (lo, hi) = parse_range(name).unwrap();
            assert!(repair_with(&mut table, lo, hi));
            for range in RANGES {
                let at = 3 * ROW + range;
                let read = |i: usize| f32::from_le_bytes(table[i..i + 4].try_into().unwrap());
                assert_eq!([read(at), read(at + 4), read(at + 8), read(at + 12)], [min, 1.0, min, min]);
                let recip = (read(at + 4) - read(at)).recip();
                assert!(recip.is_finite() && (recip - reciprocal).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn unexpected_or_truncated_tables_remain_intact() {
        let mut table = fixture();
        assert!(!repair_with(&mut table[..SIZE - 1], DEFAULT_RANGE.0, DEFAULT_RANGE.1));
        assert_eq!(table, fixture());
        for row in 0..4 {
            for range in RANGES {
                let mut table = fixture();
                table[row * ROW + range + 15] ^= 0x80;
                let before = table;
                assert!(!repair_with(&mut table, DEFAULT_RANGE.0, DEFAULT_RANGE.1));
                assert_eq!(table, before);
            }
        }
    }
}
