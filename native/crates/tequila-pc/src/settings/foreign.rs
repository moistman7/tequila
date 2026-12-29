//! Lines that another program left in `settings.ini`: a player who comes from VODKA, or from a launcher like it, brings the file along. Two of those
//! keys say what an option of ours says; the others have nothing here that answers to them. Their lines stay as they are (the launcher takes them out
//! when a setting is reset), and that they do nothing is said once, not as a warning for each. `LARP_LEGACY_SETTINGS=0`: none counts as ours.

/// Keys that say what an option of ours says: theirs, ours, and our value for theirs switched on and off.
const SAME: &[(&str, &str, [&str; 2])] = &[("fullscreen", "display_mode", ["borderless", "windowed"]), ("no_vignette", "vignette", ["off", "on"])];

/// Keys that nothing here answers to.
const NOTHING: &[&str] = &[
    // The title's own rays without its filter: `beer_rr` is another way to it and costs more, so nobody gets that unasked.
    "raw_reflections",
    // The launcher has these, or `menu_style.ini`.
    "mfg_unlocker",
    "ds_triggers",
    "panel_position",
    "key_icons",
    "menu_background",
    "menu_color",
    "graphics",
    "fg_dilated",
    "fg_jittered",
];

/// All of a pad's options there begin so (`controller_speaker`, `controller_vibration_strength`, ...). Here the launcher and the F1 menu have them.
const PAD: &str = "controller_";

/// What a line of theirs is.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Line {
    /// It says this of an option of ours; that one's own line goes before it.
    Ours(&'static str, &'static str),
    Nothing,
}

/// None: nobody knows the key, or not the value.
pub(super) fn line(key: &str, value: &str) -> Option<Line> {
    if NOTHING.contains(&key) || key.starts_with(PAD) {
        return Some(Line::Nothing);
    }
    let &(_, ours, [on, off]) = SAME.iter().find(|(theirs, ..)| *theirs == key)?;
    match value.to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" => Some(Line::Ours(ours, on)),
        "0" | "off" | "false" | "no" => Some(Line::Ours(ours, off)),
        "" | "default" => Some(Line::Nothing),
        _ => None,
    }
}

/// Whether their keys may count as ours.
pub(super) fn count() -> bool {
    !std::env::var("LARP_LEGACY_SETTINGS").is_ok_and(|v| is_off(&v))
}

fn is_off(text: &str) -> bool {
    ["0", "off", "false", "no"].contains(&text.trim().to_ascii_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::super::{Opt, file::File, options_with};
    use super::*;
    use larp_game::settings::SETTINGS;
    use std::path::Path;

    fn picks(text: &str, legacy: bool) -> Vec<(&'static str, &'static str)> {
        let opts: Vec<Opt> = options_with(Path::new("settings.ini"), &File::parse(text), legacy);
        opts.iter().filter_map(|o| Some((o.def.key, o.def.choices[o.pick?].text))).collect()
    }

    #[test]
    fn fullscreen_and_no_vignette_count_as_ours() {
        for (text, ours) in [
            ("fullscreen = on", ("display_mode", "borderless")),
            ("fullscreen = 1", ("display_mode", "borderless")),
            ("fullscreen = False", ("display_mode", "windowed")),
            ("no_vignette = on ; mine", ("vignette", "off")),
            ("no_vignette = 0", ("vignette", "on")),
        ] {
            assert_eq!(picks(text, true), [ours], "{text}");
            assert_eq!(picks(text, false), [], "{text}: LARP_LEGACY_SETTINGS=0");
        }
        for text in ["fullscreen = default", "no_vignette =", "fullscreen = 1920x1080"] {
            assert_eq!(picks(text, true), [], "{text}");
        }
        // Of a key that stands there twice the last line counts, as with ours.
        assert_eq!(picks("fullscreen = off\nfullscreen = on", true), [("display_mode", "borderless")]);
    }

    #[test]
    fn our_own_line_goes_first_wherever_it_stands() {
        for text in ["fullscreen = on\ndisplay_mode = windowed", "display_mode = windowed\nfullscreen = on"] {
            assert_eq!(picks(text, true), [("display_mode", "windowed")]);
        }
        // `default` is what the menu writes for no choice.
        assert_eq!(picks("no_vignette = on\nvignette = default", true), []);
    }

    /// The keys that the log of a player from VODKA named; the values are examples.
    #[test]
    fn a_file_brought_along_changes_nothing_else_and_stays() {
        let text = "[picture]\nmfg_unlocker = on\ngraphics = high\npanel_position = top-left\nraw_reflections = on\nkey_icons = xbox\nds_triggers = on\n\
            fg_dilated = on\nfg_jittered = off\nmenu_background = 1\nmenu_color = #ff00ff\ncontroller_speaker = both\ncontroller_vibration_strength = 7\n\
            controller_remap_cross = circle\nhdr = off\n";
        let mut file = File::parse(text);
        for e in file.entries().filter(|e| e.key != "hdr") {
            assert_eq!(line(e.key, e.value), Some(Line::Nothing), "{}", e.key);
        }
        assert_eq!(picks(text, true), [("hdr", "off")]);
        assert_eq!(line("something_new", "7"), None);
        file.set("hdr", "on", "picture");
        assert_eq!(file.text(), text.replace("hdr = off", "hdr = on"));
    }

    #[test]
    fn no_key_or_value_is_taken_for_another() {
        for s in SETTINGS {
            assert_eq!(line(s.key, "on"), None, "{}", s.key);
        }
        for (theirs, ours, values) in SAME {
            let of = SETTINGS.iter().find(|s| s.key == *ours).unwrap();
            assert!(values.iter().all(|v| of.choices.iter().any(|c| c.text == *v)), "{theirs}");
        }
        for key in NOTHING.iter().chain(SAME.iter().map(|(theirs, ..)| theirs)) {
            assert!(!tequila_input::pad_bindings::is_key(key), "{key}");
        }
        assert!(["0", " OFF ", "no"].into_iter().all(is_off) && !["", "1", "on"].into_iter().any(is_off));
    }
}
