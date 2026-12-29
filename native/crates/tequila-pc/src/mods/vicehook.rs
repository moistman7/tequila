//! Classic ASIs can resolve the ViceHook API in DllMain, before VISE's
//! asynchronous bridge is up. Delay only these candidates until just before
//! the renderer resolves profiles. Never start a second plugin host here.
use super::{ModEvent, host_name};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleExW, GetProcAddress};

const MAX_BYTES: u64 = 64 * 1024 * 1024;
const WAIT: Duration = Duration::from_secs(3);

fn expects_bridge(bytes: &mut [u8]) -> bool {
    if !bytes.starts_with(b"MZ") {
        return false;
    }
    bytes.make_ascii_lowercase();
    let has = |s: &[u8]| memchr::memmem::find(bytes, s).is_some();
    (has(b"vicehook.dll\0") || has(b"v\0i\0c\0e\0h\0o\0o\0k\0.\0d\0l\0l\0\0\0"))
        && has(b"scriptregister\0")
        && (has(b"scriptwait\0") || (has(b"nativeinit\0") && has(b"nativecall\0")))
        && !has(b"vise_plugin_init\0")
}

fn candidate(path: &Path) -> bool {
    if !super::has_ext(path, "asi") {
        return false;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES)
    {
        return false;
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).is_ok()
        && bytes.len() as u64 <= MAX_BYTES
        && expects_bridge(&mut bytes)
}

// Acquire a reference only to a module already started by the host. A
// successful check retains that host for the lifetime of the dependent ASIs.
fn ready() -> bool {
    let name: Vec<_> = "ViceHook.dll".encode_utf16().chain([0]).collect();
    let mut module = std::ptr::null_mut();
    // SAFETY: terminated module name, valid output pointer. Only check for
    // exported functions, never invoke an unknown plugin's entry point.
    unsafe {
        if GetModuleHandleExW(0, name.as_ptr(), &mut module) == 0 {
            return false;
        }
        if [
            c"scriptRegister",
            c"scriptWait",
            c"nativeInit",
            c"nativeCall",
        ]
        .iter()
        .all(|p| GetProcAddress(module, p.as_ptr().cast()).is_some())
        {
            return true;
        }
        windows_sys::Win32::Foundation::FreeLibrary(module);
    }
    false
}

fn wait_for_api(mut probe: impl FnMut() -> bool, timeout: Duration) -> bool {
    let start = Instant::now();
    loop {
        if probe() {
            return true;
        }
        let remaining = timeout.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return false;
        }
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

// The legacy LARP proxy scans the mods directory on its own. If it sees
// the clients first, Windows will not run their process attach again.
// Limit detection to the mods-side scanner, never the VISE bootstrap proxy.
pub(super) fn legacy_scanner(path: &Path) -> bool {
    if !path
        .file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case("xinput1_4.dll"))
    {
        return false;
    }
    let Ok(f) = std::fs::File::open(path) else {
        return false;
    };
    let mut bytes = Vec::new();
    if f.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes).is_err()
        || bytes.len() > 4 * 1024 * 1024
        || !bytes.starts_with(b"MZ")
    {
        return false;
    }
    let marker: Vec<u8> = "LARP_MODS_DISABLE"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let has = |s: &[u8]| memchr::memmem::find(&bytes, s).is_some();
    has(&marker)
        && has(b"FindFirstFileW\0")
        && has(b"LoadLibraryW\0")
        && !has(b"vise_core_bootstrap\0")
}

#[derive(Default)]
pub(crate) struct Pending {
    enabled: bool,
    root_exe: Option<PathBuf>,
    program: Option<PathBuf>,
    files: Vec<PathBuf>,
    scanners: Vec<PathBuf>,
}

impl Pending {
    pub(super) fn new(
        bridge: bool,
        program: Option<&Path>,
        root: Option<&Path>,
        compat_path: bool,
    ) -> Self {
        let enabled = bridge
            && !std::env::var("TEQUILA_VICEHOOK_ORDER").is_ok_and(|v| super::asks_off(&v))
            && program
                .into_iter()
                .chain(root)
                .any(|p| p.join("ViceHook.dll").is_file());
        Self {
            enabled,
            root_exe: root.filter(|_| compat_path).map(|p| p.join("tequila.exe")),
            program: program.map(Path::to_owned),
            files: Vec::new(),
            scanners: Vec::new(),
        }
    }
    /// What loads only in [`Self::finish`], after our own hooks are in.
    pub(super) fn deferred(&self) -> impl Iterator<Item = &Path> {
        self.files.iter().chain(&self.scanners).map(PathBuf::as_path)
    }
    // Called after duplicate filtering and same-folder host selection.
    pub(super) fn plan_folder(&mut self, files: &mut Vec<PathBuf>) {
        if !self.enabled {
            return;
        }
        let count = self.files.len();
        files.retain(|path| {
            if !candidate(path) {
                return true;
            }
            tracing::info!(path=%path.display(),"mods: waiting for ViceHook script API");
            self.files.push(path.clone());
            false
        });
        if self.files.len() == count {
            return;
        }
        // Check the whole folder regardless of the user-specified file order.
        // Leave the scanner active, but run it once after the queued clients.
        files.retain(|path| {
            if !legacy_scanner(path) { return true; }
            tracing::info!(path=%path.display(),"mods: deferring legacy folder scanner until after ViceHook clients");
            self.scanners.push(path.clone());
            false
        });
    }

    fn flush(
        self,
        probe: impl FnMut() -> bool,
        timeout: Duration,
        mut load: impl FnMut(&Path) -> Result<(), u32>,
        mut report: impl FnMut(ModEvent),
    ) {
        if self.files.is_empty() {
            return;
        }
        let began = Instant::now();
        if wait_for_api(probe, timeout) {
            tracing::info!(
                count = self.files.len(),
                wait_ms = began.elapsed().as_millis() as u64,
                "mods: ViceHook script API ready"
            );
        } else {
            // A string match is only evidence. Preserve classic loading if
            // the host never appears, including for optional dependencies.
            tracing::warn!(
                count = self.files.len(),
                "mods: ViceHook script API unavailable; trying classic loading once"
            );
        }
        for path in self.files.into_iter().chain(self.scanners) {
            let _guard = if self
                .program
                .as_deref()
                .is_some_and(|p| !path.starts_with(p))
            {
                self.root_exe.as_deref().map(host_name::apply_path)
            } else {
                None
            };
            let result = load(&path);
            drop(_guard);
            match result {
                Ok(()) => report(ModEvent::Loaded(path)),
                Err(code) => report(ModEvent::Failed(path, code)),
            }
        }
    }

    pub(crate) fn finish(self) {
        if self.files.is_empty() {
            return;
        }
        let _name = host_name::apply();
        self.flush(
            ready,
            WAIT,
            |p| {
                if super::has_ext(p, "asi") {
                    let already_loaded=p.file_name().and_then(|n|n.to_str()).is_some_and(super::module_loaded);
                    tracing::info!(path=%p.display(),already_loaded,"mods: ViceHook client before explicit load");
                }
                super::load_library_ex(p,true)
            },
            |e| {
                if let ModEvent::Loaded(p) = &e {
                    if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                        if super::is_external_input_mod_name(name) {
                            tequila_input::note_external_input_mod(name);
                        }
                        if tequila_input::DUALSENSE_MOD
                            .iter()
                            .any(|known| name.eq_ignore_ascii_case(known))
                        {
                            tequila_input::defer_haptics_to_mod();
                        }
                    }
                }
                super::report(e);
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    const DEMO: &[u8] = b"MZ\0ViceHook.DLL\0scriptRegister\0scriptWait\0";
    #[test]
    fn identifies_classic_clients_only() {
        assert!(expects_bridge(&mut DEMO.to_vec()));
        let mut wide = b"MZ\0scriptRegister\0nativeInit\0nativeCall\0".to_vec();
        wide.extend("ViceHook.dll\0".encode_utf16().flat_map(u16::to_le_bytes));
        assert!(expects_bridge(&mut wide));
        assert!(!expects_bridge(&mut [DEMO, b"vise_plugin_init\0"].concat()));
        assert!(!expects_bridge(&mut b"MZ\0ViceHook.dll\0".to_vec()));
        assert!(!expects_bridge(
            &mut b"MZ\0scriptRegister\0scriptWait\0".to_vec()
        ));
    }
    #[test]
    fn queue_preserves_order_and_host_ownership() {
        let dir = std::env::temp_dir().join(format!("tequila-vh-order-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let a = dir.join("One.asi");
        let b = dir.join("Two.ASI");
        let dll = dir.join("Other.dll");
        let host = dir.join("ViceHook.dll");
        for p in [&a, &b, &dll] {
            fs::write(p, DEMO).unwrap();
        }
        let mut pending = Pending {
            enabled: true,
            ..Default::default()
        };
        let mut early = Vec::new();
        super::super::load_folders(
            vec![
                (
                    vec!["Two.ASI".into()],
                    vec![a.clone(), b.clone(), dll.clone()],
                ),
                (vec![], vec![a.clone()]),
            ],
            &mut pending,
            |p| {
                early.push(p.to_owned());
                Ok(())
            },
            |_| {},
        );
        assert_eq!(early, vec![dll.clone()]);
        let mut late = Vec::new();
        let mut calls = 0;
        pending.flush(
            || {
                calls += 1;
                calls == 2
            },
            Duration::from_secs(1),
            |_| Ok(()),
            |e| late.push(e),
        );
        assert_eq!(
            late,
            vec![ModEvent::Loaded(b.clone()), ModEvent::Loaded(a.clone())]
        );
        let mut p = Pending {
            enabled: true,
            ..Default::default()
        };
        let mut events = Vec::new();
        super::super::load_folders(
            vec![(vec![], vec![a.clone(), host.clone()])],
            &mut p,
            |_| Ok(()),
            |e| events.push(e),
        );
        assert!(events.contains(&ModEvent::LeftToHost {
            asi: a.clone(),
            host
        }));
        p.flush(
            || panic!("no wait"),
            Duration::ZERO,
            |_| unreachable!(),
            |_| unreachable!(),
        );
        for path in [&a, &b, &dll] {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn absent_bridge_falls_back_once() {
        let path = PathBuf::from("Fallback.asi");
        let mut events = Vec::new();
        Pending {
            files: vec![path.clone()],
            ..Default::default()
        }
        .flush(|| false, Duration::ZERO, |_| Err(126), |e| events.push(e));
        assert_eq!(events, vec![ModEvent::Failed(path, 126)]);
    }
    #[test]
    fn legacy_scanner_follows_clients_even_when_ordered_first() {
        let dir = std::env::temp_dir().join(format!("tequila-vh-scan-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let proxy = dir.join("xinput1_4.dll");
        let a = dir.join("NewMap.asi");
        let b = dir.join("Other.ASI");
        let plain = dir.join("Plain.asi");
        let mut scanner = b"MZ\0FindFirstFileW\0LoadLibraryW\0".to_vec();
        scanner.extend(
            "LARP_MODS_DISABLE\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        fs::write(&proxy, &scanner).unwrap();
        for p in [&a, &b] {
            fs::write(p, DEMO).unwrap();
        }
        fs::write(&plain, b"MZ").unwrap();
        for order in [vec![], vec!["xinput1_4.dll".into()]] {
            let mut queue = Pending {
                enabled: true,
                ..Default::default()
            };
            let mut actual = Vec::new();
            super::super::load_folders(
                vec![
                    (
                        order,
                        vec![proxy.clone(), plain.clone(), a.clone(), b.clone()],
                    ),
                    (vec![], vec![a.clone(), proxy.clone()]),
                ],
                &mut queue,
                |p| {
                    actual.push(p.to_owned());
                    Ok(())
                },
                |_| {},
            );
            assert_eq!(actual, vec![plain.clone()]);
            assert!(queue.deferred().eq([&a, &b, &proxy]));
            queue.flush(
                || true,
                Duration::ZERO,
                |p| {
                    actual.push(p.to_owned());
                    Ok(())
                },
                |_| {},
            );
            assert_eq!(
                actual,
                vec![plain.clone(), a.clone(), b.clone(), proxy.clone()]
            );
        }
        let mut q = Pending {
            enabled: true,
            ..Default::default()
        };
        let mut no_clients = vec![proxy.clone(), plain.clone()];
        q.plan_folder(&mut no_clients);
        assert_eq!(no_clients, vec![proxy.clone(), plain.clone()]);
        let mut disabled = vec![proxy.clone(), a.clone()];
        Pending::default().plan_folder(&mut disabled);
        assert_eq!(disabled, vec![proxy.clone(), a.clone()]);
        scanner.extend(b"vise_core_bootstrap\0");
        fs::write(&proxy, &scanner).unwrap();
        assert!(!legacy_scanner(&proxy));
        for path in [&a, &b, &plain, &proxy] {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn installed_scanner_if_supplied() {
        let Some(root) = std::env::var_os("TQ_TEST_LEGACY_LAYOUT").map(PathBuf::from) else {
            return;
        };
        let scanner = root.join("mods/xinput1_4.dll");
        let mut files = vec![
            scanner.clone(),
            root.join("mods/LeonidaMap.asi"),
            root.join("mods/LeonidaPins.asi"),
        ];
        let mut q = Pending::new(true, Some(&root.join("native")), Some(&root), false);
        q.plan_folder(&mut files);
        assert!(files.is_empty());
        assert_eq!(q.files.len(), 2);
        assert_eq!(q.scanners, vec![scanner]);
        assert!(!legacy_scanner(&root.join("native/xinput1_4.dll")));
        assert!(!legacy_scanner(&root.join("xinput1_4.dll")));
    }
    #[test]
    fn installed_asis_if_supplied() {
        let Some(dir) = std::env::var_os("TQ_TEST_ASI_PAIR").map(PathBuf::from) else {
            return;
        };
        for name in ["LeonidaMap.asi", "LeonidaPins.asi"] {
            assert!(candidate(&dir.join(name)));
        }
    }
}
