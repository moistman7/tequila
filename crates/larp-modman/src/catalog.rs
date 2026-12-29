//! Declarative, read-only discovery. Never execute scripts or load a DLL to identify it.
use crate::compat::Profile;
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const DATA: &str = include_str!("profiles.txt");
pub fn checked_rules(s: &str) -> bool {
    if s.len() > 256 * 1024 || s.lines().count() > 500 {
        return false;
    }
    let mut ids = BTreeSet::new();
    let mut files = BTreeSet::new();
    for l in s.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let Ok([id, label, aliases, needs, keys, cap, conflicts, source]) =
            <[&str; 8]>::try_from(l.split('|').collect::<Vec<_>>())
        else {
            return false;
        };
        let valid = |f: &str| {
            crate::compat::safe_name(f)
                && f == f.to_ascii_lowercase()
                && (f.ends_with(".asi") || f.ends_with(".dll"))
        };
        if !crate::compat::safe_name(id)
            || !id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            || !ids.insert(id)
            || label.is_empty()
            || label.len() > 96
            || source.is_empty()
            || aliases.is_empty()
            || !matches!(cap, "" | "copy" | "input")
            || names(aliases).any(|s| {
                !files.insert(s)
                    || !(valid(s)
                        || (crate::compat::safe_name(s)
                            && s.ends_with(".luau")
                            && s == s.to_ascii_lowercase()))
            })
            || names(needs).any(|n| n != "hook" && !valid(n))
            || names(conflicts).any(|n| !valid(n))
            || names(keys).any(|k| !k.parse::<u8>().is_ok_and(|v| (2..=12).contains(&v)))
        {
            return false;
        }
    }
    !ids.is_empty()
}
pub fn rules(root: &Path) -> String {
    let mut extra = String::new();
    if fs::File::open(root.join("ModLibrary/rules.txt"))
        .and_then(|f| f.take(262145).read_to_string(&mut extra))
        .is_err()
        || !checked_rules(&extra)
    {
        return DATA.into();
    }
    let ids: BTreeSet<_> = extra
        .lines()
        .filter_map(|s| s.split_once('|').map(|x| x.0))
        .collect();
    let mut merged = DATA
        .lines()
        .filter(|s| s.split_once('|').is_none_or(|x| !ids.contains(x.0)))
        .collect::<Vec<_>>()
        .join("\n");
    merged.push('\n');
    merged.push_str(&extra);
    if checked_rules(&merged) {
        merged
    } else {
        DATA.into()
    }
}
pub fn rows(text: &str) -> impl Iterator<Item = [&str; 8]> {
    text.lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split('|').collect::<Vec<_>>().try_into().ok())
}
fn records() -> impl Iterator<Item = [&'static str; 8]> {
    DATA.lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split('|').collect::<Vec<_>>().try_into().ok())
}
pub fn count() -> usize {
    records().count()
}
pub fn alternative_hook(id: &str) -> bool {
    records().any(|r| r[0] == id && names(r[3]).any(|s| s == "hook"))
}
pub fn known(id: &str) -> bool {
    records().any(|r| r[0] == id)
}
pub fn marker(mods: &Path, id: &str) -> PathBuf {
    mods.join("compat-auto-off").join(format!("{id}.txt"))
}

#[derive(Debug)]
pub struct Match {
    pub name: String,
    pub file: String,
    pub profile: Profile,
    pub off: bool,
    pub reason: Option<String>,
    pub script: bool,
}

fn names(s: &str) -> impl Iterator<Item = &str> {
    s.split(',').filter(|x| !x.is_empty())
}
fn local_keys(root: &Path, p: &mut Profile) {
    let (path, fields): (_, &[&str]) = match p.id.as_str() {
        "jf-input" => ("mods/native-input/native-input.ini", &["menukey"]),
        "kerosene" => ("plugins/Kerosene/settings.ini", &["menu_key"]),
        "devkit" => ("scripts/devkit_keys.luau", &["edit", "menu"]),
        _ => return,
    };
    let mut paths = vec![root.join("native").join(path), root.join(path)];
    if p.id == "kerosene" {
        paths.extend([
            root.join("mods/Kerosene/settings.ini"),
            root.join("native/mods/Kerosene/settings.ini"),
        ]);
    }
    let Some(mut f) = paths
        .into_iter()
        .find(|f| f.is_file())
        .and_then(|f| fs::File::open(f).ok())
    else {
        return;
    };
    let mut text = String::new();
    if f.by_ref().take(131073).read_to_string(&mut text).is_err() || text.len() > 131072 {
        return;
    }
    let mut keys: Vec<_> = p.keys.iter().copied().map(Some).collect();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line
            .split("--")
            .next()
            .unwrap_or("")
            .split(['#', ';'])
            .next()
            .unwrap_or("");
        for pair in line.split([',', '{', '}']) {
            let Some((field, value)) = pair.split_once('=') else {
                continue;
            };
            let field = field.trim().to_ascii_lowercase();
            let value = value.trim().trim_matches(['"', '\'']).to_ascii_lowercase();
            let key = value
                .strip_prefix('f')
                .and_then(|v| v.parse::<u8>().ok())
                .filter(|k| (2..=12).contains(k));
            if let Some(i) = fields.iter().position(|&s| s == field) {
                if value != "auto" && !value.starts_with("keys.") {
                    keys[i] = key
                }
            } else if p.id == "kerosene" && field.ends_with("_key") && key.is_some() {
                keys.push(key)
            }
        }
    }
    p.keys = keys.into_iter().flatten().collect();
    p.keys.sort_unstable();
    p.keys.dedup();
}

fn inventory(root: &Path) -> BTreeSet<String> {
    let mut files = BTreeSet::new();
    for base in [root.to_owned(), root.join("native")] {
        for sub in ["", "mods", "plugins", "scripts"] {
            for e in fs::read_dir(base.join(sub)).into_iter().flatten().flatten() {
                let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                let relevant = match sub {
                    "" => matches!(name.as_str(), "vicehook.dll" | "vise_core.dll"),
                    "scripts" => name.ends_with(".luau"),
                    _ => name.ends_with(".dll") || name.ends_with(".asi"),
                };
                if relevant && e.file_type().is_ok_and(|t| t.is_file()) {
                    files.insert(name);
                }
            }
        }
    }
    files
}

/// Manual packages take precedence even when disabled. Treat the two mirrored layouts
/// as one installation. Script presence is only evidence of a file and its host.
pub fn detect(mods: &Path, manual: &[Profile]) -> Vec<Match> {
    let Some(root) = mods.parent() else {
        return vec![];
    };
    let files = inventory(root);
    let muted =
        crate::env_off() || crate::is_all_off(mods) || crate::is_all_off(&root.join("native/mods"));
    let mut claimed: BTreeSet<_> = manual
        .iter()
        .flat_map(|p| [p.id.clone(), p.module.clone()])
        .collect();
    for entry in fs::read_dir(mods.join("compat"))
        .into_iter()
        .flatten()
        .flatten()
    {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let id = entry.file_name().to_string_lossy().to_ascii_lowercase();
        claimed.insert(id.clone());
        if entry.path().join("disabled.txt").exists() {
            if let Ok(p) = Profile::read(entry.path(), id) {
                claimed.insert(p.module);
            }
        }
    }
    let mut found = Vec::new();
    for [id, name, aliases, needs, keys, cap, conflicts, _] in rows(&rules(root)) {
        let mut matches = names(aliases).filter(|s| files.contains(*s));
        let Some(file) = matches.next() else { continue };
        if claimed.contains(id) || names(aliases).any(|s| claimed.contains(s)) {
            continue;
        }
        let script = file.ends_with(".luau");
        let mut p = Profile {
            id: id.into(),
            module: if script { "vise-luau.asi" } else { file }.into(),
            requires: names(needs)
                .map(|s| {
                    match s {
                        "hook" if files.contains("vicehook.dll") => "vicehook.dll",
                        "hook" if files.contains("vise_core.dll") => "vise_core.dll",
                        "hook" => "vicehook.dll",
                        x => x,
                    }
                    .to_owned()
                })
                .collect(),
            conflicts: names(conflicts).map(str::to_owned).collect(),
            keys: names(keys).filter_map(|s| s.parse().ok()).collect(),
            mouse: cap == "input",
            copy: cap == "copy",
            ..Profile::default()
        };
        if script {
            p.requires.push("vise_core.dll".into());
        }
        local_keys(root, &mut p);
        let reason = if muted {
            Some("mods are off".into())
        } else if let Some(other) = matches.next() {
            Some(format!("both {file} and {other} installed"))
        } else if id == "fastermp"
            && ![mods.to_owned(), root.join("native/mods")]
                .iter()
                .any(|d| d.join("sixm_host.dll").is_file() && d.join("sixm.dll").is_file())
        {
            Some("needs both FasterMP DLLs in the same mods folder".into())
        } else {
            p.blocked(|s| files.contains(s))
        };
        found.push(Match {
            name: name.into(),
            file: file.into(),
            script,
            profile: p,
            off: marker(mods, id).is_file(),
            reason,
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "tq-catalog-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
        fn put(&self, file: &str, data: &str) {
            let path = self.0.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, data).unwrap()
        }
        fn scan(&self) -> Vec<Match> {
            let dir = self.0.join("mods");
            detect(&dir, &crate::compat::profiles(&dir).0)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    #[test]
    fn updates() {
        let f = Fixture::new();
        assert!(checked_rules(DATA));
        f.put("mods/new.asi", "");
        f.put("ModLibrary/rules.txt", "new|Extra|new.asi||8|||source");
        assert_eq!(f.scan()[0].profile.keys, [8]);
        f.put("ModLibrary/rules.txt", "../bad|Extra|new.asi||8|||source");
        assert!(f.scan().is_empty());
    }
    #[test]
    fn database() {
        assert_eq!(count(), 38);
        assert_eq!(
            count(),
            DATA.lines()
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .count()
        );
        let mut ids = BTreeSet::new();
        let mut files = BTreeSet::new();
        for [id, name, aliases, needs, keys, cap, conflicts, source] in records() {
            assert!(
                crate::compat::safe_name(id)
                    && ids.insert(id)
                    && !name.is_empty()
                    && !source.is_empty()
            );
            assert!(matches!(cap, "" | "copy" | "input"));
            for key in names(keys) {
                assert!((2..=12).contains(&key.parse::<u8>().unwrap()))
            }
            for alias in names(aliases) {
                assert!(crate::compat::safe_name(alias) && files.insert(alias));
                let f = Fixture::new();
                f.put(
                    &format!(
                        "{}/{}",
                        if alias.ends_with(".luau") {
                            "scripts"
                        } else {
                            "mods"
                        },
                        alias
                    ),
                    "",
                );
                for n in names(needs).chain(["vise_core.dll", "vise-luau.asi", "vicehook.dll"]) {
                    if n != "hook" {
                        f.put(&format!("mods/{n}"), "")
                    }
                }
                let results = f.scan();
                let m = results.iter().find(|m| m.profile.id == id).unwrap();
                assert!(m.reason.is_none() && !m.off, "{id} {m:?}");
                assert_eq!(m.file, alias);
                if let Some(other) = names(conflicts).next() {
                    f.put(&format!("mods/{other}"), "");
                    assert!(
                        f.scan()
                            .iter()
                            .any(|m| m.profile.id == id && m.reason.is_some())
                    );
                }
            }
        }
    }
    #[test]
    fn mirrors_and_keys() {
        let f = Fixture::new();
        f.put("mods/disabled/native_input.dll", "");
        f.put("plugins/.disabled/EnhancedGore.asi", "");
        f.put("plugins/foo.asi", "");
        assert!(f.scan().is_empty());
        f.put("plugins/Kerosene.asi", "");
        f.put("native/plugins/kerosene.ASI", "");
        assert!(f.scan()[0].reason.is_some());
        f.put("native/ViceHook.dll", "");
        f.put(
            "native/plugins/Kerosene/settings.ini",
            "menu_key=F6\nscreenshot_key=F9\n#ignore_key=F2",
        );
        let s = f.scan();
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].profile.keys, [6, 9]);
        assert!(s[0].reason.is_none());
        f.put("mods/compat-auto-off/kerosene.txt", "");
        assert!(f.scan()[0].off);
        f.put(
            "mods/compat/custom/profile.ini",
            "module=Kerosene.asi\nkeys=F10",
        );
        assert!(f.scan().is_empty());
        f.put("mods/compat/custom/disabled.txt", "");
        assert!(f.scan().is_empty());
    }
    #[test]
    fn luau_and_global_off() {
        let f = Fixture::new();
        f.put("scripts/devkit.luau", "");
        f.put(
            "scripts/devkit_keys.luau",
            "menu = \"F6\",\nedit = \"HOME\",\nvise.emit({ menu = KEYS.menu, edit = KEYS.edit })",
        );
        assert!(f.scan()[0].reason.is_some());
        f.put("plugins/vise-luau.asi", "");
        f.put("vise_core.dll", "");
        let s = f.scan();
        assert!(s[0].script && s[0].reason.is_none());
        assert_eq!(s[0].profile.keys, [6]);
        f.put("native/mods/all-off.txt", "");
        assert!(f.scan()[0].reason.is_some());
    }
    #[test]
    fn input_and_pairs() {
        let f = Fixture::new();
        f.put("mods/native_input.dll", "");
        f.put(
            "mods/native-input/native-input.ini",
            "MenuKey = F7 ; example",
        );
        f.put("mods/sixm_host.dll", "");
        f.put("native/mods/sixm.dll", "");
        let s = f.scan();
        assert_eq!(s[0].profile.keys, [7]);
        assert!(s[0].profile.mouse && s[1].reason.is_some());
        f.put("mods/sixm.dll", "");
        assert_eq!(f.scan()[1].profile.keys, [8, 9]);
        f.put("mods/gloves.dll", "");
        f.put("mods/gloves.asi", "");
        assert!(f.scan()[2].reason.is_some());
    }
}
