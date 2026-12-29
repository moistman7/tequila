use super::pe::sample;
use super::*;

/// `CHANGES` refuses a second change, so the tests that change something take
/// turns.
pub(crate) fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A config whose tequila.exe is in `root`, and a mod file to add.
fn setup(root: &Path) -> (Config, PathBuf) {
    let mut config = Config::default();
    config.paths.larp_exe = root.join("tequila.exe");
    fs::write(&config.paths.larp_exe, b"exe").unwrap();
    let source = root.join("One.dll");
    fs::write(&source, sample::dll(&[])).unwrap();
    (config, source)
}

fn names(list: &ModList) -> Vec<(&str, Option<usize>)> {
    list.mods
        .iter()
        .map(|row| (row.name.as_str(), row.position))
        .collect()
}

fn row<'a>(list: &'a ModList, name: &str) -> &'a ModRow {
    list.mods.iter().find(|row| row.name == name).unwrap()
}

#[test]
fn the_commands_work_on_the_folder_beside_tequila_exe() {
    let _turn = turn();
    let root = tempfile::tempdir().unwrap();
    let (config, source) = setup(root.path());
    let dir = root.path().join("mods");

    let empty = list_mods(config.clone()).unwrap();
    assert_eq!(empty.dir, dir);
    assert!(empty.mods.is_empty());
    assert!(!dir.exists(), "listing must not create the folder");

    let one = vec![source];
    let added = install_mods(config.clone(), one.clone(), false).unwrap();
    assert_eq!(added.installed, ["One.dll"]);
    assert_eq!(names(&added.list), [("One.dll", Some(1))]);
    let asked = install_mods(config.clone(), one.clone(), false).unwrap();
    assert_eq!(asked.conflicts, ["One.dll"]);
    assert!(asked.installed.is_empty());
    let replaced = install_mods(config.clone(), one, true).unwrap();
    assert_eq!(replaced.installed, ["One.dll"]);
    let second = root.path().join("two.asi");
    fs::write(&second, sample::dll(&[])).unwrap();
    install_mods(config.clone(), vec![second], false).unwrap();

    let moved = move_mod(config.clone(), "two.asi".into(), 1).unwrap();
    assert_eq!(names(&moved), [("two.asi", Some(1)), ("One.dll", Some(2))]);

    let off = set_mod_enabled(config.clone(), "two.asi".into(), false).unwrap();
    assert_eq!(names(&off), [("One.dll", Some(1)), ("two.asi", None)]);

    assert!(set_mods_off(config.clone(), true).unwrap().all_off);
    assert!(!set_mods_off(config.clone(), false).unwrap().all_off);

    let left = remove_mod(config.clone(), "One.dll".into()).unwrap();
    assert_eq!(names(&left), [("two.asi", None)]);
    assert!(dir.join("removed").join("One.dll").is_file());

    assert!(remove_mod(config, r"..\tequila.exe".into()).is_err());
    assert!(root.path().join("tequila.exe").is_file());
}

#[test]
fn nothing_works_until_tequila_exe_is_chosen() {
    let _turn = turn();
    let config = Config::default();
    assert!(list_mods(config.clone()).is_err());
    assert!(set_mods_off(config.clone(), true).is_err());
    assert!(folder_to_open(&config).is_err());
}

#[test]
fn nothing_is_written_when_tequila_exe_is_in_the_game_folder() {
    let _turn = turn();
    let root = tempfile::tempdir().unwrap();
    let (config, source) = setup(root.path());
    fs::write(root.path().join(larp_modman::GAME_EXE), b"game").unwrap();

    assert!(list_mods(config.clone()).unwrap().game_folder.is_some());
    assert!(install_mods(config.clone(), vec![source], false).is_err());
    assert!(set_mods_off(config.clone(), true).is_err());
    assert!(folder_to_open(&config).is_err());
    assert!(!root.path().join("mods").exists());
}

#[test]
fn a_second_change_waits_for_no_one_and_is_refused() {
    let _turn = turn();
    let root = tempfile::tempdir().unwrap();
    let (config, _) = setup(root.path());
    let inner = exclusive(&config, |_| {
        Ok(set_mods_off(config.clone(), true).unwrap_err())
    });
    assert!(inner.unwrap().0.contains("still running"));
}

#[test]
fn an_asi_file_is_shown_with_the_mod_that_loads_it() {
    let _turn = turn();
    let root = tempfile::tempdir().unwrap();
    let (config, _) = setup(root.path());
    let dir = root.path().join("mods");
    fs::create_dir_all(&dir).unwrap();
    for name in ["ViceHook.dll", "Route.asi", "Plain.dll"] {
        fs::write(dir.join(name), sample::dll(&[])).unwrap();
    }
    let list = list_mods(config.clone()).unwrap();
    assert_eq!(
        row(&list, "Route.asi").host.as_deref(),
        Some("ViceHook.dll")
    );
    assert_eq!(row(&list, "Plain.dll").host, None);
    assert!(row(&list, "ViceHook.dll").is_host);

    // Without its host, Tequila loads the file itself.
    let list = set_mod_enabled(config, "ViceHook.dll".into(), false).unwrap();
    assert_eq!(row(&list, "Route.asi").host, None);
}

#[test]
fn problems_are_found_without_loading_anything() {
    let root = tempfile::tempdir().unwrap();
    let (config, _) = setup(root.path());
    let dir = root.path().join("mods");
    fs::create_dir_all(dir.join("disabled")).unwrap();
    let write = |name: &str, data: Vec<u8>| fs::write(dir.join(name), data).unwrap();
    write("Good.dll", sample::dll(&["KERNEL32.dll"]));
    write(
        "Needs.dll",
        sample::dll(&["KERNEL32.dll", "no_such_dll_tq.dll"]),
    );
    write("Friend.dll", sample::dll(&["Good.dll"]));
    write("Old.dll", sample::file(0x014C, 0x2000, &[]));
    write("Text.asi", b"text".to_vec());
    write("Twice.dll", sample::dll(&[]));
    write("disabled/Twice.dll", sample::dll(&[]));

    let list = list_mods(config).unwrap();
    let code = |name: &str| row(&list, name).problem.as_ref().map(|found| found.code);
    assert_eq!(code("Good.dll"), None);
    assert_eq!(code("Old.dll"), Some("not64Bit"));
    assert_eq!(code("Text.asi"), Some("broken"));
    assert_eq!(code("Twice.dll"), Some("duplicate"));
    assert_eq!(
        row(&list, "Needs.dll").problem,
        Some(Problem {
            code: "missingDlls",
            names: vec!["no_such_dll_tq.dll".into()],
        })
    );
    println!("Friend.dll: {:?}", code("Friend.dll"));
}

/// `ui/mods.ts` reads these names.
#[test]
fn the_page_gets_the_names_it_reads() {
    let root = tempfile::tempdir().unwrap();
    let (config, _) = setup(root.path());
    let dir = root.path().join("mods");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("One.asi"), b"text").unwrap();
    let json = serde_json::to_value(list_mods(config).unwrap()).unwrap();
    let keys = |value: &serde_json::Value| {
        let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        keys.join(" ")
    };
    assert_eq!(keys(&json), "allOff compatibility dir envOff gameFolder library mods");
    let row = &json["mods"][0];
    assert_eq!(
        keys(row),
        "enabled host isHost kind name path position problem size"
    );
    assert_eq!(keys(&row["problem"]), "code names");
}

#[test]
fn separate_portable_folder_under_a_loose_download() {
    let dir = tempfile::tempdir().unwrap();
    let loose=dir.path();
    let root=loose.join("portable");
    fs::create_dir(&root).unwrap();
    fs::write(loose.join(larp_modman::GAME_EXE),b"download").unwrap();
    assert!(install::check_writable(&root.join("mods")).is_err());
    for name in ["tequila-portable.txt","tequila-launcher.exe","tequila.exe"] {
        fs::write(root.join(name),b"test").unwrap();
    }
    assert!(install::check_writable(&root.join("mods")).is_ok());
    fs::write(loose.join("shaders.rpf"),b"archive").unwrap();
    assert!(install::check_writable(&root.join("mods")).is_err());
    fs::remove_file(loose.join("shaders.rpf")).unwrap();
    fs::write(root.join(larp_modman::GAME_EXE),b"game").unwrap();
    assert!(install::check_writable(&root.join("mods")).is_err());
}
