//! Opt-in per-module capabilities. Resolution happens after bootstrapping the hosts.
use super::module_loaded;
use larp_modman::compat::Profile;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static KEROSENE_KEYS: OnceLock<()> = OnceLock::new();
pub(crate) fn default_kerosene_key() -> bool {
    KEROSENE_KEYS.get().is_none()
}
static AUTO_COPY: OnceLock<()> = OnceLock::new();
static ACTIVE: OnceLock<Vec<Profile>> = OnceLock::new();
pub(crate) fn active() -> &'static [Profile] {
    ACTIVE.get().map_or(&[], Vec::as_slice)
}

pub(crate) fn start() {
    if super::LOADED.get().is_none() || larp_modman::env_off() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(root) = exe.parent().and_then(super::tequilas) else {
        return;
    };
    let mods = root.join("mods");
    if larp_modman::is_all_off(&mods) || larp_modman::is_all_off(&root.join("native/mods")) {
        return;
    }
    let (all, issues) = larp_modman::compat::profiles(&mods);
    let automatic = larp_modman::catalog::detect(&mods, &all);
    for issue in issues {
        tracing::warn!("Mod profile: {issue}")
    }
    let mut list = Vec::new();
    let mut reserved = std::collections::BTreeMap::new();
    let auto = automatic.into_iter().filter_map(|m| {
        if m.off || (m.profile.id == "truekeys" && super::truekeys_mod::pending()) {
            return None;
        }
        if let Some(reason) = m.reason {
            tracing::warn!("Mod profile {} inactive: {reason}", m.profile.id);
            return None;
        }
        let mut p = m.profile;
        if p.requires.iter().any(|s| s == "vicehook.dll")
            && !module_loaded("vicehook.dll")
            && module_loaded("vise_core.dll")
            && larp_modman::catalog::alternative_hook(&p.id)
        {
            for dep in &mut p.requires {
                if dep == "vicehook.dll" {
                    *dep = "vise_core.dll".into()
                }
            }
        }
        Some((
            p,
            if m.script {
                "auto, script host only"
            } else {
                "auto"
            },
        ))
    });
    for (p, origin) in all.into_iter().map(|p| (p, "manual")).chain(auto) {
        if let Some(reason) = p.blocked(module_loaded) {
            tracing::warn!("Mod profile {} inactive: {reason}", p.id);
            continue;
        }
        if p.module == "kerosene.asi" {
            let _ = KEROSENE_KEYS.set(());
        }
        if p.mouse && !super::truekeys_mod::waiting(&p.module) {
            tequila_input::note_external_input_mod(&p.module)
        }
        for &key in &p.keys {
            if let Some(other) = reserved.insert(key, p.id.clone()) {
                tracing::warn!("Mod key conflict: F{key} requested by {other} and {}", p.id)
            }
            tequila_input::reserve_mod_key(key);
        }
        tracing::info!(
            "Mod profile {} active ({origin}), COPY={}, input={}, keys={:?}",
            p.id,
            p.copy,
            p.mouse,
            p.keys
        );
        // Built-ins never participate in path lookup or accept loose overlay packs.
        if origin == "manual" {
            list.push(p);
        } else if p.copy {
            let _ = AUTO_COPY.set(());
        }
    }
    for name in tequila_input::EXTERNAL_INPUT_MODS {
        if !super::truekeys_mod::waiting(name) && module_loaded(name) {
            tequila_input::note_external_input_mod(name)
        }
    }
    for name in [
        "ViceHook.dll",
        "vise_core.dll",
        "Kerosene.asi",
        "vise-luau.asi",
        "vise-vfs.asi",
        "sixm_host.dll",
        "sixm.dll",
    ] {
        if module_loaded(name) {
            tracing::info!("Mod runtime loaded: {name}");
        }
    }
    if vodka_players_idle(module_loaded, std::env::var_os(VODKA_PLAYERS_SESSION).is_some()) {
        tracing::warn!("{VODKA_PLAYERS} does nothing here: it is the pause menu's half of VodkaPlayers.exe, which starts VODKA with other saves. Tequila has player profiles with their own saves: F1, Profile");
    }
    let _ = ACTIVE.set(list);
}

const VODKA_PLAYERS: &str = "VodkaPlayers.asi";
/// The memory its program shares with it. Without it the plugin says it is fine and registers nothing.
const VODKA_PLAYERS_SESSION: &str = "VODKAPLAYERS_SESSION_1_0";

fn vodka_players_idle(loaded: impl Fn(&str) -> bool, session: bool) -> bool {
    !session && loaded(VODKA_PLAYERS)
}

pub(crate) fn desktop_copy() -> bool {
    AUTO_COPY.get().is_some()
        || active().iter().any(|p| p.copy)
        || module_loaded("EnhancedGore.asi")
}

// Only ordinary game-content reads. Save data, binaries and archive internals never pass through here.
fn relative(name: &str) -> Option<PathBuf> {
    let s = name.replace('/', "\\").to_ascii_lowercase();
    let rest = s.strip_prefix("g:\\").or_else(|| s.strip_prefix("xg:\\"))?;
    if rest.split('\\').any(|p| !larp_modman::compat::safe_name(p)) {
        return None;
    }
    let path = Path::new(rest);
    match path.extension()?.to_str()? {
        "rpf" | "xml" | "meta" | "ymt" | "ytd" | "ydr" | "ydd" | "yft" | "ybn" | "ycd" | "ymap"
        | "ytyp" | "awc" | "dat" | "dds" | "gfx" | "png" | "json" => Some(path.to_owned()),
        _ => None,
    }
}
pub(crate) fn replacement(name: &str) -> Option<PathBuf> {
    if active().is_empty() {
        return None;
    }
    let rel = relative(name)?;
    for p in active() {
        let base = p.dir.join("files");
        let target = base.join(&rel);
        if !target.is_file() {
            continue;
        }
        let (Ok(parent), Ok(file)) = (base.canonicalize(), target.canonicalize()) else {
            continue;
        };
        if file.starts_with(&parent) {
            tracing::debug!("Mod profile {} supplies {name}", p.id);
            return Some(file);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vodka_players_without_its_program_is_told_of() {
        let there = |name: &str| name.eq_ignore_ascii_case("vodkaplayers.asi");
        assert!(vodka_players_idle(there, false));
        assert!(!vodka_players_idle(there, true));
        assert!(!vodka_players_idle(|_| false, false));
    }
    #[test]
    fn mod_content_only() {
        for n in ["g:/assets/car.ytd", "XG:\\data\\foo.meta"] {
            assert!(relative(n).is_some())
        }
        for n in [
            "d:/save.dat",
            "g:/../a.dat",
            "g:/test.dll",
            "g:/game.exe",
            "g:/x:y.dat",
            "xg:/b/../../c.rpf",
        ] {
            assert!(relative(n).is_none())
        }
    }
}
