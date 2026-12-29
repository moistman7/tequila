//! Faults of the engine's that are put right as they happen, by the handler of crashes (`larp_loader`): nothing of its code is changed for them.
//! Each is on unless its variable turns it off, as in Tequila (`apps/larp/src/run.rs`).

fn off(name: &str) -> bool {
    is_off(std::env::var(name).ok().as_deref())
}

fn is_off(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "0")
}

pub(super) fn install(base: usize) {
    let build = crate::title::BUILD;
    // A mission's script that reads past what a parachute has.
    // (It takes one call of one mission, by its program, its place in it and its arguments.)
    if off("LARP_PARACHUTE_GUARD") {
        tracing::info!("the parachute mission's guard: off (LARP_PARACHUTE_GUARD=0)");
    } else {
        let on = larp_loader::enable_parachute_guard(build, base);
        tracing::info!("the parachute mission's guard: {}", if on { "on" } else { "not for this program" });
    }
    // A script that asks a field of no object. (A call on one: `larp_loader::answer_gone_objects`, from `start.rs`.)
    if off("LARP_SCRIPT_GUARD") {
        tracing::info!("a script's field of no object: left to crash (LARP_SCRIPT_GUARD=0)");
    } else {
        let on = larp_loader::enable_script_guard(build, base);
        tracing::info!("a script's field of no object: {}", if on { "reads as zero" } else { "left to crash, not for this program" });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guard_is_on_unless_its_variable_is_nought() {
        assert!(is_off(Some("0")) && is_off(Some(" 0 ")));
        assert!([None, Some(""), Some("1"), Some("00")].iter().all(|&v| !is_off(v)));
    }

    /// The two places of scripts players' missions ended at: the load through an address as the console game begins, and the search for an entity whose
    /// model is not there, with its own way out. (`larp_loader`'s own tests have the faults.)
    #[test]
    #[ignore = "needs the game's program (TEQUILA_TEST_PROGRAM)"]
    fn the_places_of_the_script_guard_are_in_the_program() {
        let laid = super::super::program_tests::lay_out();
        assert!(larp_loader::enable_script_guard(crate::title::BUILD, laid.base));
        for (rva, code) in [
            (0x3DE_5030, &[0x8B, 0x12, 0xE9][..]),
            (0x4AA_D563, &[0x49, 0x8B, 0x4E, 0x08, 0xE8, 0x14, 0x8D, 0x30, 0x00]),
            (0x4AA_D5E9, &[0x31, 0xED, 0x89, 0xE8, 0x48, 0x83, 0xC4, 0x78, 0x5B, 0x5D, 0x5F, 0x5E, 0x41, 0x5C, 0x41, 0x5D, 0x41, 0x5E, 0x41, 0x5F, 0xC3]),
        ] {
            // SAFETY: in the program just laid out.
            assert_eq!(unsafe { std::slice::from_raw_parts((laid.base + rva) as *const u8, code.len()) }, code, "+{rva:#x}");
        }
        assert!(!larp_loader::enable_script_guard("another build", laid.base));
    }
}
