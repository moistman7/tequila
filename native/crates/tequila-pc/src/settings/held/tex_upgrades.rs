//! The title's cap on finer texture levels in one frame, raised while the card has room for them.
//!
//! The 8 GB tier can also run on a Small budget below 75% use. Larger tiers require Normal
//! pressure. The renderer separately paces uploads (`FINER_A_FRAME` in `render::files_card`).
//! `LARP_PC_FAST_TEX_UPGRADES=0` restores the previous tiers and thresholds, and
//! `LARP_PC_ENGINE_TEX_OPT=0` the 8 GB tier's single threshold (no [`GAP`]). A player's value
//! always wins, and `LARP_TITLE_TEX_UPGRADES=1` keeps the title's own cap.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

pub(super) const KEY: &str = "max_tex_upgrades_per_frame";

/// Allow for reported dedicated memory just below the nominal 8, 12 and 16 GiB.
const MIN_VRAM: u64 = 7 << 30;
const CALM_VRAM: u64 = 11 << 30;
const AMPLE_VRAM: u64 = 15 << 30;

/// The first step uses the effective DXGI budget. The larger steps use the target after reserve.
const MODEST: u8 = 8;
const MODEST_USE: u64 = 75;
const CALM: u8 = 10;
const CALM_USE: u64 = 86;
const AMPLE: u8 = 20;
const AMPLE_USE: u64 = 78;
/// Leave a step at its limit, and take it again only this many points below it.
const GAP: u64 = 4;

/// The step in force, or 0 for the title's own cap.
static STEP: AtomicU8 = AtomicU8::new(0);

/// What the card says of its memory, in bytes.
#[derive(Clone, Copy, Debug)]
struct Card {
    dedicated: u64,
    used: u64,
    /// What Windows and the player allow, or 0 while unknown.
    budget: u64,
    /// Little of it is left, or some was refused lately.
    short: bool,
    /// The upload worker classifies small budgets separately, even with room to spare.
    small: bool,
    tight: bool,
}

/// How much of `room`, which is what Windows lets us have, may be in use: Classic's reserve (`larp_gpu::cardmem`).
fn target(room: u64) -> u64 {
    room.saturating_sub((room / 32).max(160 << 20))
}

fn card() -> Card {
    let [used, budget] = crate::render::card_memory_used().unwrap_or_default();
    let (small, tight) = crate::render::card_memory_pressure();
    Card {
        dedicated: crate::render::card_memory(),
        used,
        budget,
        short: crate::render::card_memory_short(),
        small,
        tight,
    }
}

/// `gap`: the 8 GB tier keeps its distance too, as the larger ones always do.
fn step(was: u8, card: Card, fast: bool, gap: bool) -> u8 {
    let target = target(card.budget);
    if card.short || card.tight || target == 0 || card.dedicated < MIN_VRAM {
        return 0;
    }
    // Small describes the budget's size even on an idle 8 GB card. Only this tier may use it.
    if card.dedicated < CALM_VRAM {
        let most = if gap && was < MODEST { MODEST_USE - GAP } else { MODEST_USE };
        return if fast && card.used * 100 < card.budget * most { MODEST } else { 0 };
    }
    if card.small {
        return 0;
    }
    let (ample, calm) = if fast { (AMPLE_USE, CALM_USE) } else { (70, 80) };
    let under = |most: u64, held: bool| card.used * 100 < target * if held { most } else { most - GAP };
    if card.dedicated >= AMPLE_VRAM && under(ample, was >= AMPLE) {
        AMPLE
    } else if under(calm, was >= CALM) {
        CALM
    } else {
        0
    }
}

fn keeps_title() -> bool {
    static KEEPS: OnceLock<bool> = OnceLock::new();
    *KEEPS.get_or_init(|| std::env::var("LARP_TITLE_TEX_UPGRADES").is_ok_and(|v| v.trim() == "1"))
}

/// Once a frame: whether the step moved, so that the title has to be given its cap again.
pub(super) fn turns() -> bool {
    static FAST: OnceLock<bool> = OnceLock::new();
    static KEEPS_GAP: OnceLock<bool> = OnceLock::new();
    if keeps_title() {
        return false;
    }
    let (was, card) = (STEP.load(Ordering::Relaxed), card());
    let fast = *FAST.get_or_init(|| !super::no("LARP_PC_FAST_TEX_UPGRADES"));
    let gap = *KEEPS_GAP.get_or_init(|| !super::no("LARP_PC_ENGINE_TEX_OPT"));
    let now = step(was, card, fast, gap);
    if now == was {
        return false;
    }
    STEP.store(now, Ordering::Relaxed);
    let what = if now == 0 { "the title's own".to_owned() } else { now.to_string() };
    tracing::info!(
        fast, gap, small = card.small, tight = card.tight, budget_mib = card.budget >> 20,
        "settings: {KEY} follows the card's memory: {what}, with {} of {} MiB in use{} (LARP_TITLE_TEX_UPGRADES=1 keeps the title's own)",
        card.used >> 20,
        if card.dedicated < CALM_VRAM { card.budget } else { target(card.budget) } >> 20,
        if card.short { " and memory short" } else if card.tight { " and memory tight" } else { "" }
    );
    true
}

fn raised(key: &str, written: Option<f64>, title: Option<f64>, keeps_title: bool, step: u8) -> Option<f64> {
    let step = f64::from(step);
    (key == KEY && !keeps_title && written.is_none() && title.is_some_and(|t| t < step)).then_some(step)
}

/// The cap in place of the title's own, for the step in force.
pub(super) fn floor(key: &str, written: Option<f64>, title: Option<f64>) -> Option<f64> {
    raised(key, written, title, keeps_title(), STEP.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reported capacity just below nominal and an effective budget one GiB below nominal.
    fn normal(gb: u64) -> Card {
        Card { dedicated: (gb << 30) - (256 << 20), budget: (gb - 1) << 30, used: 0, short: false, small: false, tight: false }
    }

    /// First byte at or above each percentage of the target, starting at the title's own cap.
    fn steps(card: Card, fast: bool, percentages: &[u64]) -> Vec<u8> {
        let mut now = 0;
        percentages.iter()
            .map(|&percent| {
                let used = (target(card.budget) * percent).div_ceil(100);
                now = step(now, Card { used, ..card }, fast, true);
                now
            })
            .collect()
    }

    #[test]
    fn an_8_gb_card_can_use_a_small_or_normal_budget_below_three_quarters() {
        for small in [true, false] {
            let card = Card { small, ..normal(8) };
            let limit = card.budget * 3 / 4;
            assert_eq!(step(MODEST, Card { used: limit - 1, ..card }, true, true), MODEST);
            assert_eq!(step(MODEST, Card { used: limit, ..card }, true, true), 0);
            assert_eq!(step(MODEST, Card { used: limit + 1, ..card }, true, true), 0);
            assert_eq!(step(MODEST, Card { short: true, ..card }, true, true), 0);
            assert_eq!(step(MODEST, card, false, true), 0);
        }
        assert_eq!(raised(KEY, None, Some(5.0), false, MODEST), Some(8.0));
        assert_eq!(raised(KEY, None, Some(5.0), false, 0), None);
    }

    #[test]
    fn an_8_gb_card_takes_its_step_again_only_past_the_gap() {
        let card = Card { small: true, ..normal(8) };
        for (gap, again) in [(true, MODEST_USE - GAP), (false, MODEST_USE)] {
            let limit = (card.budget * again).div_ceil(100);
            assert_eq!(step(0, Card { used: limit - 1, ..card }, true, gap), MODEST);
            assert_eq!(step(0, Card { used: limit, ..card }, true, gap), 0);
        }
    }

    /// What an 8 GB laptop had in use, of how much, whenever its cap moved in 75 minutes (0.8.2-rc3), in MiB.
    #[test]
    fn a_card_that_hovers_at_its_limit_is_not_told_again_and_again() {
        let seen = [(1931, 7188), (5391, 7188), (5376, 7188), (5391, 7188), (4490, 7188), (5745, 7142), (5308, 7188), (6197, 7142)];
        let moves = |gap: bool| {
            let mut now = 0;
            seen.map(|(used, budget)| {
                let was = now;
                now = step(was, Card { used: used << 20, budget: budget << 20, small: true, ..normal(8) }, true, gap);
                now != was
            })
        };
        assert_eq!(moves(false), [true; 8]);
        assert_eq!(moves(true), [true, true, false, false, true, true, false, false]);
    }

    #[test]
    fn small_budgets_on_larger_cards_cannot_use_the_8_gb_exception() {
        for (gb, was) in [(12, CALM), (16, AMPLE)] {
            let capped = Card { budget: 8 << 30, small: true, ..normal(gb) };
            for fast in [true, false] {
                assert_eq!(step(was, capped, fast, true), 0);
                assert_eq!(step(0, capped, fast, true), 0);
            }
        }
    }

    #[test]
    fn a_12_gb_card_takes_10_through_85_percent_and_never_20() {
        assert_eq!(steps(normal(12), true, &[0, 80, 85, 86, 82, 81]), [10, 10, 10, 0, 0, 10]);
        assert_eq!(step(AMPLE, normal(12), true, true), CALM);
        assert_eq!(raised(KEY, None, Some(5.0), false, CALM), Some(10.0));
    }

    #[test]
    fn a_16_gb_card_steps_down_as_room_shrinks_and_back_up_only_past_the_gap() {
        let used = [70, 77, 78, 85, 86, 82, 81, 74, 73, 90];
        assert_eq!(steps(normal(16), true, &used), [20, 20, 10, 10, 0, 0, 10, 10, 20, 0]);
        assert_eq!(raised(KEY, None, Some(5.0), false, AMPLE), Some(20.0));
    }

    #[test]
    fn rollback_restores_the_original_tiers_and_gaps() {
        assert_eq!(step(MODEST, normal(8), false, true), 0);
        assert_eq!(steps(normal(12), false, &[0, 79, 80, 76, 75]), [10, 10, 0, 0, 10]);
        assert_eq!(steps(normal(16), false, &[0, 69, 70, 66, 65, 80]), [20, 20, 10, 10, 20, 0]);
    }

    #[test]
    fn pressure_or_an_unknown_budget_gives_the_title_its_cap_back_immediately() {
        for (gb, was) in [(8, MODEST), (12, CALM), (16, AMPLE)] {
            let card = normal(gb);
            for fast in [true, false] {
                assert_eq!(step(was, Card { short: true, ..card }, fast, true), 0);
                assert_eq!(step(was, Card { tight: true, ..card }, fast, true), 0);
                assert_eq!(step(was, Card { budget: 0, ..card }, fast, true), 0);
                assert_eq!(step(was, Card { used: card.budget + 1, ..card }, fast, true), 0);
            }
            assert_eq!(step(0, card, true, true), was);
        }
    }

    #[test]
    fn the_tiers_start_at_7_11_and_15_gib() {
        let of = |dedicated: u64| step(0, Card { dedicated, ..normal(16) }, true, true);
        assert_eq!(of(0), 0);
        assert_eq!([of((7 << 30) - 1), of(7 << 30)], [0, MODEST]);
        assert_eq!([of((11 << 30) - 1), of(11 << 30)], [MODEST, CALM]);
        assert_eq!([of((15 << 30) - 1), of(15 << 30)], [CALM, AMPLE]);
    }

    #[test]
    fn a_value_the_player_gave_and_the_titles_switch_always_win() {
        for written in [1.0, 5.0, 10.0, 40.0] {
            assert_eq!(raised(KEY, Some(written), Some(5.0), false, AMPLE), None, "{written}");
        }
        assert_eq!(raised(KEY, None, Some(5.0), true, AMPLE), None);
    }

    #[test]
    fn only_a_lower_cap_of_the_title_is_raised() {
        assert_eq!(raised("lod_scale", None, Some(5.0), false, AMPLE), None);
        assert_eq!(raised(KEY, None, None, false, AMPLE), None);
        assert_eq!(raised(KEY, None, Some(10.0), false, CALM), None);
        assert_eq!(raised(KEY, None, Some(10.0), false, AMPLE), Some(20.0));
        assert_eq!(raised(KEY, None, Some(40.0), false, AMPLE), None);
    }

    /// The budget of a 12 GB card, a small one, and a card that says nothing.
    #[test]
    fn a_32nd_of_the_room_stays_free_but_160_mib_at_least() {
        assert_eq!(target(11 << 30), (11 << 30) - (352 << 20));
        assert_eq!(target(4 << 30), (4 << 30) - (160 << 20));
        assert_eq!(target(0), 0);
    }
}
