//! VISE reads loose assets relative to the running executable. Native runs
//! one directory below the launcher. Keep both placements in one package so
//! the normal transaction, conflict checks and rollback cover both copies.
use super::*;

pub(super) fn recognized(rel: &str) -> bool {
    let Some((base, rest)) = rel.split_once('/') else {
        return false;
    };
    let Some((dir, file)) = rest.split_once('/') else {
        return false;
    };
    install::same(base, "mods")
        && ((install::same(dir, "textures") && install::has_extension(file, &["dgtex"]))
            || (install::same(dir, "stream")
                && install::has_extension(
                    file,
                    &[
                        "zdd", "ztd", "zdr", "zbn", "zcd", "zft", "zpt", "zvr", "zmap", "ztyp",
                        "zfd", "zmmd", "zmt",
                    ],
                )))
}

pub(super) fn active_file(rel: &str) -> bool {
    recognized(rel.strip_prefix("native/").unwrap_or(rel))
}

/// Players copied the files beside the Native executable themselves while the
/// launcher did not. One that is the package's own, byte for byte, is taken over.
pub(super) fn copied_by_hand(rel: &str, wanted: &str, actual: &str) -> bool {
    wanted == actual && rel.strip_prefix("native/").is_some_and(recognized)
}

pub(super) fn mirror(root: &Path, lib: &mut Library) -> Result<bool> {
    if !root.join("native/vise_core.dll").is_file()
        && !lib
            .packages
            .values()
            .any(|p| p.enabled && p.files.contains_key("native/vise_core.dll"))
    {
        return Ok(false);
    }
    let mut changed = false;
    for package in lib.packages.values_mut().filter(|p| !p.manual) {
        let mut missing = Files::new();
        for (rel, hash) in &package.files {
            if !recognized(rel) {
                continue;
            }
            let target = format!("native/{rel}");
            if !package.files.contains_key(&target) {
                policy(&target)?;
                check(root, &target)?;
                missing.insert(target, hash.clone());
            }
        }
        changed |= !missing.is_empty();
        package.files.extend(missing);
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    const MODEL: &str = "mods/stream/roads/sign.zdr";
    const TYPE: &str = "mods/stream/addon/bar.ztyp";
    const TEX: &str = "mods/textures/brands/ad.dgtex";

    fn put(base: &Path, rel: &str, data: &[u8]) -> Result<()> {
        let path = base.join(rel);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, data)?;
        Ok(())
    }

    fn pack(root: &Path) -> Result<PathBuf> {
        let src = root.join("city");
        for rel in [MODEL, TYPE, TEX] {
            put(&src.join("bin"), rel, b"one")?;
        }
        Ok(src)
    }

    #[test]
    fn asset_only_package_updates_rolls_back_and_toggles_both_layouts() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        put(root, "native/vise_core.dll", b"installed")?;
        let src = pack(root)?;
        put(&src, "bin/mods/unrelated.ini", b"ignore")?;
        add(root, std::slice::from_ref(&src), false, None)?;
        let lib = read(root)?;
        let id = &lib.last;
        assert_eq!(lib.packages[id].files.len(), 6);
        assert!(!root.join("mods/unrelated.ini").exists());
        put(&src.join("bin"), TEX, b"two")?;
        add(root, &[src], true, None)?;
        assert_eq!(fs::read(root.join("native").join(TEX))?, b"two");
        action(root, "rollback", id, "")?;
        for op in ["toggle", "toggle", "remove", "rollback"] {
            action(root, op, id, "")?;
            let active = read(root)?.packages.get(id).is_some_and(|p| p.enabled);
            for base in [root.to_owned(), root.join("native")] {
                for rel in [MODEL, TYPE, TEX] {
                    assert_eq!(base.join(rel).exists(), active);
                    if active {
                        assert_eq!(fs::read(base.join(rel))?, b"one");
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn existing_packages_migrate_once_without_overwriting_manual_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let src = pack(root)?;
        put(&src, "bin/scripts/places.luau", b"script")?;
        add(root, &[src], false, None)?;
        let mut cmd = std::process::Command::new("unused");
        prepare(&mut cmd, root)?;
        assert!(!root.join("native").join(MODEL).exists());
        let before = fs::read(root.join(STATE))?;
        put(root, "native/vise_core.dll", b"installed")?;
        let manual = root.join("native").join(TEX);
        put(&root.join("native"), TEX, b"mine")?;
        assert!(prepare(&mut cmd, root).is_err());
        assert_eq!(fs::read(root.join(STATE))?, before);
        assert_eq!(fs::read(&manual)?, b"mine");
        assert!(!root.join("native").join(MODEL).exists());
        fs::remove_file(manual)?;
        prepare(&mut cmd, root)?;
        let migrated = fs::read(root.join(STATE))?;
        assert_eq!(fs::read(root.join("native").join(MODEL))?, b"one");
        prepare(&mut cmd, root)?;
        assert_eq!(fs::read(root.join(STATE))?, migrated);
        Ok(())
    }

    #[test]
    fn files_copied_by_hand_are_taken_over() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        add(root, &[pack(root)?], false, None)?;
        let id = read(root)?.last;
        put(root, "native/vise_core.dll", b"installed")?;
        for rel in [MODEL, TYPE, TEX] {
            put(&root.join("native"), rel, b"one")?;
        }
        prepare(&mut std::process::Command::new("unused"), root)?;
        action(root, "toggle", &id, "")?;
        assert!(!root.join("native").join(TEX).exists());
        action(root, "toggle", &id, "")?;
        assert_eq!(fs::read(root.join("native").join(TEX))?, b"one");
        Ok(())
    }

    #[test]
    fn a_changed_file_of_a_disabled_package_is_left_alone() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        add(root, &[pack(root)?], false, None)?;
        let mut old = read(root)?;
        let id = old.last.clone();
        old.packages.get_mut(&id).unwrap().enabled = false;
        save(root, STATE, &old)?;
        put(root, TEX, b"mine")?;
        put(root, "native/vise_core.dll", b"installed")?;
        prepare(&mut std::process::Command::new("unused"), root)?;
        assert_eq!(fs::read(root.join(TEX))?, b"mine");
        assert!(!root.join(MODEL).exists());
        Ok(())
    }

    #[test]
    fn disabled_legacy_package_stays_disabled_until_enabled() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        add(root, &[pack(root)?], false, None)?;
        let mut old = read(root)?;
        let id = old.last.clone();
        old.packages.get_mut(&id).unwrap().enabled = false;
        save(root, STATE, &old)?;
        put(root, "native/vise_core.dll", b"installed")?;
        prepare(&mut std::process::Command::new("unused"), root)?;
        assert!(!root.join(TEX).exists());
        assert!(!root.join("native").join(TEX).exists());
        action(root, "toggle", &id, "")?;
        assert_eq!(fs::read(root.join("native").join(TEX))?, b"one");
        Ok(())
    }

    #[test]
    fn only_vise_data_in_the_expected_directories_is_mirrored() {
        assert!(recognized("mods/Stream/A/B.ZMAP"));
        assert!(recognized("mods/Textures/Name.DGTEX"));
        for rel in [
            "mods/streaming/a.zdr",
            "mods/stream/a.dll",
            "mods/stream/a.ini",
            "mods/stream/a.dgtex",
            "mods/textures/a.zdr",
            "mods/textures/a.png",
            "mods/other/a.dgtex",
            "native/mods/stream/a.zdr",
        ] {
            assert!(!recognized(rel), "{rel}");
        }
    }
}
