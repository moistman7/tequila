//! VISE and its ViceHook bridge reserve menu buttons in XInput. The other
//! paths into the game (SDL, keyboard bindings and GameInput) need the same
//! decision. Leave the host readings for the mod itself alone.

use super::Given;
use crate::keys::Keys;
use crate::pad::{A, B, DOWN, LEFT, RIGHT, UP};
use windows_sys::Win32::Foundation::FreeLibrary;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleExA, GetProcAddress};
use windows_sys::Win32::UI::Input::XboxController::{
    XINPUT_GAMEPAD_A, XINPUT_GAMEPAD_B, XINPUT_GAMEPAD_DPAD_DOWN, XINPUT_GAMEPAD_DPAD_LEFT,
    XINPUT_GAMEPAD_DPAD_RIGHT, XINPUT_GAMEPAD_DPAD_UP,
};

const DIRECTIONS: u32 = UP | DOWN | LEFT | RIGHT;
const DPAD: u16 = XINPUT_GAMEPAD_DPAD_UP
    | XINPUT_GAMEPAD_DPAD_DOWN
    | XINPUT_GAMEPAD_DPAD_LEFT
    | XINPUT_GAMEPAD_DPAD_RIGHT;

fn navigation(mask: u16) -> u32 {
    // holdGamePad can reserve a single gameplay button outside menus.
    if mask & DPAD != DPAD {
        return 0;
    }
    let mut buttons = DIRECTIONS;
    if mask & XINPUT_GAMEPAD_A != 0 {
        buttons |= A;
    }
    if mask & XINPUT_GAMEPAD_B != 0 {
        buttons |= B;
    }
    buttons
}

pub(super) fn requested() -> u32 {
    let mut module = std::ptr::null_mut();
    // SAFETY: take a reference to the already loaded proxy for both calls.
    // VISE exports these as uint32_t __cdecl (void). Never load a proxy or
    // retain pointers across unloads. Stock XInput has neither export.
    unsafe {
        if GetModuleHandleExA(0, c"xinput1_4.dll".as_ptr().cast(), &mut module) == 0 {
            return 0;
        }
        let read = |name: &std::ffi::CStr| {
            let Some(proc) = GetProcAddress(module, name.as_ptr().cast()) else {
                return 0;
            };
            let mask: unsafe extern "C" fn() -> u32 = std::mem::transmute(proc);
            navigation(mask() as u16)
        };
        let buttons =
            read(c"vise_xinput_get_suppress_mask") | read(c"vise_xinput_get_compat_suppress_mask");
        FreeLibrary(module);
        buttons
    }
}

#[derive(Default)]
pub(super) struct MenuNav {
    active: u32,
    keys: Keys,
    held: Keys,
    pad: u32,
    typed: u32,
}

impl MenuNav {
    pub(super) fn begin(&mut self, buttons: u32, down: Keys) -> Keys {
        if self.active != buttons {
            tracing::info!(buttons, "input: mod menu navigation");
            self.active = buttons;
        }
        self.keys = self.held.and(down);
        if buttons & DIRECTIONS != 0 {
            for vk in 0x25..=0x28 {
                self.keys.insert(vk);
            }
        }
        if buttons & A != 0 {
            self.keys.insert(0x0d);
        }
        if buttons & B != 0 {
            self.keys.insert(0x08);
        }
        self.held = self.keys.and(down);
        self.keys
    }

    pub(super) fn filter(&mut self, given: &mut Given) {
        // Keep held navigation out until release, even when it closed the menu.
        // Leave alternate bindings like Shift -> A alone on the keyboard.
        self.pad = (self.pad | self.active) & given.pad.buttons;
        self.typed = (self.typed | (self.active & DIRECTIONS)) & given.typed.buttons;
        given.pad.buttons &= !self.pad;
        given.typed.buttons &= !self.typed;
        given.keyboard = given.keyboard.without(self.keys);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pad::{PadState, X, Y};

    fn frame(nav: &mut MenuNav, mask: u16, keys: Keys, pad: PadState, typed: PadState) -> Given {
        nav.begin(navigation(mask), keys);
        let mut given = Given {
            keyboard: keys,
            pad,
            typed,
        };
        nav.filter(&mut given);
        given
    }

    #[test]
    fn menu_driving_preserves_axes_triggers_wasd_and_unclaimed_buttons() {
        let driving = PadState {
            buttons: X | Y,
            left_x: -0.5,
            left_y: 1.0,
            right_x: 0.25,
            right_y: -0.25,
            left_trigger: 0.4,
            right_trigger: 0.8,
        };
        let mapped = PadState {
            buttons: A,
            ..driving
        };
        let wasd: Keys = b"WASD".iter().copied().collect();
        let keys = wasd.or([0x25, 0x26, 0x27, 0x28, 0x0d, 0x08].into_iter().collect());
        for mask in [0x300f, 0x700f, 0xffff] {
            let pad = PadState {
                buttons: X | Y | DIRECTIONS | A | B,
                ..driving
            };
            let typed = PadState {
                buttons: A | DIRECTIONS,
                ..mapped
            };
            let got = frame(&mut MenuNav::default(), mask, keys, pad, typed);
            assert_eq!(
                got,
                Given {
                    keyboard: wasd,
                    pad: driving,
                    typed: mapped
                }
            );
        }
    }

    #[test]
    fn menu_release_does_not_open_phone_or_eat_a_new_press() {
        let mut nav = MenuNav::default();
        let up = PadState {
            buttons: UP,
            ..PadState::REST
        };
        let keys: Keys = [0x26].into_iter().collect();
        let idle = Given {
            keyboard: Keys::default(),
            pad: PadState::REST,
            typed: PadState::REST,
        };
        for mask in [0x300f, 0, 0] {
            assert_eq!(frame(&mut nav, mask, keys, up, up), idle);
        }
        let left = PadState {
            buttons: LEFT,
            ..PadState::REST
        };
        let arrow = [0x25].into_iter().collect();
        assert_eq!(
            frame(&mut nav, 0, arrow, left, left),
            Given {
                keyboard: arrow,
                pad: left,
                typed: left
            }
        );
        assert_eq!(
            frame(&mut nav, 0, keys, up, up),
            Given {
                keyboard: keys,
                pad: up,
                typed: up
            }
        );
    }

    #[test]
    fn menu_requires_navigation_not_a_single_button_hold() {
        for mask in [0, 1, 0x3000, 0x1004] {
            assert_eq!(navigation(mask), 0);
        }
        assert_eq!(navigation(0xf), DIRECTIONS);
        assert_eq!(navigation(0x300f), DIRECTIONS | A | B);
    }
}
