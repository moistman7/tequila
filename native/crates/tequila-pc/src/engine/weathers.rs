//! Every weather in turn.
//!
//! The engine's own cycle of weathers can stand still, and it is the same day after day. If the player wants it the weather does not follow the cycle any
//! more but goes through all types there are by the game's clock, and so neither seasons nor the story have a say in it. From Darner's `weather.rs`
//! (GPL-3.0-or-later), after a contributor's patch for the other console's version.
//!
//! The entry of the cycle becomes `t * 67 % n`, `n` the number of types (181 at the most), and is the type itself; the one before it is the entry of
//! `t - 1`. Six places read it.
use larp_game::settings::Target;

/// Where, what is there, what goes there: whole instructions of the same length.
type Site = (usize, &'static str, &'static str);

const SITES: [Site; 6] = [
    // The clock's entry.
    (0x158_1320, "488b1511525c09488d0c49448b4704488b4cca084b8d14800fb74cd110",
     "448b47046bc0430fb70d02525c0981f9b50000007605b9b50000006690"),
    // The entry's type.
    (0x158_13DD, "488b44d008428b0480",
     "4489c0660f1f440000"),
    // The type before it.
    (0x237_0F00, "8b11488b052f567d08448b4104488d14524f8d0480488b54d0088b41084e8b4cc208420fb74cc210ffc831d2f7f1418b0491488d048048c1e004480305e7557d08c3",
     "8b41080fb70d26567d0881f9b50000007605b9b50000006bd14301d083e84331d2f7f189d0488d048048c1e004480305f4557d08c3cccccccccccccccccccccccccc"),
    // The entry's type, in three more places.
    (0x5EA_B53A, "448b050fb0c904488b44d008428b0480",
     "8b0510b0c904662e0f1f840000000000"),
    // (The second.)
    (0x237_1EEC, "488b44d0088b0488",
     "89c8660f1f440000"),
    // (The third.)
    (0x237_1F50, "488b44d0088b0c88",
     "89c9660f1f440000"),
];

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len() / 2).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("this table's")).collect()
}

/// Whether the player wants it. It goes before `LARP_WEATHER_FIX`, which the launcher sets at every start and so says nothing of a
/// player's wish; [`super::weather`] keeps out then.
pub(super) fn in_turn() -> bool {
    crate::settings::wanted(Target::WeatherLook) == Some(2.0)
}

/// # Safety
/// See [`super::install`].
pub(super) unsafe fn install(base: usize) -> Result<(), String> {
    if !in_turn() {
        return Ok(());
    }
    // SAFETY: by contract; the bytes are compared.
    unsafe { put(base) }?;
    tracing::info!("the engine: the weather goes through all types there are (`weather`)");
    Ok(())
}

/// # Safety
/// As [`install`].
unsafe fn put(base: usize) -> Result<(), String> {
    for (at, old, new) in SITES {
        // SAFETY: by contract.
        unsafe { super::change(base, at, &bytes(old), &bytes(new), "the weather's cycle") }?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_there_is_as_long_and_reads_the_weathers_own_numbers() {
        for (at, old, new) in SITES {
            assert_eq!(old.len(), new.len(), "+{at:#x}");
        }
        // Where the four bytes at `from` lead, of an instruction that ends at `next`.
        let leads = |site: usize, from: usize, next: usize| {
            let b = bytes(SITES[site].2);
            (SITES[site].0 + next) as i64 + i64::from(i32::from_le_bytes(b[from..from + 4].try_into().unwrap()))
        };
        const TYPES: i64 = 0xAB4_6528;
        assert_eq!([leads(0, 10, 14), leads(2, 6, 10), leads(2, 0x30, 0x34), leads(3, 2, 6)], [TYPES + 8, TYPES + 8, TYPES, TYPES + 0x28]);
        for n in [5u32, 100, 181] {
            assert!((1..2000).all(|t| (t * 67 % n + 67 * n - 67) % n == (t - 1) * 67 % n), "{n}");
        }
    }
}
