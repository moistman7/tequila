use super::*;

#[test]
fn only_idle_visible_account_is_confirmed() {
    assert!(confirm(1, 0, 0));
    assert!(!confirm(0, 0, 0));
    assert!(!confirm(1, 1, 0));
    assert!(!confirm(1, 0, 0x1234));
}

#[test]
fn only_file_waits_are_shortened() {
    for place in POLLS {
        assert!(polling(place, 1));
        assert!(!polling(place, 0));
        assert!(!polling(place, 33));
    }
    for place in [0x23ca9f9, 0x23cef51, 0x23cf729, 0x21b70a5, 0x21b7220, 0x21b7606] {
        assert!(!polling(place, 1));
    }
}

#[test]
fn search_returns_last_nonzero_name_and_ignores_payload() {
    let entries = [[5, 0, 0], [0, 5, 5], [5, 1, 2], [7, 5, 5]];
    assert_eq!(last_named(&entries, 5), Some(2));
    assert_eq!(last_named(&entries, 0), None);
    assert_eq!(last_named(&entries, 2), None);
    assert_eq!(last_named(&[], 5), None);
}

#[test]
fn mismatch_prevents_all_writes_and_late_failure_rolls_back() {
    let mut code = [0x90u8; 24];
    let base = code.as_mut_ptr() as usize;
    let sites = [0, 8, 16].map(|rva| Hook {
        rva,
        entry: &[0x90; 8],
        to: 0,
        original: &UPDATE,
    });
    for i in 0..24 {
        code[i] ^= 1;
        // SAFETY: private, idle test storage.
        assert!(!unsafe { apply(base, &sites, |_| panic!("wrote before checking all sites")) }.unwrap());
        code[i] ^= 1;
    }
    for failed in [0, 8, 16] {
        let result = unsafe {
            apply(base, &sites, |h| {
                if h.rva == failed {
                    return Err("allocation failure".into());
                }
                (base.wrapping_add(h.rva) as *mut u8).write(0xe9);
                Ok(())
            })
        };
        assert_eq!(result, Ok(false));
        assert_eq!(code, [0x90; 24]);
    }
}

#[test]
#[ignore = "needs the retail image in TEQUILA_TEST_PROGRAM, never executes title code"]
fn retail_fast_startup_layout_and_detours() {
    let laid = super::super::program_tests::lay_out();
    let base = laid.base;
    let size = laid.info.size_of_image as usize;
    assert!(!verified("wrong", size, base));
    assert!(!verified(title::BUILD, size - 1, base));
    assert!(verified(title::BUILD, size, base));
    for &(at, _) in CHECKS {
        // SAFETY: private test copy, never executed.
        unsafe {
            *((base + at) as *mut u8) ^= 1;
        }
        assert!(!verified(title::BUILD, size, base));
        unsafe {
            *((base + at) as *mut u8) ^= 1;
        }
    }
    unsafe {
        larp_loader::taken_for_own_program();
        super::super::threads::recording_threads(base);
        super::super::install(base).unwrap();
        assert!(verified(title::BUILD, size, base));
        scripthook::install(title::BUILD, base);
        install(title::BUILD, base, &laid.info).unwrap();
        assert_eq!(PHASE.load(Acquire), ACCOUNT);
        for h in hooks() {
            assert!(image::matches(base, h.rva, &[0xe9]));
            assert_ne!(h.original.load(Acquire), 0);
        }
        assert!(!apply(base, &hooks(), |_| panic!("double install")).unwrap());
        flight::exercise_initial_load(base);
        PHASE.store(OFF, Release);
    }
}

#[test]
fn accelerated_reverse_search_matches_scalar_at_all_block_boundaries() {
    for n in 0..70 {
        let all: Vec<_> = (0..n).map(|i| [i % 17, 17, 18]).collect();
        for name in 0..20 {
            assert_eq!(
                last_named(&all, name),
                all.iter().rposition(|item| name != 0 && item[0] == name)
            );
        }
    }
}

#[test]
fn upload_guard_only_covers_startup_without_frame_memory() {
    for phase in [OFF, ACCOUNT, PASSED] {
        assert_eq!(missing_room(phase, 1, 0, 0), phase != OFF);
        assert!(!missing_room(phase, 0, 0, 0));
        assert!(!missing_room(phase, 1, 1, 0));
        assert!(!missing_room(phase, 1, 0, 1024));
    }
}

#[test]
fn only_the_controller_modal_is_answered_between_account_and_world() {
    extern "system" fn disconnected(_: usize, _: i32) -> u8 {
        0
    }
    let was = READY.swap(disconnected as *const () as usize, AcqRel);
    let caller = base() + LOST;
    for phase in [ACCOUNT, PASSED, OFF] {
        PHASE.store(phase, Release);
        assert_eq!(check_device(0, 0, caller), u8::from(phase == PASSED));
        assert_eq!(check_device(0, 0, caller + 1), 0);
    }
    READY.store(was, Release);
}

#[test]
#[ignore = "TEQUILA_TEST_PROGRAM and LARP_FAST_STARTUP=0, no title execution"]
fn disabled_fast_startup_leaves_the_entire_image_alone() {
    assert!(!super::super::enabled("LARP_FAST_STARTUP"));
    let laid = super::super::program_tests::lay_out();
    let base = laid.base;
    // SAFETY: the mapped test image runs no code. The shared script hook
    // is an existing independent feature and precedes our installation.
    unsafe {
        scripthook::install(title::BUILD, base);
        assert!(scripthook::hooked());
        let digest = || blake3::hash(std::slice::from_raw_parts(base as *const u8, image::BYTES));
        let before = digest();
        before_device(title::BUILD, base, &laid.info);
        install(title::BUILD, base, &laid.info).unwrap();
        assert_eq!(digest(), before);
        assert!(!active());
    }
}

#[test]
fn startup_idle_waits_are_limited_to_checked_device_calls() {
    for from in [0x21B_7097, 0x21B_75BD, 0x27E_906C] {
        assert!(idle_wait(from));
        assert!(
            CHECKS
                .iter()
                .any(|&(site, bytes)| site + 5 == from && larp_loader::callhook::is_call_to(bytes, site, 0x41_E8C0))
        );
    }
    assert!(!idle_wait(LOST));
    assert!(!idle_wait(0x41_E838));
}
