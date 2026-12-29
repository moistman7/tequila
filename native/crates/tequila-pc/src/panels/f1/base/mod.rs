//! What Darner's F1 menu asks of the program it is in, answered by this one.
//!
//! The pages of the menu are Darner's own sources, so that they look and work the same. They speak of Darner's parts by Darner's names. Here those
//! names lead to the parts of this program that do the same; where there is none yet, the answer is what is true without it, and [`ready`] has
//! the row say that it does nothing yet. As a part comes into this program, its stand-in here goes.
#![allow(dead_code, reason = "a stand-in has the whole of what it stands for, and rows that are not ready yet use none of it")]
pub(crate) mod at_once;
pub(crate) mod begin;
pub(crate) mod optimise;
pub(crate) mod ready;
pub(crate) mod rig;
pub(crate) use crate::player::{profiles, save_share};
pub(crate) use crate::trainer;

pub(crate) mod bindings;
pub(crate) mod folders;
pub(crate) mod live;
pub(crate) mod mouse;
pub(crate) mod ours;
pub(crate) mod settings;
pub(crate) mod supersample;

pub(crate) mod game {
    pub(crate) use super::settings;
}

pub(crate) mod core {
    pub(crate) use super::{folders, live, supersample};
    pub(crate) use larp_core::i18n;

    pub(crate) mod console {
        /// (No window of text belongs to this program, so there is nobody to ask there.)
        pub(crate) fn can_ask() -> bool {
            false
        }
    }
}

pub(crate) mod gpu {
    use std::sync::atomic::Ordering::*;

    pub(crate) fn build_name() -> &'static str {
        option_env!("TEQUILA_BUILD_ID").unwrap_or("dev")
    }

    /// The card traces no rays for this program, whatever the row says.
    pub(crate) fn ray_tracing_off() -> bool {
        !crate::render::card_traces()
    }

    /// The window covers its screen, or does not; what it does then.
    pub(crate) fn set_borderless(on: bool) -> bool {
        crate::system::window::covers(on);
        on
    }

    pub(crate) fn flush_frame_csv_on_exit() {}

    pub(crate) mod adapter {
        /// The graphics cards of this PC, by name.
        pub(crate) fn cards() -> &'static [String] {
            static CARDS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
            CARDS.get_or_init(crate::render::card_names)
        }

        pub(crate) fn active_name() -> Option<&'static str> {
            cards().first().map(String::as_str)
        }

        pub(crate) fn matches(name: &str, wanted: &str) -> bool {
            !wanted.trim().is_empty() && name.to_lowercase().contains(&wanted.trim().to_lowercase())
        }
    }

    pub(crate) mod dlss {
        const PRESET_M: u32 = 13;

        /// A preset of DLSS by letter or number; the text again if it is none.
        fn parse_preset(value: &str) -> Result<u32, &str> {
            match (value.trim(), value.trim().parse::<u32>()) {
                ("", _) => Ok(PRESET_M),
                (_, Ok(n @ 0..=15)) => Ok(n),
                (v, Ok(_)) => Err(v),
                (v, Err(_)) => match v.to_ascii_uppercase().as_bytes() {
                    [c @ b'A'..=b'O'] => Ok(u32::from(c - b'A') + 1),
                    _ => Err(v),
                },
            }
        }

        pub(crate) fn preset_label(value: &str) -> String {
            match parse_preset(value).unwrap_or(PRESET_M) {
                n @ 1..=15 => char::from(b'A' + (n - 1) as u8).to_string(),
                n => n.to_string(),
            }
        }

        pub(crate) fn rr_preset_of(value: Option<&str>) -> Result<u32, &str> {
            value.map(str::trim).filter(|v| !v.is_empty()).map_or(Ok(0), parse_preset)
        }

        pub(crate) use crate::render::neural;
    }

    pub(crate) mod slfg {
        pub(crate) fn live() -> bool {
            crate::render::streamline::active()
        }
    }

    pub(crate) mod mfg {
        pub(crate) fn external_loaded() -> bool {
            false
        }
    }

    pub(crate) mod sharpen {
        pub(crate) fn set_sharpener(_: &str) {}
    }

    pub(crate) mod mip_bias {
        pub(crate) fn set(_: &str) {}
    }

    pub(crate) mod planes {
        pub(crate) fn set_shadow_lift(_: &str) {}
    }

    pub(crate) mod pipeline {
        pub(crate) fn save_pipeline_cache() {}
    }

    pub(crate) mod overlay {
        use super::*;
        pub(crate) use crate::panels::f1::overlay::{dmenu, hide, menu_position, set_menu_position, show_painted};

        pub(crate) mod panels {
            /// Lines of the F3 panel. (It is another's, see `ready`.)
            pub(crate) fn set(_: &str, _: &str) -> bool {
                false
            }
        }

        pub(crate) mod display {
            #[derive(Clone, Copy, Debug, PartialEq)]
            pub(crate) struct Rates {
                /// The game's own frames a second.
                pub(crate) fps: f64,
                /// ... and with those that are generated.
                pub(crate) generated: Option<f64>,
            }

            pub(crate) fn rates() -> Option<Rates> {
                let times = crate::render::frames::last_minute();
                let mut second = 0.0;
                let recent = times.iter().rev().take_while(|&&t| {
                    let within = second < 1000.0;
                    second += t;
                    within
                });
                let n = recent.count();
                (n > 0 && second > 0.0).then(|| Rates { fps: 1000.0 * n as f64 / f64::from(second), generated: None })
            }

            pub(crate) fn set_advisor(_: bool) {}

            pub(crate) fn set_fps_line(_: bool) {}
        }

        /// The figures of how the game runs (F9).
        pub(crate) mod perf {
            use super::display::{Rates, rates};
            use super::*;

            #[derive(Clone, Copy, PartialEq, Eq, Debug)]
            pub(crate) enum Size {
                Off = 0,
                Small = 1,
                Medium = 2,
            }

            impl Size {
                pub(crate) fn of(n: u32) -> Size {
                    match n % 3 {
                        1 => Size::Small,
                        2 => Size::Medium,
                        _ => Size::Off,
                    }
                }
            }

            pub(crate) fn size() -> Size {
                Size::of(u32::from(crate::panels::FIGURES.load(Relaxed)))
            }

            pub(crate) fn set_size(to: Size) {
                crate::panels::FIGURES.store(to as u8, Relaxed);
                crate::panels::tell(crate::panels::Event::Changed);
            }

            /// The rates, how busy the card is (percent), and its memory: used, and what there is for the game.
            pub(crate) fn live() -> (Option<Rates>, Option<f64>, Option<(u64, u64)>) {
                let memory = crate::render::card_memory_used().map(|[used, all]| (used, all));
                (rates(), crate::render::card_busy().map(f64::from), memory)
            }
        }
    }

}

pub(crate) mod modules {
    pub(crate) mod gameinput {
        pub(crate) use super::super::{bindings, mouse};
        pub(crate) use tequila_input::{pads, strength, vibration};

        pub(crate) fn extra_pad_buttons() -> u32 {
            0
        }

        pub(crate) fn generic_held() -> Vec<u16> {
            pads::numbers_down().unwrap_or_default()
        }

        /// (Whether there is one is all that is asked.)
        pub(crate) fn generic_count() -> usize {
            pads::numbers_down().map_or(0, |_| 1)
        }

        pub(crate) fn generic_has_hat() -> bool {
            pads::has_hat()
        }

        pub(crate) fn generic_mapped() -> Option<String> {
            pads::button_map()
        }

        pub(crate) fn generic_text_of(numbers: &[u16; 20]) -> String {
            pads::button_map_of(numbers)
        }

        /// The game shows PlayStation's buttons.
        pub(crate) fn playstation_pad_present() -> bool {
            tequila_input::mnk::prompt_mode() == tequila_input::mnk::PromptMode::PlayStation
        }

        /// (Whether a DualSense is read, its triggers and its haptics are asked for once, as the game starts: these rows say "restart".)
        pub(crate) fn dualsense_settings_changed() -> bool {
            false
        }

        pub(crate) fn set_dualsense_lightbar(colour: Option<&str>) {
            tequila_input::set_lightbar(colour.unwrap_or("dynamic"));
        }

        pub(crate) fn set_dualsense_haptics(_: &str) -> bool {
            false
        }

        pub(crate) fn dualsense_haptics_live() -> bool {
            false
        }

        pub(crate) fn set_dualsense_haptics_gain_db(db: f32) {
            tequila_input::set_haptics_gain_db(db);
        }

        pub(crate) fn set_dualsense_trigger_intensity(word: &str) {
            tequila_input::set_trigger_strength(tequila_input::TriggerRow::Both, word);
        }

        pub(crate) fn set_dualsense_trigger_side_intensity(right: bool, word: &str) {
            use tequila_input::TriggerRow::{L2, R2};
            tequila_input::set_trigger_strength(if right { R2 } else { L2 }, word);
        }

        pub(crate) fn set_key_stick_menu(said: &str) {
            tequila_input::mnk::set_key_stick_menu(said);
        }

        pub(crate) fn shutdown() {}
    }

    pub(crate) mod ime {
        pub(crate) fn changed() {}
    }

    pub(crate) mod theme {
        pub(crate) fn reapply() {}
    }

    pub(crate) mod offline_store {
        pub(crate) fn details_input(_: u32, _: u32, _: &[u8]) -> bool {
            false
        }

        pub(crate) fn details_capturing() -> bool {
            false
        }
    }

    pub(crate) mod lifecycle {
        pub(crate) use crate::system::ending::waits_for_us as wait_for_us;

        pub(crate) fn end_for_restart() -> bool {
            crate::system::ending::end("the menu starts the game again");
            true
        }
    }
}

pub(crate) mod vehicle {
    pub(crate) fn keyboard_driving() -> bool {
        tequila_input::mnk::keyboard_driving_setting()
    }

    pub(crate) fn auto_center_hook_active() -> bool {
        tequila_input::auto_center_hook_active()
    }
}

pub(crate) mod console {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Console {
        SeriesS,
        SeriesX,
    }

    /// The console the game believes to be on.
    pub(crate) fn current() -> Console {
        let small = std::env::var("LARP_CONSOLE").is_ok_and(|which| which.trim().eq_ignore_ascii_case("series-s"));
        if small { Console::SeriesS } else { Console::SeriesX }
    }
}

pub(crate) mod firstperson {
    pub(crate) fn on() -> bool {
        crate::engine::first_person::on()
    }
}

pub(crate) mod achievements {
    pub(crate) fn enabled() -> bool {
        true
    }

    // (Darner's place for it; so far only `start` asks for it, by its own path.)
    #[allow(unused_imports)]
    pub(crate) use crate::achievements::pause;
}

pub(crate) mod awake {
    pub(crate) fn set_live() {}
}

/// The text the clipboard has, one line.
pub(crate) fn clipboard() -> Option<String> {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    const UNICODE_TEXT: u32 = 13;
    let mut text = String::new();
    // SAFETY: the clipboard is ours from its opening to its closing; the text there ends with a nought and is only read while it is locked.
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let data = GetClipboardData(UNICODE_TEXT);
        let at = if data.is_null() { std::ptr::null() } else { GlobalLock(data).cast::<u16>() };
        if !at.is_null() {
            let n = (0..4096).take_while(|&i| *at.add(i) != 0).count();
            text = String::from_utf16_lossy(std::slice::from_raw_parts(at, n));
            GlobalUnlock(data);
        }
        CloseClipboard();
    }
    text.lines().next().map(|line| line.trim().to_owned()).filter(|line| !line.is_empty())
}
