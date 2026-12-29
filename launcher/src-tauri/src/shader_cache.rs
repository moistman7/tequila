//! "Clear Shader Cache": deletes the shaders and pipelines both versions of the game keep on this PC. Every one of them
//! is made again, by "Prepare Shaders" or while playing.
//!
//! Only what the engines are known to write is taken, by name: the player chooses the cache folder, and other things may
//! lie in it. The driver's own caches (NVIDIA's, Windows' `D3DSCache`) belong to every program of the PC and stay.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use serde::Serialize;

use crate::{config::Config, game_state, native};

/// What the classic version keeps in `<cache>/pipelines` beside its folders `blobs*`
/// (`crates/larp-gpu/src/pipeline/created.rs`).
const LISTS: [&str; 6] = [
    "created-shaders.bin",
    "created-pipelines.bin",
    "quad-pipelines.txt",
    "drawn-pipelines.txt",
    "drawn-runs.txt",
    "drawn-runs.txt.new",
];
/// `crates/larp-gpu/src/pipeline/manifest.rs`
const MANIFEST: &str = "warm-manifest-";
/// Shaders of mods converted for the native version (`apps/larp/src/native/modpacks.rs`): not the mods themselves.
const MOD_CACHE: &str = "mod-cache";

const STILL_RUNNING: &str = "TEQUILA is still running. Close it before clearing the shader cache.";

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cleared {
    pub removed_files: u64,
    pub freed_bytes: u64,
    /// The folders something was deleted from.
    pub locations: Vec<PathBuf>,
    /// Files that could not be deleted, as another program holds them.
    pub failed_files: u64,
}

/// The caller holds the lock no start gets past, and has seen that the launcher itself runs nothing.
pub fn clear(config: &Config) -> Result<Cleared> {
    ensure!(!native::running(), native::RUNNING);
    // (Also a classic game, or its shader preparation, that this launcher did not start.)
    ensure!(game_state::sample(None, None).is_none(), STILL_RUNNING);
    if let Some(folder) = native::folder(&config.paths.larp_exe) {
        native::stop_later(&folder)?;
        // Its programs are gone a moment after they let go of the lock.
        let began = Instant::now();
        while native::at_work(&folder) {
            ensure!(began.elapsed() < Duration::from_secs(10), STILL_RUNNING);
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(remove(config))
}

fn remove(config: &Config) -> Cleared {
    let mut cleared = Cleared::default();
    let cache = &config.paths.cache_dir;
    if cache.is_absolute() {
        cleared.within(&cache.join("shaders"), Cleared::classic_shaders);
        cleared.within(&cache.join("pipelines"), Cleared::pipelines);
    }
    if let Some(folder) = native::folder(&config.paths.larp_exe) {
        cleared.within(&folder, Cleared::native_pack);
    }
    cleared
}

fn is_hex(name: &str, digits: usize) -> bool {
    name.len() == digits && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// What lies in `dir`, by name and kind. Nothing where there is no such folder.
fn entries(dir: &Path) -> impl Iterator<Item = (String, fs::FileType, PathBuf)> {
    fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|entry| {
        Some((entry.file_name().into_string().ok()?, entry.file_type().ok()?, entry.path()))
    })
}

impl Cleared {
    fn within(&mut self, dir: &Path, work: fn(&mut Self, &Path)) {
        let before = self.removed_files;
        work(self, dir);
        if self.removed_files > before {
            self.locations.push(dir.to_owned());
        }
    }

    /// `<two digits>/<the other 62>` of each key, and what a write that was cut short left
    /// (`crates/larp-pipeline/src/cache.rs`).
    fn classic_shaders(&mut self, dir: &Path) {
        for (name, kind, bucket) in entries(dir) {
            if !kind.is_dir() || !is_hex(&name, 2) {
                continue;
            }
            for (name, kind, path) in entries(&bucket) {
                if kind.is_file() && (is_hex(&name, 62) || name.starts_with(".tmp-")) {
                    self.file(&path);
                }
            }
            // (Stays where something else lies in it.)
            let _ = fs::remove_dir(&bucket);
        }
    }

    /// Those of the classic version, and the folder of the native one.
    fn pipelines(&mut self, dir: &Path) {
        for (name, kind, path) in entries(dir) {
            if kind.is_dir() {
                if name == "blobs" || name.starts_with("blobs-") {
                    self.tree(&path);
                }
            } else if kind.is_file() && (LISTS.contains(&name.as_str()) || name.starts_with(MANIFEST)) {
                self.file(&path);
            }
        }
        if let Some(cache) = dir.parent() {
            self.tree(&native::pipelines(cache));
        }
    }

    fn native_pack(&mut self, folder: &Path) {
        for path in native::made_shaders(folder) {
            self.tree(&path);
        }
        let mods = folder.join(MOD_CACHE);
        for (_, kind, of_mod) in entries(&mods) {
            if !kind.is_dir() {
                continue;
            }
            for (name, kind, path) in entries(&of_mod) {
                if kind.is_file() && name.split('.').next().is_some_and(|key| is_hex(key, 64)) {
                    self.file(&path);
                }
            }
            let _ = fs::remove_dir(&of_mod);
        }
        let _ = fs::remove_dir(&mods);
    }

    /// A file, or a folder with all in it. Links stay: what they lead to is not ours.
    fn tree(&mut self, path: &Path) {
        let Ok(about) = fs::symlink_metadata(path) else { return };
        if about.is_file() {
            self.file(path);
        } else if about.is_dir() {
            for entry in fs::read_dir(path).into_iter().flatten().flatten() {
                self.tree(&entry.path());
            }
            let _ = fs::remove_dir(path);
        }
    }

    /// One that cannot be deleted does not keep the others.
    fn file(&mut self, path: &Path) {
        let bytes = fs::symlink_metadata(path).map_or(0, |about| about.len());
        match fs::remove_file(path) {
            Ok(()) => {
                self.removed_files += 1;
                self.freed_bytes += bytes;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                eprintln!("launcher: {} could not be deleted: {error}", path.display());
                self.failed_files += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(root: &Path) -> Config {
        let mut config = Config::default();
        config.paths.larp_exe = root.join("tequila.exe");
        config.paths.cache_dir = root.join("cache");
        config.paths.data_dir = root.join("data");
        config
    }

    fn put(root: &Path, names: &[String]) {
        for name in names {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"12345").unwrap();
        }
    }

    fn owned(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn cached() -> Vec<String> {
        let mut all = owned(&[
            "cache/shaders/ab/.tmp-12-0",
            "cache/pipelines/blobs/10/0123456789abcdef0123456789abcd",
            "cache/pipelines/blobs-10de-2684-00200010000f1000/blobs.data",
            "cache/pipelines/blobs-10de-2684-00200010000f1000/blobs.index",
            "cache/pipelines/warm-manifest-v2-00ff.bin",
            "cache/pipelines/pc/pipelines.bin",
            "cache/pipelines/pc/pipelines.list",
            "cache/pipelines/pc/created.bin",
            "cache/pipelines/pc/finished-1f.bin",
            "native/render.pack",
            "native/render.pack.from",
            "native/render.pack.missing.txt",
            "native/render.pack.77.part",
            "native/render.pipelines",
            "native/render.pipelines.from",
            "native/prepared.txt",
            "native/making/render.pack-1-b9/0",
        ]);
        all.extend(LISTS.map(|name| format!("cache/pipelines/{name}")));
        all.push(format!("cache/shaders/ab/{}", "c".repeat(62)));
        all.push(format!("cache/shaders/0f/{}", "1".repeat(62)));
        all.push(format!("native/mod-cache/gore/{}.pack", "a".repeat(64)));
        all.push(format!("native/mod-cache/gore/{}.sum", "a".repeat(64)));
        all
    }

    fn kept() -> Vec<String> {
        owned(&[
            "tequila.exe",
            "bindings.ini",
            "launcher-config.json",
            "mods/a-mod/shaders/x.dxil",
            "shaders/replace/ab.dxil",
            "data/7952987A/settings.ini",
            "data/7952987A/storage/save0",
            "native/tequila.exe",
            "native/tequila-native.exe",
            "native/tequila_native.dll",
            "native/D3D12/D3D12Core.dll",
            "native/mods/another/mod.dll",
            "native/of-the-player.txt",
            "native/mod-cache/gore/notes.txt",
            "cache/images/image.bin",
            "cache/dstorage/ab/decoded",
            "cache/D3DSCache/x.val",
            "cache/shaders/replace/ab.dxil",
            "cache/shaders/ab/notes.txt",
            "cache/shaders/readme.txt",
            "cache/pipelines/notes.txt",
            "cache/pipelines/other/created-pipelines.bin",
        ])
    }

    #[test]
    fn both_versions_shaders_go_and_everything_else_stays() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let (cached, kept) = (cached(), kept());
        put(root, &cached);
        put(root, &kept);

        let cleared = remove(&config(root));
        for name in &cached {
            assert!(!root.join(name).exists(), "{name} is still there");
        }
        for name in &kept {
            assert_eq!(fs::read(root.join(name)).unwrap(), b"12345", "{name}");
        }
        assert_eq!(cleared.removed_files, cached.len() as u64);
        assert_eq!(cleared.freed_bytes, 5 * cached.len() as u64);
        assert_eq!(cleared.failed_files, 0);
        assert_eq!(cleared.locations, [root.join("cache/shaders"), root.join("cache/pipelines"), root.join("native")]);
        for gone in ["cache/shaders/0f", "cache/pipelines/blobs", "cache/pipelines/pc", "native/making"] {
            assert!(!root.join(gone).exists(), "{gone}");
        }

        // A second time there is nothing left to do.
        let again = remove(&config(root));
        assert_eq!((again.removed_files, again.freed_bytes, again.failed_files), (0, 0, 0));
        assert!(again.locations.is_empty());
    }

    #[test]
    fn missing_folders_and_unset_paths_are_no_error() {
        let temp = tempfile::tempdir().unwrap();
        assert_eq!(remove(&config(temp.path())).removed_files, 0);
        // Without `tequila.exe` the cache is cleared all the same.
        let mut config = config(temp.path());
        config.paths.larp_exe = PathBuf::new();
        put(temp.path(), &cached());
        let cleared = remove(&config);
        assert_eq!(cleared.locations.len(), 2);
        assert!(temp.path().join("native/render.pack").is_file());
        // A cache folder that is not chosen is not looked for beside the launcher.
        config.paths.cache_dir = PathBuf::new();
        assert_eq!(remove(&config).removed_files, 0);
    }

    #[test]
    fn a_cache_folder_shared_with_the_install_loses_only_the_cache() {
        let temp = tempfile::tempdir().unwrap();
        let mut config = config(temp.path());
        config.paths.cache_dir = temp.path().to_owned();
        let shader = format!("shaders/ab/{}", "c".repeat(62));
        put(temp.path(), &[shader.clone()]);
        put(temp.path(), &kept());
        assert_eq!(remove(&config).removed_files, 1);
        assert!(!temp.path().join(shader).exists());
        for name in kept() {
            assert!(temp.path().join(&name).is_file(), "{name}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_file_in_use_does_not_keep_the_others() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = tempfile::tempdir().unwrap();
        put(temp.path(), &cached());
        let busy = temp.path().join("cache/pipelines/pc/pipelines.bin");
        let held = fs::File::options().read(true).share_mode(0).open(&busy).unwrap();
        let cleared = remove(&config(temp.path()));
        assert_eq!((cleared.failed_files, cleared.removed_files), (1, cached().len() as u64 - 1));
        drop(held);
        assert_eq!(remove(&config(temp.path())).removed_files, 1);
        assert!(!busy.exists());
    }

    /// Junctions need no rights, unlike the links of `std`.
    #[cfg(windows)]
    #[test]
    fn links_inside_the_cache_are_not_followed() {
        let temp = tempfile::tempdir().unwrap();
        put(temp.path(), &owned(&["saves/save0", "cache/pipelines/blobs/x"]));
        let (link, to) = (temp.path().join("cache/pipelines/blobs/link"), temp.path().join("saves"));
        // (`mklink` takes a `/` in a path for a switch.)
        let plain = |path: &Path| path.to_string_lossy().replace('/', "\\");
        let made = crate::process::command("cmd.exe").args(["/d", "/c", "mklink", "/J", &plain(&link), &plain(&to)]).output().unwrap();
        assert!(made.status.success());
        assert_eq!(remove(&config(temp.path())).removed_files, 1);
        assert!(to.join("save0").is_file());
    }

    /// The names the engines write, where this checkout has their sources.
    #[test]
    fn the_engines_write_what_is_deleted() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let has = |file: &str, texts: &[&str]| {
            let Ok(source) = fs::read_to_string(repo.join(file)) else { return };
            for text in texts {
                assert!(source.contains(text), "{file}: {text}");
            }
        };
        has("crates/larp-gpu/src/pipeline/created.rs", &LISTS[..5]);
        has("crates/larp-gpu/src/pipeline/created.rs", &["with_extension(\"txt.new\")"]);
        has("crates/larp-gpu/src/pipeline/manifest.rs", &[MANIFEST]);
        has("crates/larp-gpu/src/pipeline/blobs.rs", &["join(\"blobs\")", "\"blobs-{"]);
        has("crates/larp-pipeline/src/cache.rs", &["\".tmp-{}"]);
        has("apps/larp/src/native/modpacks.rs", &["join(\"mod-cache\")"]);
    }
}
