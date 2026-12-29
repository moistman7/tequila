// Adapted from VK 94ca6b8 (GPL-3.0-or-later).
use super::*;
use std::ffi::OsStr;

#[test]
fn auto_ultrawide_leaves_the_native_display_size_to_the_game() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    shader_fixture(root);
    fs::write(root.join(GAME_EXE), b"exe").unwrap();
    let mut cfg = Config::default();
    cfg.paths.game_dir = root.into();
    cfg.paths.larp_exe = root.join("tequila.exe");
    cfg.paths.cache_dir = root.join("cache");
    cfg.paths.data_dir = root.join("data");
    cfg.launch.prepare_mode = "balanced".into();
    for console in ["series-s", "series-x"] {
        cfg.launch.console = console.into();
        for ultrawide in [true, false] {
            cfg.launch.ultrawide = ultrawide;
            for resolution in [DEFAULT, "3440x1440"] {
                cfg.launch.resolution = resolution.into();
                for kind in [Kind::Play, Kind::Shaders] {
                    let cmd = prepare_command(&cfg, root, kind).unwrap();
                    let env = |name: &str| {
                        cmd.get_envs()
                            .find(|(k, _)| *k == OsStr::new(name))
                            .and_then(|(_, v)| v)
                    };
                    assert_eq!(
                        env("LARP_RESOLUTION"),
                        (resolution != DEFAULT).then(|| OsStr::new(resolution))
                    );
                    assert_eq!(
                        env("LARP_ULTRAWIDE"),
                        ultrawide.then(|| OsStr::new("1"))
                    );
                }
            }
        }
    }
}

#[test]
fn a_stream_budget_brought_along_must_fit_a_small_card() {
    let fit = |budget: Option<u64>, vram_mib: u64, keep: bool| {
        let mut launch = config::LaunchOptions { stream_budget: budget, card_budget: Some(5000), ..Default::default() };
        let said = fit_stream_budget(&mut launch, vram_mib << 20, keep);
        assert_eq!(said.is_some(), launch.stream_budget != budget);
        assert_eq!(launch.card_budget, Some(5000));
        launch.stream_budget
    };
    // A laptop's RTX 4050 (6 GB), an RTX 4060 (8 GB): too much goes, what fits stays.
    for (vram, too_much, fits) in [(5921, 6236, 3000), (5921, 4096, 3947), (8188, 6236, 5458)] {
        assert_eq!(fit(Some(too_much), vram, false), None, "{vram}");
        assert_eq!(fit(Some(too_much), vram, true), Some(too_much), "{vram}: LARP_STREAM_BUDGET_FIT=0");
        assert_eq!(fit(Some(fits), vram, false), Some(fits), "{vram}");
    }
    // Nothing is known of the card, it shares the PC's memory, or it is large.
    for vram in [0, 128, 2048, 10_240, 12_282, 24_564] {
        assert_eq!(fit(Some(20_000), vram, false), Some(20_000), "{vram}");
    }
    assert_eq!(fit(None, 5921, false), None);
}

#[test]
fn a_budget_left_out_reaches_neither_engine() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    shader_fixture(root);
    fs::write(root.join(GAME_EXE), b"exe").unwrap();
    let mut cfg = Config::default();
    cfg.paths.game_dir = root.into();
    cfg.paths.larp_exe = root.join("tequila.exe");
    cfg.paths.cache_dir = root.join("cache");
    cfg.paths.data_dir = root.join("data");
    cfg.launch.stream_budget = Some(6236);
    let given = |cfg: &Config| {
        let classic = prepare_command(cfg, root, Kind::Play).unwrap().get_args().any(|arg| arg == "--stream-budget");
        let native = native::environment(cfg, root, None).iter().any(|(name, _)| *name == "LARP_STREAM_BUDGET_MB");
        (classic, native)
    };
    assert_eq!(given(&cfg), (true, true));
    assert!(fit_stream_budget(&mut cfg.launch, 5921 << 20, false).is_some());
    assert_eq!(given(&cfg), (false, false));
}
