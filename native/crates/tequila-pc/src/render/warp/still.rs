//! The field that says "nothing was turned" is the same for every picture of a size. Once DLSS's generation has a field it needs one with every
//! picture, also while the interface lies in the picture (nothing is turned then) or the camera rests: such a field is written a few times and then
//! left as it is, instead of a pass for each picture. After VK v0.9.2 `framewarp.rs`, which records nothing without a plane for the interface
//! (GPL-3.0-or-later).
use std::sync::OnceLock;

/// So many are written before one is left out: a list that was thrown away has written nothing.
const SURE: u32 = 4;

/// How many fields of nothing were written into the present texture, one after the other.
#[derive(Default)]
pub(super) struct Still(u32);

impl Still {
    /// Whether the texture says already what is to be written; `still`: that is nothing.
    pub(super) fn holds(&mut self, still: bool) -> bool {
        let holds = still && self.0 >= SURE;
        self.0 = if still { (self.0 + 1).min(SURE) } else { 0 };
        holds && skips()
    }

    /// The texture is another now.
    pub(super) fn anew(&mut self) {
        self.0 = 0;
    }
}

/// `LARP_FRAME_WARP_STILL_SKIP=0`: every picture's field is written.
fn skips() -> bool {
    static SKIPS: OnceLock<bool> = OnceLock::new();
    *SKIPS.get_or_init(|| super::yes(std::env::var("LARP_FRAME_WARP_STILL_SKIP").ok().as_deref(), true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_of_nothing_is_written_until_it_is_surely_there_and_again_after_a_turn() {
        let mut still = Still::default();
        let mut after = |anew: bool| {
            if anew {
                still.anew();
            } else {
                assert!(!still.holds(false), "a turn is always written");
            }
            (0..SURE + 3).map(|_| still.holds(true)).collect::<Vec<_>>()
        };
        for anew in [true, false, true] {
            assert_eq!(after(anew), [false, false, false, false, true, true, true]);
        }
    }
}
