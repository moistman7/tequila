//! Profile-guided optimisation: writing out what an instrumented build
//! (`-Cprofile-generate`) has counted so far. Both programs end by
//! `TerminateProcess`, which bypasses the profile runtime's own exit handler.
//!
//! LLVM finds a function's counts by names that contain the crate's hash and
//! its codegen unit. Anything that differs between the training build and the
//! `-Cprofile-use` one, a Cargo feature or `codegen-units` for example, makes
//! it drop them without a word. So this code is in every build and the linker
//! alone decides whether there is a profile to write. To see what was not
//! matched: `-Cllvm-args=-pgo-warn-missing-function`.

/// What the stand-in answers. The runtime itself answers 0 or -1.
#[cfg(all(windows, target_env = "msvc"))]
const NOT_INSTRUMENTED: i32 = -77;

/// For the linker: the stand-in, if nothing else has the runtime's function.
#[cfg(all(windows, target_env = "msvc"))]
#[used]
#[unsafe(link_section = ".drectve")]
static STAND_IN: [u8; 73] = *b" /ALTERNATENAME:__llvm_profile_write_file=tequila_no_llvm_profile_to_save";

#[cfg(all(windows, target_env = "msvc"))]
#[unsafe(no_mangle)]
extern "C" fn tequila_no_llvm_profile_to_save() -> i32 {
    NOT_INSTRUMENTED
}

/// Writes the profile counted so far: the runtime's answer, 0 if it went well.
/// `None`: this is not an instrumented build.
#[cfg(all(windows, target_env = "msvc"))]
pub fn write_profile() -> Option<i32> {
    unsafe extern "C" {
        fn __llvm_profile_write_file() -> i32;
    }
    // SAFETY: LLVM's profile runtime or the stand-in, which both take nothing
    // and return an int.
    let answer = unsafe { __llvm_profile_write_file() };
    (answer != NOT_INSTRUMENTED).then_some(answer)
}

#[cfg(not(all(windows, target_env = "msvc")))]
pub fn write_profile() -> Option<i32> {
    None
}

#[cfg(test)]
mod tests {
    /// That this links at all is half of the test.
    #[test]
    fn an_ordinary_build_has_no_profile_to_write() {
        assert_eq!(super::write_profile(), None);
    }
}
