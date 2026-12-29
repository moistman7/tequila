//! Darner's F1 "Advanced (for tests)" tab: switches for tests, each a start
//! option of `super::extra::STARTS` kept in the menu's own file and handed to
//! the next start as Darner's own variable ([`start_vars`], set by
//! `darner run` before the title starts).
//!
//! What each row does in this build:
//! - Console add-ons owned (`LARP_DLC_OWNED`): the store answers that the
//!   player owns the title's add-ons, for players who own them on their console
//!   (`darner_hle` `xstore.rs`; default off).
//! - Early depth test (`LARP_EARLY_DEPTH`): the base's early depth test of
//!   the translation, `0` takes it away (`darner_shader::emit::early_depth_on`).
//! - Card compares from (`LARP_CARD_BUFFERS_MIN_KB`): the least size of a
//!   title buffer copy in the card's memory (`darner_gpu` `shadow::card_least`;
//!   the base's 1024 stays its default).
//! - Recording threads (`LARP_RECORDING_THREADS`): the base's added
//!   recording threads (`apps/darner` `subrender.rs`; the base's default,
//!   the most the build allows, stays).
//! - Rain fog fix (`LARP_RAIN_RANGE`), Record set guard
//!   (`LARP_RECORD_GUARD`), Step over game checks
//!   (`LARP_SKIP_TITLE_ASSERTS`): fixes of the title's code
//!   (`apps/darner` `hooks.rs`, `record_guard.rs`; `darner_loader` `crash.rs`).
//!
//! The others ([`WAITING`]) drive parts of Darner's renderer the base does
//! not have (its submission relay and line, card steps, thin lists, indirect
//! batches, the renderer port). They are shown dimmed with a note, and cannot
//! be changed, so no row silently does nothing: PARITY.md lists them.

use super::extra::{STARTS, start};

/// The tab's rows whose feature is not in this build (see the module).
pub(super) const WAITING: &[&str] = &[
    "relay",
    "card_steps",
    "placed_fills",
    "narrow_barriers",
    "indirect_batch",
    "port_constants",
    "thin",
    "join_parts",
    "async_submit",
    "bake_flush_narrow",
];

/// The tab's rows that work, each handed to the next start as its variable.
pub(super) const WORKING: &[&str] =
    &["dlc_owned", "early_depth", "card_buffers_min_kb", "recording_threads", "rain_range", "record_guard", "skip_title_asserts"];

/// Whether the start option `i` is one of [`WAITING`]: shown dimmed, with
/// the note `look.start.waiting`, and not changed.
pub(super) fn waiting(i: usize) -> bool {
    STARTS.get(i).is_some_and(|o| WAITING.contains(&o.key))
}

/// The variables the tab's working rows ([`WORKING`]) ask for at the next
/// start: for each row the menu's file keeps a value of other than the
/// default, its variable and that value (`value` reads the file by key). A
/// value the row does not offer is left out, as is the default: the code's
/// own default is the row's.
// (Darner's start calls it; here `base::begin::rows` hands the rows on.)
#[allow(dead_code)]
pub fn start_vars(value: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, &'static str)> {
    WORKING
        .iter()
        .filter_map(|&key| {
            let o = &STARTS[start(key)?];
            let kept = value(key)?;
            let at = o.values.iter().position(|(v, _)| *v == kept.trim())?;
            (at != 0).then_some((o.first?, o.values[at].0))
        })
        .collect()
}
