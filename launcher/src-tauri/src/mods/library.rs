//! Mod Manager V2. Blobs are immutable, placements are reversible, and imports
//! never execute package contents. Unmanaged files are inventoried in place.
use super::*;
mod bundle;
use larp_modman::catalog;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap as Map, BTreeSet as Set};
use std::io::{Read, Write};
mod assets;
type Files = Map<String, String>;
#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Package {
    id: String,
    title: String,
    version: String,
    enabled: bool,
    manual: bool,
    files: Files,
}
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Library {
    packages: Map<String, Package>,
    previous: Map<String, Package>,
    last: String,
    presets: Map<String, Set<String>>,
    active: String,
    safe: bool,
    crashed: bool,
    good: Option<Map<String, Package>>,
    good_mode: String,
    feed: String,
    key: String,
    serial: u64,
    releases: Vec<Release>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Release {
    id: String,
    name: String,
    version: String,
    url: String,
    sha256: String,
}
#[derive(Debug, Default, Serialize)]
pub(super) struct Overview {
    hosts: Vec<String>,
    packages: Vec<Package>,
    last: String,
    rollback: Vec<String>,
    presets: Vec<String>,
    active: String,
    safe: bool,
    crashed: bool,
    good: bool,
    feed: String,
    key: String,
    serial: u64,
    releases: Vec<Release>,
    missing: Map<String, Vec<String>>,
    catalog: Vec<(String, String, String)>,
    error: String,
}
const STATE: &str = "ModLibrary/state.json";
const PENDING: &str = "ModLibrary/pending.json";
fn root_of(dir: &Path) -> Result<&Path> {
    dir.parent().context("No installation folder")
}
fn check(root: &Path, rel: &str) -> Result<PathBuf> {
    ensure!(install::safe_path(rel)? == rel, "Invalid relative path");
    let mut path = root.to_path_buf();
    for part in rel.split('/') {
        path.push(part);
        match path.symlink_metadata() {
            Ok(meta) => {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    ensure!(
                        meta.file_attributes() & 0x400 == 0,
                        "Reparse point at {rel}"
                    );
                }
                ensure!(!meta.is_symlink(), "Link at {rel}");
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(path)
}
fn policy(rel: &str) -> Result<()> {
    let k = rel.to_ascii_lowercase();
    let s = k.strip_prefix("native/").unwrap_or(&k);
    let file = install::file_part(s);
    let ok = bundle::private(s).is_some()
        || matches!(
            s,
            "vicehook.dll" | "vise_core.dll" | "vicehook.ini" | "vise.ini" | "xinput1_4.dll"
        )
        || ["mods/", "plugins/", "scripts/", "profiles/"]
            .iter()
            .any(|a| s.starts_with(a));
    ensure!(
        ok && !s.split('/').any(|p| p.starts_with('.')
            || matches!(
                p,
                "disabled"
                    | "removed"
                    | "compat-auto-off"
                    | "all-off.txt"
                    | "order.txt"
                    | "disabled.txt"
            ))
            && (!s.starts_with("profiles/") || file.ends_with(".json"))
            && (!install::has_extension(file, install::PROGRAMS)
                || s == "plugins/phonekit/phone-kit-host.exe"
                || (s.starts_with("scripts/phone_kit/sdk/") && file.ends_with(".js")))
            && !matches!(
                file,
                "tequila.exe" | "tequila_native.dll" | "tequila-native.exe" | "render.pack"
            )
            && (!install::is_engine_file(file) || s == "vise_core.dll"),
        "Protected file {rel}"
    );
    Ok(())
}
fn digest(p: &Path) -> Result<String> {
    let mut h = Sha256::new();
    std::io::copy(&mut fs::File::open(p)?, &mut h)?;
    Ok(hex::encode(h.finalize()))
}
fn atomic(path: &Path, write: impl FnOnce(&mut fs::File) -> Result<()>) -> Result<()> {
    let parent = path.parent().context("No parent")?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    write(tmp.as_file_mut())?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}
fn save<T: Serialize>(root: &Path, path: &str, data: &T) -> Result<()> {
    atomic(&check(root, path)?, |f| {
        serde_json::to_writer(f, data)?;
        Ok(())
    })
}
fn blob(root: &Path, h: &str) -> Result<PathBuf> {
    ensure!(
        h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid object"
    );
    check(root, &format!("ModLibrary/objects/{}/{}", &h[..2], h))
}
fn remember(root: &Path, p: &Path) -> Result<String> {
    let h = digest(p)?;
    let path = blob(root, &h)?;
    if !path.exists() {
        atomic(&path, |f| {
            std::io::copy(&mut fs::File::open(p)?, f)?;
            Ok(())
        })?;
    }
    ensure!(digest(&path)? == h, "File changed while importing");
    Ok(h)
}
fn restore(root: &Path, rel: &str, h: &str) -> Result<()> {
    policy(rel)?;
    let p = check(root, rel)?;
    if h.is_empty() {
        if p.exists() {
            fs::remove_file(p)?;
        }
    } else {
        let b = blob(root, h)?;
        ensure!(digest(&b)? == h, "Damaged library object for {rel}");
        atomic(&p, |f| {
            std::io::copy(&mut fs::File::open(b)?, f)?;
            Ok(())
        })?;
    }
    Ok(())
}
#[derive(Serialize, Deserialize)]
struct Journal {
    old: Library,
    before: Files,
    after: Files,
}
pub(super) fn recover(root: &Path) -> Result<()> {
    let tmp = check(root, PENDING)?;
    if !tmp.exists() {
        return Ok(());
    }
    let j: Journal = serde_json::from_slice(&fs::read(&tmp)?)?;
    for (rel, before) in &j.before {
        policy(rel)?;
        let path = check(root, rel)?;
        let h = if path.exists() {
            digest(&path)?
        } else {
            String::new()
        };
        if h == *before {
            continue;
        }
        ensure!(
            j.after.get(rel) == Some(&h),
            "External change to {rel}. Recovery paused."
        );
        restore(root, rel, before)?;
    }
    save(root, STATE, &j.old)?;
    fs::remove_file(tmp)?;
    Ok(())
}
fn read(root: &Path) -> Result<Library> {
    let p = check(root, STATE)?;
    if !p.exists() {
        return Ok(Library::default());
    }
    ensure!(
        p.metadata()?.len() < 32 * 1024 * 1024,
        "Library metadata too large"
    );
    Ok(serde_json::from_slice(&fs::read(p)?).context("Cannot read mod library")?)
}
fn filekey(s: &str) -> String {
    s.to_lowercase()
}
fn entrypoint(rel: &str) -> bool {
    let s = rel.strip_prefix("native/").unwrap_or(rel);
    let Some((folder, f)) = s.split_once('/') else {
        return false;
    };
    !f.contains('/')
        && match folder {
            "plugins" | "mods" => install::has_extension(f, &["asi", "dll"]),
            "scripts" => install::has_extension(f, &["luau", "lua"]),
            _ => false,
        }
}
fn metadata(root: &Path, file: &str) -> Option<(String, String)> {
    let rules = catalog::rules(root);
    catalog::rows(&rules)
        .find(|r| {
            r[2].split(',')
                .any(|alias| alias.eq_ignore_ascii_case(file))
        })
        .map(|r| (r[0].into(), r[1].into()))
}
fn identity(root: &Path, f: &str) -> (String, String) {
    let k = filekey(f);
    if let Some(pair) = metadata(root, &k) {
        return pair;
    }
    match k.as_str() {
        "endlessbeatdown.asi" => (k, "EndlessBeatdown".into()),
        "sixm.dll" => ("fastermp".into(), "FasterMP".into()),
        "vi-emotes-pose.asi" => ("vi-emotes".into(), "VI Emotes".into()),
        "homeplusfinish.asi" => ("homeplus".into(), "Home Plus".into()),
        "0-wardrobestudiorow.asi" | "wardrobestudioarchives.dll" => {
            ("outfitters".into(), "Leonida Outfitters".into())
        }
        "phone_kit_runtime.luau" => ("phone-kit".into(), "Phone Kit".into()),
        "vicenet_apps.luau" | "vicenet_ui.luau" => ("vicenet".into(), "ViceNet".into()),
        "vicehook.dll" => ("vicehook".into(), "ViceHook".into()),
        _ => (k, f.to_owned()),
    }
}
fn discover(root: &Path, lib: &mut Library) -> Result<()> {
    let owned: Set<_> = lib
        .packages
        .values()
        .flat_map(|p| p.files.keys().map(|r| filekey(r)))
        .collect();
    for base in ["", "native/"] {
        for sub in ["mods", "plugins", "scripts"] {
            let folder = format!("{base}{sub}");
            for e in fs::read_dir(check(root, &folder)?)
                .into_iter()
                .flatten()
                .flatten()
            {
                let Some(name) = e.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                let rel = format!("{folder}/{name}");
                if !entrypoint(&rel)
                    || owned.contains(&filekey(&rel))
                    || !e.file_type()?.is_file()
                    || policy(&rel).is_err()
                {
                    continue;
                }
                let (mut id, title) = identity(root, &name);
                if lib
                    .packages
                    .get(&id)
                    .is_some_and(|p| !p.manual || !p.enabled)
                {
                    id = format!("manual-{id}")
                }
                let pkg = lib.packages.entry(id.clone()).or_insert_with(|| Package {
                    id,
                    title,
                    enabled: true,
                    manual: true,
                    ..Default::default()
                });
                pkg.files.insert(rel, String::new());
            }
        }
    }
    Ok(())
}
fn current(root: &Path) -> Result<Library> {
    let mut l = read(root)?;
    l.packages.retain(|_, p| !p.manual || !p.enabled);
    discover(root, &mut l)?;
    Ok(l)
}
fn placements(pkg: &Map<String, Package>) -> Result<Map<String, (String, String)>> {
    let mut files = Map::new();
    for p in pkg.values() {
        bundle::validate_owners(&p.files)?;
        for (rel, h) in &p.files {
            if !p.enabled
                && (entrypoint(rel)
                    || assets::active_file(rel)
                    || !rel.contains('/')
                    || rel.starts_with("mods/compat/")
                    || rel.starts_with("native/") && !rel[7..].contains('/')
                    || install::has_extension(
                        rel,
                        &[
                            "rpf", "asi", "dll", "lua", "luau", "ytd", "ydr", "ymt", "yft", "meta",
                        ],
                    ))
            {
                continue;
            }
            policy(rel)?;
            ensure!(
                files
                    .insert(filekey(rel), (rel.clone(), h.clone()))
                    .is_none(),
                "Two packages own {rel}"
            );
        }
    }
    Ok(files)
}
fn config_file(rel: &str) -> bool {
    install::has_extension(rel, install::SETTINGS)
}
fn apply(root: &Path, old: &Library, new: &mut Library) -> Result<()> {
    assets::mirror(root, new)?;
    let mut before = placements(&old.packages)?;
    // Older launchers left root assets on disk when disabling a package.
    // Include those placements in the journal so disabling stays reversible.
    for p in old.packages.values().filter(|p| !p.enabled && !p.manual) {
        for (rel, hash) in &p.files {
            if assets::recognized(rel)
                && !p.files.contains_key(&format!("native/{rel}"))
                && check(root, rel)?.is_file()
                // Someone else's by now: it stays where it is.
                && digest(&check(root, rel)?)? == *hash
            {
                ensure!(
                    before
                        .insert(filekey(rel), (rel.clone(), hash.clone()))
                        .is_none(),
                    "Two packages own {rel}"
                );
            }
        }
    }
    let after = placements(&new.packages)?;
    let mut j = Journal {
        old: old.clone(),
        before: Files::new(),
        after: Files::new(),
    };
    let keys: Set<_> = before.keys().chain(after.keys()).collect();
    for key in keys {
        let a = before.get(key);
        let b = after.get(key);
        if a == b {
            continue;
        }
        if a.is_some_and(|x| x.1.is_empty())
            && b.is_some_and(|x| !x.1.is_empty())
            && old
                .packages
                .values()
                .any(|p| p.manual && p.files.contains_key(&a.unwrap().0))
        {
            continue;
        }
        let rel = &a.or(b).unwrap().0;
        let p = check(root, rel)?;
        let actual = if p.is_file() {
            remember(root, &p)?
        } else {
            ensure!(!p.exists(), "Folder blocks {rel}");
            String::new()
        };
        if let Some((_, h)) = a {
            if !h.is_empty() && *h != actual && !config_file(rel) {
                bail!("{rel} changed outside Mod Manager. No files replaced.")
            }
            if actual.is_empty() && h.is_empty() {
                bail!("Manual file missing: {rel}")
            }
        } else if !actual.is_empty() && !b.is_some_and(|(_, h)| assets::copied_by_hand(rel, h, &actual)) {
            bail!("Existing file {rel} belongs to another installation. Kept in place.")
        }
        let mut wanted = b.map(|(_, h)| h.clone()).unwrap_or_default();
        if b.is_some() && (wanted.is_empty() || (config_file(rel) && !actual.is_empty())) {
            wanted = actual.clone();
        }
        if b.is_some() {
            ensure!(!wanted.is_empty(), "Missing original file {rel}")
        }
        for pkg in new.packages.values_mut().chain(new.previous.values_mut()) {
            if let Some(h) = pkg.files.get_mut(rel) {
                if !actual.is_empty() && (h.is_empty() || config_file(rel)) {
                    *h = actual.clone()
                }
            }
        }
        if actual != wanted {
            j.before.insert(rel.clone(), actual);
            j.after.insert(rel.clone(), wanted);
        }
    }
    save(root, PENDING, &j)?;
    let result = (|| -> Result<()> {
        for (rel, h) in &j.after {
            let p = check(root, rel)?;
            let now = if p.exists() {
                digest(&p)?
            } else {
                String::new()
            };
            ensure!(j.before[rel] == now, "Concurrent change to {rel}");
            restore(root, rel, h)?;
        }
        save(root, STATE, new)?;
        fs::remove_file(check(root, PENDING)?)?;
        Ok(())
    })();
    if let Err(e) = result {
        recover(root).context("Rollback pending")?;
        return Err(e);
    }
    Ok(())
}

fn builtins() -> Vec<Release> {
    [
        (
            "vise",
            "VISE Runner",
            "1.2.0",
            "letilav0/VISE/releases/download/v1.2.0/VISE-Runner-Bundle-1.2.0-windows-x64.zip",
            "52838d2a19b1d103f64c2664189b682c08ffa82b38c23d4b4d8aa0f9e6d97ee6",
        ),
        (
            "vicehook",
            "ViceHook",
            "0.36.0",
            "0x000NULL/vicehook/releases/download/v0.36.0/ViceHook-0.36.0-windows-x64.zip",
            "327f61c78a29b6a2cea4ffe23f5f874ee2fd238bcc43ca085907a323a97c41f0",
        ),
        (
            "phone-kit",
            "Phone Kit",
            "0.3.0",
            "dazacode/phone-kit/releases/download/v0.3.0/dazacode.phone-kit-0.3.0.zip",
            "85332443295f42342b239212cfea98dff1822609f5476ad7ac627c6690140539",
        ),
    ]
    .into_iter()
    .map(|(id, name, version, path, h)| Release {
        id: id.into(),
        name: name.into(),
        version: version.into(),
        url: format!("https://github.com/{path}"),
        sha256: h.into(),
    })
    .collect()
}
fn releases(l: &Library) -> Vec<Release> {
    let mut out = l.releases.clone();
    for item in builtins() {
        if !out.iter().any(|r| r.id == item.id) {
            out.push(item)
        }
    }
    out
}
fn inputs(
    path: &Path,
    budget: &mut install::Limits,
) -> Result<(Vec<install::Item>, Option<tempfile::TempDir>)> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .context("No archive name")?;
    let m = path.symlink_metadata()?;
    ensure!(!m.is_symlink(), "Choose the package itself");
    if m.is_dir() {
        return Ok((install::walk(path, name, budget)?, None));
    }
    ensure!(m.is_file(), "Select a regular file");
    if install::has_extension(name, &["zip"]) {
        let d = install::unzip(path, name, budget)?;
        let mut second = install::LIMITS;
        return Ok((install::walk(d.path(), name, &mut second)?, Some(d)));
    }
    install::spend(budget, m.len(), name)?;
    Ok((
        vec![install::Item {
            from: path.into(),
            rel: install::safe_path(name)?,
        }],
        None,
    ))
}
// Some releases ship the same ASIs twice, once per loader. Select a whole
// sibling tree (including its settings) only when both ASI lists agree.
// Leave all other collisions to route's normal destination checks.
fn select_loader_variant(
    root: &Path,
    items: &mut Vec<install::Item>,
    notes: &mut Vec<String>,
) -> Result<()> {
    fn branch(rel: &str) -> Option<(&str, usize, &str)> {
        let mut tail = rel;
        while let Some((folder, rest)) = tail.split_once('/') {
            let which = if install::same(folder, "VISE") {
                Some(0)
            } else if install::same(folder, "ViceHook") {
                Some(1)
            } else {
                None
            };
            if let Some(i) = which {
                let name = match rest.split_once('/') {
                    Some((f, name)) if install::same(f, "plugins") || install::same(f, "mods") => {
                        name
                    }
                    _ => rest,
                };
                return Some((&rel[..rel.len() - tail.len()], i, name));
            }
            tail = rest;
        }
        None
    }
    let mut groups: Map<String, [Set<String>; 2]> = Map::new();
    for item in items
        .iter()
        .filter(|i| install::has_extension(&i.rel, &["asi"]))
    {
        if let Some((parent, i, name)) = branch(&item.rel) {
            groups.entry(filekey(parent)).or_default()[i].insert(filekey(name));
        }
    }
    groups.retain(|_, pair| !pair[0].is_empty() && pair[0] == pair[1]);
    if groups.is_empty() {
        return Ok(());
    }
    let present = |name: &str| {
        [root.to_owned(), root.join("native")]
            .iter()
            .any(|dir| dir.join(name).is_file())
    };
    // VISE bundles ViceHook.dll, so its core takes priority.
    let (pick, host, dir) = if present("vise_core.dll") {
        (0, "VISE", "plugins")
    } else if present("ViceHook.dll") || present("mods/ViceHook.dll") {
        (1, "ViceHook", "mods")
    } else {
        bail!("This package offers VISE and ViceHook versions. Install one loader first.")
    };
    items.retain_mut(|item| {
        let Some((parent, i, name)) = branch(&item.rel) else {
            return true;
        };
        if !groups.contains_key(&filekey(parent)) {
            return true;
        }
        if i != pick {
            return false;
        }
        // Retain enclosing folders so ignored paths (docs, tools, etc.) stay ignored.
        item.rel = format!("{parent}{dir}/{name}");
        true
    });
    notes.push(format!(
        "Selected the {host} version for this installation."
    ));
    Ok(())
}
fn route(
    root: &Path,
    items: &[install::Item],
    mapped: bool,
    label: &str,
    release: Option<&Release>,
    notes: &mut Vec<String>,
) -> Result<Package> {
    let kind = release.map(|r| r.id.as_str()).unwrap_or("");
    let vise = items
        .iter()
        .any(|i| install::same(install::file_part(&i.rel), "vise_core.dll"));
    let has_luau = items
        .iter()
        .any(|i| install::has_extension(&i.rel, &["luau"]));
    let has_mod = items
        .iter()
        .any(|i| install::has_extension(&i.rel, &["asi", "dll"]));
    let mut data = Vec::new();
    let mut names = Set::new();
    let mut entries = Vec::new();
    let mut skipped = Vec::new();
    let mut shader_id = None;
    // Resolve matching settings even if the archive lists them before the ASI.
    // Key by relative stem so unrelated folders and classic mods stay separate.
    let mut vise_entries = Set::new();
    for item in items
        .iter()
        .filter(|item| install::has_extension(&item.rel, &["asi"]))
    {
        if pe::vise_plugin(&item.from)? {
            if let Some((stem, _)) = item.rel.rsplit_once('.') {
                vise_entries.insert(filekey(stem));
            }
        }
    }
    let shallow = items
        .iter()
        .filter(|i| install::has_extension(&i.rel, &["dll", "asi", "luau", "lua"]))
        .min_by_key(|i| i.rel.matches('/').count())
        .and_then(|i| i.rel.rsplit_once('/'))
        .map(|(a, _)| format!("{a}/"))
        .unwrap_or_default();
    for item in items {
        let rel = &item.rel;
        let file = install::file_part(rel);
        let k = file.to_ascii_lowercase();
        let dirs: Vec<_> = rel.split('/').collect();
        if install::is_clutter(rel)
            || install::is_document(file)
            || dirs.iter().any(|s| {
                s.starts_with('.')
                    || (s.eq_ignore_ascii_case("sdk") && kind != "phone-kit")
                    || matches!(
                        s.to_ascii_lowercase().as_str(),
                        "disabled"
                            | "docs"
                            | "tools"
                            | "licenses"
                            | "examples"
                            | "optional"
                            | "__macosx"
                    )
            })
        {
            continue;
        }
        if kind == "vicehook" && k != "vicehook.dll" {
            continue;
        }
        let phone = kind == "phone-kit"
            && release.is_some_and(|r| builtins().iter().any(|b| b.sha256 == r.sha256));
        let trusted_helper = phone && k == "phone-kit-host.exe";
        let trusted_web = phone && rel.contains("/scripts/phone_kit/sdk/") && k.ends_with(".js");
        if (install::has_extension(file, install::PROGRAMS) && !trusted_helper && !trusted_web)
            || install::has_extension(
                file,
                &[
                    "sh", "py", "zip", "7z", "rar", "jar", "hta", "url", "sys", "vbe", "wsf",
                    "cpl", "msix", "chm", "com", "pif", "jse", "cmd", "scf",
                ],
            )
        {
            skipped.push(file.to_owned());
            continue;
        }
        if install::is_engine_file(file) && k != "vise_core.dll" {
            skipped.push(file.into());
            continue;
        }
        let bin = install::has_extension(file, &["dll", "asi"]);
        if bin {
            if let Err(f) = pe::inspect(&item.from)? {
                bail!("{file}: {}", f.code())
            }
        }
        let idx = dirs.iter().position(|v| {
            matches!(
                v.to_ascii_lowercase().as_str(),
                "mods" | "plugins" | "scripts" | "profiles"
            )
        });
        let short = rel.strip_prefix(&shallow).unwrap_or(rel);
        let detected = (k.ends_with(".asi") || config_file(file))
            && rel
                .rsplit_once('.')
                .is_some_and(|(stem, _)| vise_entries.contains(&filekey(stem)))
            && idx.is_none_or(|i| dirs[i].eq_ignore_ascii_case("mods") && i + 2 == dirs.len());
        let private = mapped && bundle::private(&filekey(rel)).is_some();
        let mut dest = if private {
            rel.to_owned()
        } else if trusted_helper {
            "plugins/PhoneKit/phone-kit-host.exe".to_owned()
        } else if matches!(
            k.as_str(),
            "vise_core.dll" | "vicehook.dll" | "vise.ini" | "vicehook.ini"
        ) || (vise && k == "xinput1_4.dll")
        {
            file.into()
        } else if k == "xinput1_4.dll" {
            skipped.push(file.into());
            continue;
        } else if detected {
            if k.ends_with(".asi") {
                notes.push(format!("Detected VISE plugin {file}."));
            }
            format!("plugins/{file}")
        } else if let Some(i) = idx {
            let folder = dirs[i].to_ascii_lowercase();
            if folder == "profiles" && (!vise || !k.ends_with(".json")) {
                continue;
            }
            format!("{folder}/{}", dirs[i + 1..].join("/"))
        } else if k.ends_with(".luau") || k.ends_with(".lua") {
            format!("scripts/{short}")
        } else if bin {
            let is_plugin = metadata(root, file).is_some_and(|(id, _)| {
                matches!(
                    id.as_str(),
                    "pandamart"
                        | "wallpapers"
                        | "extended-shops"
                        | "vicenet"
                        | "phone-kit"
                        | "exchange"
                        | "silkpath"
                )
            });
            format!("{}/{file}", if is_plugin { "plugins" } else { "mods" })
        } else if has_luau && !has_mod {
            format!("scripts/{short}")
        } else {
            format!("mods/{short}")
        };
        if k.ends_with(".dxbc") {
            let stem = k.trim_end_matches(".dxbc");
            ensure!(
                stem.len() == 16 && stem.bytes().all(|b| b.is_ascii_hexdigit()),
                "Shader names must be 16 hexadecimal digits"
            );
            if !dest.starts_with("mods/compat/") {
                let module = items
                    .iter()
                    .find(|f| install::has_extension(&f.rel, &["asi", "dll"]))
                    .map(|f| install::file_part(&f.rel))
                    .context(
                        "Supply an ASI/DLL with loose shaders or use mods/compat/<id>/shaders",
                    )?;
                dest = format!("mods/compat/{module}/shaders/{file}");
            }
            shader_id = dest.split('/').nth(2).map(str::to_owned);
        }
        if dest.starts_with("mods/compat/") {
            shader_id = dest.split('/').nth(2).map(str::to_owned);
        }
        if entrypoint(&dest) || matches!(k.as_str(), "vicehook.dll" | "vise_core.dll") {
            entries.push(file)
        }
        let mut targets = vec![dest.clone()];
        if (private
            || dest.starts_with("scripts/")
            || dest.starts_with("plugins/")
            || dest.starts_with("profiles/")
            || matches!(
                k.as_str(),
                "vise_core.dll" | "vicehook.dll" | "vise.ini" | "vicehook.ini" | "xinput1_4.dll"
            ))
            && (root.join("native/vise_core.dll").is_file() || vise || kind == "vicehook")
        {
            targets.push(format!("native/{dest}"));
        }
        for target in targets {
            policy(&target)?;
            check(root, &target)?;
            ensure!(names.insert(filekey(&target)), "Repeated path {target}");
            data.push((target, &item.from));
        }
    }
    entries.sort_by_key(|f| (!metadata(root, f).is_some(), !f.ends_with(".asi"), f.len()));
    let (mut id, mut title) = if let Some(entry) = entries.first().copied().or(shader_id.as_deref())
    {
        identity(root, entry)
    } else {
        // A VISE asset pack needs no script or ASI. Only import its data files.
        data.retain(|(rel, _)| assets::recognized(rel));
        ensure!(
            !data.is_empty(),
            "{label} has no supported plugin, script, shader profile or VISE assets"
        );
        let name = Path::new(label)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(label);
        let key = hex::encode(Sha256::digest(filekey(name).as_bytes()));
        (format!("vise-assets-{}", &key[..16]), name.to_owned())
    };
    if vise
        && entries
            .iter()
            .any(|s| s.eq_ignore_ascii_case("vise-luau.asi"))
    {
        id = "vise".into();
        title = "VISE Runner".into();
    }
    if let Some(r) = release {
        id = r.id.clone();
        title = r.name.clone();
    }
    if !skipped.is_empty() {
        notes.push(format!(
            "Skipped {} unsupported files: {}",
            skipped.len(),
            skipped.into_iter().take(5).collect::<Vec<_>>().join(", ")
        ))
    }
    let mut files = Files::new();
    for (dest, from) in data {
        files.insert(dest, remember(root, from)?);
    }
    bundle::validate_owners(&files)?;
    Ok(Package {
        id,
        title,
        version: release
            .map(|r| r.version.clone())
            .unwrap_or_else(|| label.to_owned()),
        enabled: true,
        manual: false,
        files,
    })
}
pub(super) fn add(
    root: &Path,
    sources: &[PathBuf],
    overwrite: bool,
    release: Option<&Release>,
) -> Result<install::Outcome> {
    ensure!(!sources.is_empty(), "Choose a package");
    let old = current(root)?;
    let mut new = old.clone();
    let mut out = install::Outcome::default();
    let mut budget = install::LIMITS;
    let mut loose = Vec::new();
    let mut batch = Vec::new();
    for source in sources {
        let label = source
            .file_name()
            .and_then(|x| x.to_str())
            .context("Filename")?;
        let (mut items, tmp) = inputs(source, &mut budget)?;
        let verified = if release.is_none() && tmp.is_some() {
            let h = digest(source)?;
            builtins().into_iter().find(|r| r.sha256 == h)
        } else {
            None
        };
        if tmp.is_none() && !source.is_dir() {
            loose.extend(items);
            continue;
        }
        // Folder imports and archives must select the same payload.
        items.retain(|i| {
            !install::is_document(install::file_part(&i.rel)) && !install::is_clutter(&i.rel)
        });
        select_loader_variant(root, &mut items, &mut out.notes)?;
        let loader_install = release
            .or(verified.as_ref())
            .is_some_and(|r| r.id == "vise");
        let mapped = !loader_install && bundle::select(root, &mut items, &mut out.notes)?;
        batch.push(route(
            root,
            &items,
            mapped,
            label,
            release.or(verified.as_ref()),
            &mut out.notes,
        )?);
    }
    if !loose.is_empty() {
        batch.push(route(
            root,
            &loose,
            false,
            install::file_part(&loose[0].rel),
            release,
            &mut out.notes,
        )?);
    }
    let mut ids = Set::new();
    for mut p in batch {
        ensure!(ids.insert(p.id.clone()), "Two versions of {}", p.title);
        if let Some(prev) = old.packages.get(&p.id) {
            ensure!(
                !prev.manual,
                "{} is installed manually. Disable or remove the original first. No files replaced.",
                p.title
            );
            if !overwrite {
                out.conflicts.push(p.title.clone());
                continue;
            }
            p.enabled = prev.enabled;
            for (rel, h) in &prev.files {
                if config_file(rel) {
                    let existing = check(root, rel)?;
                    p.files.insert(
                        rel.clone(),
                        if prev.enabled && existing.is_file() {
                            remember(root, &existing)?
                        } else {
                            h.clone()
                        },
                    );
                }
            }
            new.previous.insert(p.id.clone(), prev.clone());
        } else {
            new.previous.remove(&p.id);
        }
        for rel in p.files.keys() {
            ensure!(
                !new.packages
                    .values()
                    .any(|other| other.id != p.id
                        && other.files.keys().any(|n| install::same(n, rel))),
                "Another package owns {rel}"
            );
            if old.packages.get(&p.id).is_none() && check(root, rel)?.exists() {
                bail!("Existing {rel} was left untouched. Resolve the duplicate first.")
            }
        }
        out.installed.push(p.title.clone());
        new.last = p.id.clone();
        new.packages.insert(p.id.clone(), p);
    }
    if out.conflicts.is_empty() {
        apply(root, &old, &mut new)?;
    } else {
        out.installed.clear()
    }
    Ok(out)
}

pub(super) fn overview(dir: &Path) -> Overview {
    match describe(dir) {
        Ok(view) => view,
        Err(e) => Overview {
            error: format!("{e:#}"),
            ..Default::default()
        },
    }
}
fn describe(dir: &Path) -> Result<Overview> {
    let root = root_of(dir)?;
    let l = current(root)?;
    let mut v = Overview {
        packages: l.packages.values().cloned().collect(),
        last: l.last.clone(),
        rollback: l.previous.keys().cloned().collect(),
        presets: l.presets.keys().cloned().collect(),
        active: l.active.clone(),
        safe: l.safe,
        crashed: l.crashed,
        good: l.good.is_some(),
        feed: l.feed.clone(),
        key: l.key.clone(),
        serial: l.serial,
        releases: releases(&l),
        ..Default::default()
    };
    if check(root, PENDING)?.exists() {
        v.error = "An interrupted installation needs recovery.".into();
    }
    v.packages.sort_by_key(|p| p.title.to_lowercase());
    let mut present: Set<_> = v
        .packages
        .iter()
        .filter(|p| p.enabled)
        .flat_map(|p| {
            p.files
                .keys()
                .filter(|f| entrypoint(f))
                .map(|f| filekey(install::file_part(f)))
        })
        .collect();
    for base in [root.to_owned(), root.join("native")] {
        for name in ["vicehook.dll", "vise_core.dll"] {
            if base.join(name).is_file() {
                present.insert(name.into());
            }
        }
    }
    if present.contains("vise_core.dll") {
        v.hosts.push("vise".into())
    }
    if present.contains("vicehook.dll") {
        v.hosts.push("vicehook".into())
    }
    let rules = catalog::rules(root);
    for row in catalog::rows(&rules) {
        v.catalog
            .push((row[0].into(), row[1].into(), row[2].into()));
    }
    for p in &mut v.packages {
        let mut needed = Set::new();
        if p.id == "vicenet" && !present.contains("vicenet.asi") {
            needed.insert("vicenet.asi");
        }
        if p.id == "fastermp" {
            needed.extend(["sixm_host.dll", "sixm.dll"]);
        }
        if p.id == "vi-emotes" {
            needed.insert("vi-emotes-pose.asi");
        }
        if p.id == "phone-kit" {
            needed.insert("phone-kit.asi");
        }
        for path in p.files.keys() {
            let name = install::file_part(path).to_ascii_lowercase();
            if path.starts_with("plugins/")
                && name.ends_with(".asi")
                && !present.contains("vise_core.dll")
                && p.enabled
                && check(root, path)
                    .ok()
                    .is_some_and(|f| pe::vise_plugin(&f).unwrap_or(false))
            {
                needed.insert("vise_core.dll");
            }
            if name.ends_with(".luau") {
                needed.extend(["vise_core.dll", "vise-luau.asi"]);
            }
            if let Some(row) = catalog::rows(&rules).find(|r| r[2].split(',').any(|s| s == name)) {
                for req in row[3].split(',').filter(|s| !s.is_empty()) {
                    if req == "hook" {
                        if !present.contains("vise_core.dll") {
                            needed.insert("vicehook.dll");
                        }
                    } else {
                        needed.insert(req);
                    }
                }
            }
        }
        let missing: Vec<_> = needed
            .into_iter()
            .filter(|n| !present.contains(*n))
            .map(str::to_owned)
            .collect();
        if !missing.is_empty() {
            v.missing.insert(p.id.clone(), missing);
        }
        // Object hashes stay on disk.
        p.files
            .retain(|rel, _| entrypoint(rel) || !rel.contains('/'));
        for h in p.files.values_mut() {
            h.clear()
        }
    }
    Ok(v)
}
fn fetch(url: &str, max: u64) -> Result<Vec<u8>> {
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .timeout(std::time::Duration::from_secs(90))
        .user_agent("Tequila-Manager/2")
        .build()?;
    let mut data = vec![];
    client
        .get(url)
        .send()?
        .error_for_status()?
        .take(max + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= max, "Download exceeds limit");
    Ok(data)
}
#[derive(Deserialize)]
struct Envelope {
    payload: String,
    signature: String,
}
#[derive(Deserialize)]
struct Feed {
    serial: u64,
    rules: String,
    #[serde(default)]
    releases: Vec<Release>,
}
fn verify(bytes: &[u8], key: &str, last: u64) -> Result<Feed> {
    let e: Envelope = serde_json::from_slice(bytes)?;
    let public = hex::decode(key)?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public)
        .verify(e.payload.as_bytes(), &hex::decode(e.signature)?)
        .map_err(|_| anyhow::anyhow!("Catalog signature mismatch"))?;
    let feed: Feed = serde_json::from_str(&e.payload)?;
    ensure!(feed.serial > last, "No newer signed revision");
    ensure!(
        catalog::checked_rules(&feed.rules),
        "Invalid catalog entries"
    );
    let mut ids = Set::new();
    for r in &feed.releases {
        ensure!(
            larp_modman::compat::safe_name(&r.id)
                && ids.insert(&r.id)
                && url::Url::parse(&r.url).is_ok_and(|u| u.scheme() == "https"
                    && u.host_str().is_some()
                    && u.username().is_empty()
                    && u.password().is_none())
                && hex::decode(&r.sha256)?.len() == 32,
            "Invalid release"
        );
    }
    Ok(feed)
}
fn update(root: &Path, lib: &mut Library, url: &str, key: &str) -> Result<()> {
    ensure!(
        lib.key.is_empty() || lib.key == key,
        "Public key differs from the pinned publisher"
    );
    let feed = verify(&fetch(url, 1024 * 1024)?, key, lib.serial)?;
    let path = check(root, "ModLibrary/rules.txt")?;
    let prev = fs::read(&path).ok();
    atomic(&path, |f| {
        f.write_all(feed.rules.as_bytes())?;
        Ok(())
    })?;
    lib.key = key.into();
    lib.feed = url.into();
    lib.serial = feed.serial;
    lib.releases = feed.releases;
    if !catalog::rules(root).ends_with(&feed.rules) || save(root, STATE, lib).is_err() {
        if let Some(bytes) = prev {
            atomic(&path, |f| {
                f.write_all(&bytes)?;
                Ok(())
            })?
        } else {
            fs::remove_file(path)?
        }
        bail!("Could not activate this catalog. Check duplicate aliases or permissions.")
    }
    Ok(())
}
fn download(root: &Path, id: &str) -> Result<install::Outcome> {
    let l = read(root)?;
    let r = releases(&l)
        .into_iter()
        .find(|r| r.id == id)
        .context("Unknown release")?;
    let raw = fetch(&r.url, 128 * 1024 * 1024)?;
    ensure!(
        hex::encode(Sha256::digest(&raw)).eq_ignore_ascii_case(&r.sha256),
        "Release digest mismatch"
    );
    let temp = tempfile::tempdir()?;
    let file = temp.path().join("release.zip");
    fs::write(&file, raw)?;
    add(root, &[file], true, Some(&r))
}
fn mode(lib: &mut Library, name: &str) -> Result<()> {
    if name == "Vanilla" {
        lib.active = name.into();
        return Ok(());
    }
    let selected = lib.presets.get(name);
    ensure!(
        selected.is_some() || matches!(name, "Story" | "Multiplayer" | "Custom"),
        "Unknown collection"
    );
    for p in lib.packages.values_mut() {
        p.enabled = selected.map_or_else(
            || match name {
                "Story" => p.id != "fastermp",
                "Multiplayer" => matches!(
                    p.id.as_str(),
                    "fastermp" | "native_input.dll" | "jf-input" | "truekeys"
                ),
                _ => p.enabled,
            },
            |s| s.contains(&p.id),
        );
    }
    lib.active = name.into();
    Ok(())
}
pub(super) fn action(root: &Path, op: &str, id: &str, value: &str) -> Result<Vec<String>> {
    let old = current(root)?;
    let mut next = old.clone();
    let mut notes = Vec::new();
    match op {
        "adopt" => {
            import_existing(root, &mut next, id)?;
            for p in next
                .packages
                .values()
                .filter(|p| old.packages.get(&p.id).is_some_and(|x| x.manual) && !p.manual)
            {
                for (rel, h) in &p.files {
                    ensure!(
                        digest(&check(root, rel)?)? == *h,
                        "Change during import of {rel}"
                    );
                }
            }
            placements(&next.packages)?;
            save(root, STATE, &next)?;
            return Ok(vec!["Imported in place. No live files moved.".into()]);
        }
        "recover" => return Ok(vec!["Library checked".into()]),
        "install" => {
            let out = download(root, id)?;
            notes.extend(out.notes);
            notes.extend(out.installed);
            return Ok(notes);
        }
        "feed" => {
            update(root, &mut next, id.trim(), value.trim())?;
            return Ok(vec!["Signed catalog updated".into()]);
        }
        "report" => {
            let view = describe(&root.join("mods"))?;
            let report = serde_json::json!({"manager":2,"view":view,"compatibility":compat::scan(&root.join("mods"))});
            save(root, "ModLibrary/diagnostics.json", &report)?;
            notes.push(
                "Saved ModLibrary/diagnostics.json. Review local details before sharing.".into(),
            );
            return Ok(notes);
        }
        "safe" => next.safe = !next.safe,
        "save" => {
            ensure!(
                larp_modman::compat::safe_name(id) && id != "Vanilla",
                "Choose a valid collection name"
            );
            next.presets.insert(
                id.into(),
                next.packages
                    .values()
                    .filter(|p| p.enabled)
                    .map(|p| p.id.clone())
                    .collect(),
            );
            next.active = id.into();
        }
        "preset" => {
            if next.active.is_empty() && !next.presets.contains_key("Custom") {
                next.presets.insert(
                    "Custom".into(),
                    old.packages
                        .values()
                        .filter(|p| p.enabled)
                        .map(|p| p.id.clone())
                        .collect(),
                );
            }
            mode(&mut next, id)?;
        }
        "good" => {
            let good = old.good.clone().context("No successful session yet")?;
            for (id, p) in &mut next.packages {
                if let Some(g) = good.get(id) {
                    if p.manual {
                        p.enabled = g.enabled
                    } else {
                        *p = g.clone()
                    }
                } else {
                    p.enabled = false
                }
            }
            for (id, p) in good {
                if !p.manual {
                    next.packages.entry(id).or_insert(p);
                }
            }
            next.active = old.good_mode.clone();
            next.safe = false;
        }
        "last" | "toggle" => {
            let target = if op == "last" { old.last.as_str() } else { id };
            let p = next
                .packages
                .get_mut(target)
                .context("Package no longer available")?;
            p.enabled = op != "last" && !p.enabled;
            if next.active != "Vanilla" {
                next.active = String::new();
            }
        }
        "remove" => {
            let p = next.packages.remove(id).context("Not installed")?;
            ensure!(!p.manual, "Manual files can only be switched off here");
            next.previous.insert(id.into(), p);
        }
        "rollback" => {
            let p = next.previous.remove(id).context("No older copy")?;
            if let Some(replaced) = next.packages.insert(id.into(), p) {
                next.previous.insert(id.into(), replaced);
            }
        }
        _ => bail!("Unknown operation"),
    }
    apply(root, &old, &mut next)?;
    Ok(notes)
}
pub(crate) fn prepare(cmd: &mut std::process::Command, root: &Path) -> Result<()> {
    if !root.join("ModLibrary").exists() {
        return Ok(());
    }
    let _held = super::hold_changes();
    ensure!(
        !check(root, PENDING)?.exists(),
        "Open Mods and recover the unfinished installation before playing"
    );
    let l = read(root)?;
    if l.safe || l.active == "Vanilla" || larp_modman::is_all_off(&root.join("mods")) {
        cmd.env("LARP_NO_MODS", "1");
        return Ok(());
    }
    for p in l.packages.values().filter(|p| !p.manual && p.enabled) {
        for rel in p.files.keys() {
            if entrypoint(rel) {
                ensure!(
                    check(root, rel)?.is_file(),
                    "{} is incomplete ({rel}). Disable it or reinstall it.",
                    p.title
                );
            }
        }
    }
    // Backfill managed packages installed before Native asset support, or
    // before VISE itself. Never change the library from the read-only overview.
    let mut next = l.clone();
    if assets::mirror(root, &mut next)? {
        install::check_writable(&root.join("mods"))?;
        apply(root, &l, &mut next)?;
    }
    Ok(())
}
pub(crate) fn session(root: &Path, success: bool) -> Result<()> {
    let _held = super::hold_changes();
    let dir = root.join("mods");
    install::check_writable(&dir)?;
    let mut lib = current(root)?;
    if lib.safe
        || lib.active == "Vanilla"
        || larp_modman::is_all_off(&dir)
        || larp_modman::env_off()
    {
        return Ok(());
    }
    lib.crashed = !success;
    if success {
        lib.good = Some(lib.packages.clone());
        lib.good_mode = lib.active.clone();
    }
    save(root, STATE, &lib)
}

fn import_existing(root: &Path, lib: &mut Library, id: &str) -> Result<()> {
    for p in lib
        .packages
        .values_mut()
        .filter(|p| p.manual && p.enabled && (id.is_empty() || p.id == id))
    {
        let owned: &[&str] = match &*p.id {
            "fight-club" => &["mods/FightClub"],
            "homestead" => &["mods/Homestead"],
            "outfitters" => &[
                "plugins/WardrobeStudio",
                "plugins/WardrobeStudio.ini",
                "plugins/wardrobe_locations.json",
            ],
            "vi-emotes" => &["scripts/vi_emotes", "plugins/vi-emotes-pose.ini"],
            "homeplus" => &["scripts/HomePlus"],
            "kerosene" => &["plugins/Kerosene"],
            "enhanced-gore" => &["plugins/EnhancedGore.ini"],
            "pandamart" => &[
                "plugins/pandamart.ini",
                "scripts/pandakea-icon.png",
                "scripts/pandamart-icon.png",
            ],
            "vi-radio" => &["plugins/vi_radio_state.json"],
            "vicenet" => &["scripts/vicenet_fonts", "scripts/vicenet_pics"],
            _ => &[],
        };
        for base in ["", "native/"] {
            for part in owned {
                let rel = format!("{base}{part}");
                let path = check(root, &rel)?;
                if path.is_file() {
                    p.files.insert(rel, String::new());
                } else if path.is_dir() {
                    let mut limit = install::LIMITS;
                    for i in install::walk(&path, &rel, &mut limit)? {
                        let name = format!("{rel}/{}", i.rel);
                        if policy(&name).is_ok()
                            && !install::has_extension(
                                &name,
                                &[
                                    "log", "tmp", "bak", "ps1", "cmd", "bat", "exe", "js", "dll",
                                    "asi",
                                ],
                            )
                        {
                            p.files.insert(name, String::new());
                        }
                    }
                }
            }
        }
        for (rel, h) in &mut p.files {
            policy(rel)?;
            *h = remember(root, &check(root, rel)?)?;
        }
        p.version = "Imported".into();
        p.manual = false;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(root: &Path, v: &str) -> PathBuf {
        let dir = root.join(v);
        fs::create_dir_all(dir.join("pack/bin/scripts")).unwrap();
        fs::create_dir_all(dir.join("pack/bin/plugins")).unwrap();
        fs::write(dir.join("pack/bin/scripts/example.luau"), v).unwrap();
        fs::write(
            dir.join("pack/bin/plugins/sample.asi"),
            pe::sample::dll(&[]),
        )
        .unwrap();
        fs::write(dir.join("pack/bin/plugins/sample.ini"), "preset").unwrap();
        fs::write(dir.join("pack/installer.cmd"), "skip").unwrap();
        dir
    }
    #[test]
    fn auto_vise_routes_by_export_and_keeps_settings() -> Result<()> {
        for prefix in ["", "release/", "release/mods/", "plugins/"] {
            let t = tempfile::tempdir()?;
            let root = t.path();
            let src = root.join("sample");
            let at = src.join(prefix);
            fs::create_dir_all(&at)?;
            fs::create_dir_all(root.join("native"))?;
            fs::write(root.join("native/vise_core.dll"), b"")?;
            fs::write(at.join("Demo.ini"), "my settings")?;
            fs::write(at.join("Demo.ASI"), pe::sample::vise())?;
            if prefix.is_empty() {
                add(
                    root,
                    &[at.join("Demo.ini"), at.join("Demo.ASI")],
                    false,
                    None,
                )?;
            } else {
                add(root, &[src], false, None)?;
            }
            let lib = read(root)?;
            let p = &lib.packages["demo.asi"];
            assert_eq!(p.files.len(), 4);
            for dir in ["plugins", "native/plugins"] {
                assert_eq!(
                    fs::read(root.join(dir).join("Demo.ASI"))?,
                    pe::sample::vise()
                );
                assert_eq!(
                    fs::read_to_string(root.join(dir).join("Demo.ini"))?,
                    "my settings"
                );
            }
            assert!(!root.join("mods/Demo.ASI").exists());
            action(root, "toggle", "demo.asi", "")?;
            for dir in ["plugins", "native/plugins"] {
                assert!(!root.join(dir).join("Demo.ASI").exists());
            }
            action(root, "toggle", "demo.asi", "")?;
            assert_eq!(read(root)?.packages, lib.packages);
        }
        Ok(())
    }
    #[test]
    fn plain_asi_stays_classic_and_missing_vise_is_reported() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path();
        let classic = root.join("Plain.asi");
        fs::write(&classic, pe::sample::dll(&["vise_plugin_init"]))?;
        add(root, &[classic], false, None)?;
        assert!(root.join("mods/Plain.asi").is_file());
        let plugin = root.join("Future.asi");
        fs::write(&plugin, pe::sample::vise())?;
        add(root, &[plugin], false, None)?;
        assert!(root.join("plugins/Future.asi").is_file());
        let view = describe(&root.join("mods"))?;
        assert_eq!(view.missing["future.asi"], vec!["vise_core.dll"]);
        Ok(())
    }
    #[test]
    fn loader_variants_keep_one_complete_folder() -> Result<()> {
        for vise in [true, false] {
            let t = tempfile::tempdir()?;
            let root = t.path();
            fs::create_dir_all(root.join("native"))?;
            fs::write(root.join("ViceHook.dll"), b"")?;
            if vise {
                fs::write(root.join("native/vise_core.dll"), b"")?;
            }
            let source = root.join("bundle");
            for (name, path) in [
                ("vise", "Release/ViSe/plugins"),
                ("hook", "Release/ViceHook"),
            ] {
                let sub = source.join(path);
                fs::create_dir_all(&sub)?;
                fs::write(sub.join("Demo.asi"), pe::sample::dll(&[]))?;
                fs::write(sub.join("Demo.ini"), name)?;
            }
            let out = add(root, &[source.clone()], false, None)?;
            assert_eq!(out.installed.len(), 1);
            let dir = if vise { "plugins" } else { "mods" };
            let ini = format!("{dir}/Demo.ini");
            let wanted = if vise { "vise" } else { "hook" };
            assert_eq!(fs::read_to_string(root.join(&ini))?, wanted);
            assert!(root.join(dir).join("Demo.asi").is_file());
            assert!(
                !root
                    .join(if vise {
                        "mods/Demo.asi"
                    } else {
                        "plugins/Demo.asi"
                    })
                    .exists()
            );
            if vise {
                assert_eq!(
                    fs::read_to_string(root.join("native/plugins/Demo.ini"))?,
                    wanted
                );
                assert!(root.join("native/plugins/Demo.asi").is_file());
            }
            fs::write(root.join(&ini), "custom")?;
            assert_eq!(
                add(root, &[source.clone()], false, None)?.conflicts.len(),
                1
            );
            add(root, &[source], true, None)?;
            assert_eq!(fs::read_to_string(root.join(ini))?, "custom");
        }
        Ok(())
    }
    #[test]
    fn zip_documents_do_not_collide_with_other_packages_or_existing_files() -> Result<()> {
        use std::io::Write;
        use zip::{ZipWriter, write::SimpleFileOptions};

        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("mods"))?;
        fs::write(root.join("mods/README.md"), b"keep")?;
        let archive = |name: &str, paths: &[&str]| -> Result<PathBuf> {
            let path = root.join(name);
            let mut zip = ZipWriter::new(fs::File::create(&path)?);
            for rel in paths {
                zip.start_file(*rel, SimpleFileOptions::default())?;
                zip.write_all(rel.as_bytes())?;
            }
            zip.finish()?;
            Ok(path)
        };
        let first = archive(
            "a.zip",
            &[
                "scripts/a.luau",
                "mods/README.md",
                "mods/readme.MD",
                "NOTES.markdown",
                "notes.MARKDOWN",
                "Read_Me.txt",
                "LICENSE.txt",
                "Thumbs.db",
                "thumbs.DB",
            ],
        )?;
        let second = archive("b.zip", &["scripts/b.luau", "mods/README.md"])?;
        let out = add(root, &[first, second], false, None)?;
        assert_eq!(out.installed.len(), 2);
        let installed = read(root)?;
        for p in installed.packages.values() {
            assert_eq!(p.files.len(), 1);
            assert!(p.files.keys().all(|rel| rel.ends_with(".luau")));
            action(root, "toggle", &p.id, "")?;
            action(root, "toggle", &p.id, "")?;
        }
        assert_eq!(fs::read(root.join("mods/README.md"))?, b"keep");
        for paths in [
            ["scripts/c.luau", "scripts/C.LUAU"],
            ["scripts/c.luau", "../README.md"],
            ["scripts/c.luau", "mods/../LICENSE.txt"],
        ] {
            let bad = archive("bad.zip", &paths)?;
            assert!(add(root, &[bad], false, None).is_err());
            assert!(!root.join("scripts/c.luau").exists());
        }
        Ok(())
    }

    #[test]
    fn variant_selection_does_not_hide_duplicates_or_guess_a_loader() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path();
        let package = root.join("source");
        for name in ["VISE", "ViceHook"] {
            fs::create_dir_all(package.join(name))?;
            fs::write(package.join(name).join("Demo.asi"), pe::sample::dll(&[]))?;
        }
        assert!(
            add(root, &[package.clone()], false, None)
                .unwrap_err()
                .to_string()
                .contains("Install one loader")
        );
        assert!(!root.join(STATE).exists());
        fs::write(root.join("vise_core.dll"), b"")?;
        fs::rename(package.join("ViceHook"), package.join("Separate"))?;
        assert!(
            add(root, &[package], false, None)
                .unwrap_err()
                .to_string()
                .contains("Repeated path")
        );
        assert!(!root.join(STATE).exists());
        Ok(())
    }
    #[test]
    #[ignore]
    fn stage_archive() -> Result<()> {
        let root = PathBuf::from(std::env::var_os("TQ_STAGE").context("test folder absent")?);
        let archive = PathBuf::from(std::env::var_os("TQ_ARCHIVE").context("archive absent")?);
        ensure!(
            root.ends_with("v2-staging")
                && !root.join("tequila.exe").exists()
                && !root.join(STATE).exists(),
            "Empty staging only"
        );
        let out = add(&root, &[archive], false, None)?;
        ensure!(
            out.installed.len() == 1 && out.conflicts.is_empty(),
            "Unexpected result"
        );
        let lib = read(&root)?;
        let p = &lib.packages[&lib.last];
        for (rel, h) in &p.files {
            assert_eq!(digest(&root.join(rel))?, *h);
            assert_eq!(digest(&blob(&root, h)?)?, *h);
        }
        println!("{:?} {:?} {:?}", out.installed, out.notes, p.files.keys());
        action(&root, "toggle", &lib.last, "")?;
        for rel in p.files.keys().filter(|r| entrypoint(r)) {
            assert!(!root.join(rel).exists());
        }
        action(&root, "toggle", &lib.last, "")?;
        assert_eq!(read(&root)?.packages, lib.packages);
        Ok(())
    }
    #[test]
    fn lifecycle() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path();
        let dir = root.join("mods");
        let a = sample(root, "v1");
        let b = sample(root, "v2");
        let r = add(root, &[a], false, None)?;
        assert_eq!(r.notes.len(), 1);
        let p = describe(&dir)?.packages.remove(0);
        assert!(!p.manual);
        let script = root.join("scripts/example.luau");
        let ini = root.join("plugins/sample.ini");
        fs::write(&ini, "edited")?;
        session(root, true)?;
        assert_eq!(add(root, &[b.clone()], false, None)?.conflicts.len(), 1);
        add(root, &[b], true, None)?;
        assert_eq!(fs::read_to_string(&script)?, "v2");
        assert_eq!(fs::read_to_string(&ini)?, "edited");
        action(root, "rollback", &p.id, "")?;
        assert_eq!(fs::read_to_string(&script)?, "v1");
        action(root, "toggle", &p.id, "")?;
        assert!(!script.exists());
        assert!(ini.exists());
        action(root, "good", "", "")?;
        assert!(script.exists());
        action(root, "remove", &p.id, "")?;
        assert!(!script.exists());
        assert!(!ini.exists());
        action(root, "rollback", &p.id, "")?;
        assert_eq!(fs::read_to_string(&ini)?, "edited");
        action(root, "preset", "Vanilla", "")?;
        let mut cmd = std::process::Command::new("unused");
        prepare(&mut cmd, root)?;
        assert!(cmd.get_envs().any(|(s, _)| s == "LARP_NO_MODS"));
        Ok(())
    }
    #[test]
    fn legacy() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path();
        for s in ["scripts", "native/scripts"] {
            fs::create_dir_all(root.join(s))?;
            fs::write(root.join(s).join("A.luau"), s)?;
        }
        let dir = root.join("mods");
        assert_eq!(describe(&dir)?.packages.len(), 1);
        assert!(!root.join("ModLibrary").exists());
        action(root, "toggle", "a.luau", "")?;
        assert!(!root.join("scripts/A.luau").exists());
        action(root, "toggle", "a.luau", "")?;
        action(root, "adopt", "", "")?;
        assert!(!describe(&dir)?.packages[0].manual);
        action(root, "preset", "Multiplayer", "")?;
        action(root, "preset", "Custom", "")?;
        assert_eq!(
            fs::read_to_string(root.join("native/scripts/A.luau"))?,
            "native/scripts"
        );
        assert_eq!(fs::read_to_string(root.join("scripts/A.luau"))?, "scripts");
        Ok(())
    }
    #[test]
    fn collision() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path();
        let a = sample(root, "v1");
        fs::create_dir_all(root.join("plugins"))?;
        fs::write(root.join("plugins/sample.ini"), "old")?;
        assert!(add(root, &[a], false, None).is_err());
        assert!(!root.join("scripts/example.luau").exists());
        assert!(check(root, "../bad").is_err());
        assert!(policy("mods/order.txt").is_err());
        assert!(policy("native/tequila.exe").is_err());
        Ok(())
    }
    #[test]
    fn signed() -> Result<()> {
        use ring::signature::{Ed25519KeyPair, KeyPair};
        let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let pk = hex::encode(key.public_key().as_ref());
        let data = serde_json::json!({"serial":4,"rules":"demo|Example|demo.asi||6|||release"})
            .to_string();
        let msg = serde_json::to_vec(
            &serde_json::json!({"payload":data,"signature":hex::encode(key.sign(data.as_bytes()).as_ref())}),
        )?;
        verify(&msg, &pk, 3)?;
        assert!(verify(&msg, &pk, 4).is_err());
        assert!(verify(&msg, &"00".repeat(32), 0).is_err());
        Ok(())
    }
    #[test]
    fn archives() -> Result<()> {
        let Some(dir) = std::env::var_os("TQ_ARCHIVES").map(PathBuf::from) else {
            return Ok(());
        };
        for r in builtins() {
            let t = tempfile::tempdir()?;
            let file = dir.join(install::file_part(&r.url));
            assert_eq!(digest(&file)?, r.sha256);
            add(t.path(), &[file], false, Some(&r))?;
            let p = read(t.path())?.packages.remove(&r.id).unwrap();
            println!("{} staged {} files", p.id, p.files.len());
            assert!(p.files.len() > 0);
            if r.id == "phone-kit" {
                assert!(p.files.keys().any(|k| k.ends_with("phone-kit.js")));
            }
            if r.id == "vise" {
                assert!(p.files.keys().any(|k| k.ends_with("profiles/1.0.2.1.json")));
            }
        }
        Ok(())
    }
    #[test]
    fn sample_view() -> Result<()> {
        if let Some(dir) = std::env::var_os("TQ_SAMPLE").map(PathBuf::from) {
            let snap = super::super::snapshot(dir.join("mods"))?;
            assert!(snap.game_folder.is_none());
            install::check_writable(&dir.join("mods"))?;
            let dest =
                PathBuf::from(std::env::var_os("TQ_ARCHIVES").unwrap()).join("manager-view.json");
            fs::write(dest, serde_json::to_vec(&snap)?)?;
        }
        Ok(())
    }
    #[test]
    #[ignore]
    fn stage_import() -> Result<()> {
        let root = PathBuf::from(std::env::var_os("TQ_STAGE").context("test folder absent")?);
        ensure!(
            root.ends_with("v2-staging")
                && !root.join("tequila.exe").exists()
                && !root.join("ModLibrary").exists(),
            "Staging only"
        );
        action(&root, "adopt", "", "")?;
        let l = read(&root)?;
        println!(
            "{} packages, {} paths",
            l.packages.len(),
            l.packages.values().map(|p| p.files.len()).sum::<usize>()
        );
        for p in l.packages.values() {
            println!("{} ({})", p.title, p.files.len());
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
#[ignore]
fn rehearsal() -> Result<()> {
    let root = PathBuf::from(std::env::var_os("TQ_STAGE").context("test folder absent")?);
    ensure!(
        root.ends_with("v2-staging")
            && !root.join("tequila.exe").exists()
            && root.join(STATE).exists(),
        "Staging only"
    );
    let original = read(&root)?;
    let mut n = 0;
    for p in original.packages.values() {
        for (rel, h) in &p.files {
            assert_eq!(digest(&blob(&root, h)?)?, *h);
            assert_eq!(digest(&root.join(rel))?, *h);
            n += 1;
        }
    }
    println!("Verified {n} placements");
    action(&root, "toggle", "kerosene", "")?;
    assert!(
        !root.join("native/plugins/Kerosene.asi").exists()
            && !root.join("plugins/Kerosene.asi").exists()
    );
    action(&root, "toggle", "kerosene", "")?;
    action(&root, "preset", "Multiplayer", "")?;
    assert!(!root.join("plugins/EnhancedGore.asi").exists());
    action(&root, "preset", "Custom", "")?;
    assert_eq!(read(&root)?.packages, original.packages);
    for p in original.packages.values() {
        for (rel, h) in &p.files {
            if entrypoint(rel) {
                assert_eq!(digest(&root.join(rel))?, *h)
            }
        }
    }
    save(&root, STATE, &original)?;
    println!("Mirror toggles, multiplayer and restore passed");
    Ok(())
}
