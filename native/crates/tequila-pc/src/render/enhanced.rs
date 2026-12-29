//! A local pack for Enhanced Gore 1.5.0, used only while its ASI is loaded.
//! Never change the base pack or its recipe. Keep code and bindings together.
use super::{ENTRY, HEAD, Pack, Stage, USUAL};
use std::path::Path;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

const PROGRAMS: [u64; 21] = [
    0x12eae112b559091c,
    0x24f989b98dcb03f0,
    0x2bba29bbd7c019bc,
    0x36e010b53acffd77,
    0x3a79195f06d3ed85,
    0x512416d975ace48b,
    0x60b09004fef7f2f1,
    0x827b309e779552d7,
    0x82a2ad6d07417d36,
    0x904e7a51e3fab26c,
    0x90a0692af4320129,
    0x9e574a1f1ca33f54,
    0x9ffcaff533995118,
    0xa1d865bdfb3559eb,
    0xa31407f77c16d796,
    0xa97f7e8b86eb064f,
    0xaf2fa61072fabb44,
    0xb8e420aac4197681,
    0xdd24ff46af3ae6ee,
    0xebe4e53f031f5249,
    0xfb332f777bae57fb,
];

pub(in crate::render) fn loaded() -> bool {
    // SAFETY: static, terminated module name. This neither loads nor pins a plugin.
    !unsafe { GetModuleHandleW(windows_sys::w!("EnhancedGore.asi")) }.is_null()
}

fn checked(base: &Pack, file: &Path) -> Result<Box<Pack>, String> {
    let extra = Box::new(Pack::open(file)?);
    if extra.programs.len() != PROGRAMS.len() {
        return Err("expected 21 compute programs".into());
    }
    for (i, (&key, entry)) in PROGRAMS.iter().zip(&extra.programs).enumerate() {
        if entry.key() != (key, Stage::Compute, USUAL) || base.entry(entry.key()).is_none() {
            return Err(format!("invalid or missing compute program {key:016x}"));
        }
        let bytes = extra.map.bytes();
        let mark = HEAD + i * ENTRY + 24;
        let payload = &bytes[entry.at..entry.at + entry.bindings + entry.code];
        if blake3::hash(payload).as_bytes()[..24] != bytes[mark..mark + 24] {
            return Err(format!("corrupt compute program {key:016x}"));
        }
        extra.bindings(entry)?;
        let code = extra.code(entry);
        if !code.starts_with(b"DXBC")
            || code.len() < 32
            || code[24..28] != (code.len() as u32).to_le_bytes()
            || *code == *base.program(key, Stage::Compute)?.code
        {
            return Err(format!("invalid or unchanged shader {key:016x}"));
        }
    }
    Ok(extra)
}

fn allowed(present: bool, disabled: bool, swap: bool) -> bool {
    present && !disabled && !swap
}

impl Pack {
    pub(in crate::render) fn with_enhanced_gore(mut self, path: &Path) -> Self {
        let disabled = larp_modman::env_off()
            || std::env::var("KEROSENE_GORE_SKIN").is_ok_and(|v| v.starts_with('0'));
        if !allowed(loaded(), disabled, self.others.is_some()) {
            tracing::info!(
                "Enhanced Gore: base pack selected (plugin absent, disabled, or swap enabled)"
            );
            return self;
        }
        let extra = match checked(&self, &path.with_file_name("EnhancedGore.pack")) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!("Enhanced Gore: base pack selected: {e}");
                return self;
            }
        };
        // This is the stock plugin's handover contract. Report only a fully
        // validated set of programs, before the first game frame.
        self.enhanced = Some(extra);
        // SAFETY: static NUL-terminated strings. Process environment only.
        if unsafe {
            windows_sys::Win32::System::Environment::SetEnvironmentVariableW(
                windows_sys::w!("KEROSENE_GORE_PROGRAMS"),
                windows_sys::w!("1fffff"),
            )
        } == 0
        {
            self.enhanced = None;
            tracing::warn!("Enhanced Gore: could not announce program set, base pack selected");
        } else {
            tracing::info!(
                "Enhanced Gore: 21/21 verified compute programs selected for the loaded ASI"
            );
        }
        self
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn enhanced_gore_gate() {
        assert!(!allowed(false, false, false));
        assert!(!allowed(true, true, false));
        assert!(!allowed(true, false, true));
        assert!(allowed(true, false, false));
        assert!(PROGRAMS.windows(2).all(|p| p[0] < p[1]));
    }
    #[test]
    #[ignore = "requires a local stock render.pack and a separately generated EnhancedGore.pack"]
    fn eg150_local_pack() {
        let path = std::path::PathBuf::from(std::env::var_os("EG150_BASE").unwrap());
        let side = std::path::PathBuf::from(std::env::var_os("EG150_SIDE").unwrap());
        let plain = Pack::open(&path).unwrap();
        assert!(!loaded());
        let mut active = Pack::open(&path).unwrap().with_enhanced_gore(&path);
        assert!(active.enhanced.is_none());
        assert!(checked(&plain, &path).is_err());
        active.enhanced = Some(checked(&plain, &side).unwrap());
        let mut count = 0;
        for e in plain
            .programs
            .iter()
            .filter(|e| e.stage == Stage::Compute && e.form == USUAL)
        {
            let h = e.hash;
            let original = plain.program(h, e.stage).unwrap();
            let selected = active.program(h, e.stage).unwrap();
            let changed = *original.code != *selected.code;
            assert_eq!(changed, PROGRAMS.contains(&h));
            if changed {
                count += 1;
            }
            assert_eq!(active.code_len(h, e.stage), Some(selected.code.len()));
        }
        assert_eq!(count, 21);
    }
}
