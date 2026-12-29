//! The settings menu over the game: toggled with F10, driven by a pad's
//! d-pad or left stick, A and B and the shoulders, or by the keyboard's
//! arrows, Enter, Escape, Tab and the page keys (`crate::panels::f1::base::modules::gameinput`
//! gives the buttons held at each of its polls). While it is open, and
//! until everything is let go after it closes, the title is given no pad
//! or keyboard input. Drawn by `crate::panels::f1::base::gpu::overlay`.

use std::time::{Duration, Instant};

use crate::panels::f1::base::game::settings::Target;
use crate::panels::f1::base::gpu::overlay;

use crate::panels::f1::base::modules::gameinput::mouse;

use super::{Pick, State, share, state};

/// The menu's actions, as bits of what is held.
pub const UP: u32 = 1;
pub const DOWN: u32 = 2;
pub const LEFT: u32 = 4;
pub const RIGHT: u32 = 8;
pub const CONFIRM: u32 = 0x10;
pub const BACK: u32 = 0x20;
pub const PREV_PAGE: u32 = 0x40;
pub const NEXT_PAGE: u32 = 0x80;
pub const TOGGLE: u32 = 0x100;
/// Not the menu's: F7 switches the `first_person` option, menu open or not.
pub const FIRST_PERSON: u32 = 0x200;
/// The row picked back to its default (X on a pad, Space).
pub const RESET: u32 = 0x400;
/// Every option of the tab back to its default, asked first (Y on a pad, F).
pub const RESET_ALL: u32 = 0x800;

/// Whether the last press came from a pad (the new look shows its buttons).
pub fn from_pad(pad: bool) {
    if let Some(s) = state().as_mut() {
        s.menu.look.pad = pad;
    }
}

const DIRECTIONS: u32 = UP | DOWN | LEFT | RIGHT;
/// A direction held repeats after this, then this often.
const REPEAT_AFTER: Duration = Duration::from_millis(350);
const REPEAT_EVERY: Duration = Duration::from_millis(90);
/// Upper bound on post-close / post-rebind input swallowing: long enough for
/// a slow controller close chord (e.g. holding View+Menu for ~1 s so View does
/// not leak into the title and open the map), yet short enough that a genuinely
/// stuck key or button cannot permanently lock out input devices (#1254).
pub(crate) const SWALLOW_MAX: Duration = Duration::from_secs(2);

/// Tracks every digital input held when closing the F10 menu (or finishing a
/// key rebind) so held keys/buttons are swallowed until released or
/// [`SWALLOW_MAX`] elapses. Analog stick/trigger drift or unrelated inputs
/// pressed after close cannot hold input blocked (#1254).
#[derive(Clone, Debug)]
pub(crate) struct Swallow {
    actions: u32,
    pad_buttons: u32,
    vks: Vec<u8>,
    deadline: Instant,
}

impl Swallow {
    pub(crate) fn start(actions: u32, pad_buttons: u32, raw_vks: &[u8], now: Instant) -> Self {
        Self {
            actions,
            pad_buttons,
            vks: raw_vks.to_vec(),
            deadline: now + SWALLOW_MAX,
        }
    }

    fn any_held(&self, held: u32, pad_buttons: u32, raw_vks: &[u8]) -> bool {
        (held & self.actions) != 0
            || (pad_buttons & self.pad_buttons) != 0
            || self.vks.iter().any(|vk| raw_vks.contains(vk))
    }

    pub(crate) fn active(&self, held: u32, pad_buttons: u32, raw_vks: &[u8], now: Instant) -> bool {
        if now >= self.deadline {
            return false;
        }
        self.any_held(held, pad_buttons, raw_vks)
    }
}






#[derive(Clone, Copy, Debug)]
struct Rebind {
    control_idx: usize,
    /// Wait for the Enter/A press that started rebinding to be released first.
    wait_release: bool,
    /// Add the key to the row's keys (Right) instead of replacing its first (Enter).
    add: bool,
}

#[derive(Default)]
pub(super) struct Menu {
    open: bool,
    /// While a value is being chosen: its index in the option's picks
    /// (0 the default on settings pages).
    edit: Option<usize>,
    /// While waiting for the user to press a key to rebind.
    rebind: Option<Rebind>,
    /// Ignore navigation keys until the bound key is released after a rebind finishes.
    rebind_swallow: Option<Swallow>,
    /// After the import's file dialog closed: `(started, until)` — the menu and
    /// title get no input until every key has been up for `DIALOG_RELEASE`,
    /// bounded by `started + SWALLOW_MAX` so a stuck key cannot wedge input.
    dialog_release: Option<(Instant, Instant)>,
    /// What was held at the last poll.
    held: u32,
    /// Digital gamepad button bitmask from the current poll (for targeted close swallow).
    last_pad_buttons: u32,
    /// View pressed alone in the open menu, not yet let go: a tap of it
    /// opens Tools (as T does) when it is let go with no other button.
    view_tap: bool,
    /// The saved menu position and Expert mode have been read (`menu_position`,
    /// `expert_mode`).
    position_read: bool,
    /// Raw keyboard virtual keys from the current poll (for targeted close swallow).
    last_vks: Vec<u8>,
    /// The direction repeating and when it repeats next.
    repeat: Option<(u32, Instant)>,
    /// How many times the held direction has repeated (a long hold steps further).
    repeats: u32,
    /// Closed, and the title ignores everything held at close until released (bounded by `SWALLOW_MAX`).
    swallow: Option<Swallow>,
    /// A line for the next panel (a confirmation or refused change).
    pub(super) note: Option<String>,
    /// The menu's own file (style, console, see-through and the start
    /// options), as key and value; `None` until read.
    pub(super) values: Option<std::collections::BTreeMap<String, String>>,
    /// Where the cursor is in the new look.
    pub(super) look: super::look::Place,
}

/// The menu's own file as it stands: read once, then as changed.
pub(super) fn values(s: &State) -> std::collections::BTreeMap<String, String> {
    s.menu.values.clone().unwrap_or_else(|| super::menu_values(&s.path))
}

/// A value of the menu's own file.
pub(super) fn value(s: &State, key: &str) -> Option<String> {
    match &s.menu.values {
        Some(v) => v.get(key).cloned(),
        None => super::menu_values(&s.path).remove(key),
    }
}

/// A value of the menu's own file set (`None`: taken out) and the file written.
pub(super) fn set_value(s: &mut State, key: &str, to: Option<&str>) {
    let mut v = values(s);
    match to {
        Some(to) => v.insert(key.to_owned(), to.to_owned()),
        None => v.remove(key),
    };
    let text: String = v.iter().map(|(k, x)| format!("{k} = {x}\n")).collect();
    s.menu.values = Some(v);
    if let Err(e) = super::save(&super::menu_path(&s.path), &text) {
        tracing::info!("settings       menu: menu file not written ({e})");
    }
}

/// The console chosen for the next start (true: Series S).
pub(super) fn series_s(s: &State) -> bool {
    match value(s, "console").as_deref() {
        Some("series-s") => true,
        Some("series-x") => false,
        _ => crate::panels::f1::base::console::current() == crate::panels::f1::base::console::Console::SeriesS,
    }
}

/// Whether the command line fixed the console.
pub(super) fn console_fixed() -> bool {
    super::CONSOLE_FROM_COMMAND_LINE.load(std::sync::atomic::Ordering::Relaxed)
}

/// The see-through choices of the new look's background, in percent.
pub(super) const SEES: [u8; 9] = [0, 10, 20, 30, 40, 50, 60, 70, 80];
/// Darner's: a fifth of the game shows through.
pub(super) const SEE_DEFAULT: u8 = 20;

/// How much of the game shows through the new look, in percent.
pub(super) fn see(s: &State) -> u8 {
    value(s, "see").and_then(|v| v.parse().ok()).filter(|v| SEES.contains(v)).unwrap_or(SEE_DEFAULT)
}

/// The see-through set to `to` and kept in the menu's file.
pub(super) fn set_see(s: &mut State, to: u8) {
    set_value(s, "see", Some(&to.to_string()));
}

/// The other console for the next start.
pub(super) fn switch_console(s: &mut State) {
    let to = !series_s(s);
    set_value(s, "console", Some(if to { "series-s" } else { "series-x" }));
    tracing::info!("settings       menu: console at the next start -> {}", if to { "Series S" } else { "Series X" });
}




/// Where `pick` stands in an option's picks: the default first.
pub(super) fn index(pick: Pick) -> usize {
    pick.map_or(0, |i| i + 1)
}

pub(super) fn pick(index: usize) -> Pick {
    index.checked_sub(1)
}

/// Starts listening for the key or mouse button to put on the control
/// `control_idx` (of `mouse::CONTROLS`), as Enter on its row in the classic
/// Controls tab does: the new look's KEY BINDINGS rows (Darner's).
pub(super) fn start_rebind(s: &mut State, control_idx: usize, add: bool) {
    mouse::set_capturing_rebind(true);
    s.menu.rebind = Some(Rebind { control_idx, wait_release: true, add });
}

/// The control whose key is being listened for, if one is.
pub(super) fn rebinding(s: &State) -> Option<usize> {
    s.menu.rebind.map(|rb| rb.control_idx)
}

/// Whether the menu is shown (the map's mouse stays out of the way while it is).
// (Darner's map asks it; here everybody asks `crate::panels::open`.)
#[allow(dead_code)]
pub fn is_open() -> bool {
    super::menu_open() || crate::panels::f1::base::modules::offline_store::details_capturing()
}


/// How long every key must be up after the import's file dialog closed.
const DIALOG_RELEASE: Duration = Duration::from_millis(300);

/// One poll while the menu waits for the keys to come up after the file
/// dialog: the deadline to keep waiting for, or `None` when it is over. A key
/// down (the dialog's Enter, Esc, a click) puts the deadline off again.
fn release_step(until: Instant, now: Instant, anything: bool) -> Option<Instant> {
    if anything {
        Some(now + DIALOG_RELEASE)
    } else if now >= until {
        None
    } else {
        Some(until)
    }
}

/// Bounded variant of [`release_step`]: caps the post-dialog wait at
/// `started + SWALLOW_MAX` so a stuck key cannot wedge input indefinitely.
fn release_step_bounded(started: Instant, until: Instant, now: Instant, anything: bool) -> Option<Instant> {
    let cap = started + SWALLOW_MAX;
    if now >= cap {
        return None;
    }
    release_step(until.min(cap), now, anything).map(|next| next.min(cap))
}

/// Advances the post-close swallow state when the menu is closed.
/// Returns `(block_title, expired_while_held)` and clears `swallow` once
/// released or past [`SWALLOW_MAX`].
fn post_close_step(
    swallow: &mut Option<Swallow>,
    held: u32,
    pad_buttons: u32,
    raw_vks: &[u8],
    now: Instant,
) -> (bool, bool) {
    let Some(sw) = swallow.as_ref() else {
        return (false, false);
    };
    if sw.active(held, pad_buttons, raw_vks, now) {
        return (true, false);
    }
    let expired_while_held = sw.any_held(held, pad_buttons, raw_vks);
    *swallow = None;
    (false, expired_while_held)
}

/// `menu_position` in settings: `x,y`, percent of the free space across and down.
fn parse_position(v: &str) -> Option<(u8, u8)> {
    let (x, y) = v.split_once(',')?;
    Some((x.trim().parse::<u8>().ok()?.min(100), y.trim().parse::<u8>().ok()?.min(100)))
}

/// How far one press moves the window, in percent of the free space.
const MOVE_STEP: i16 = 5;

/// The step `(across, down)` this poll's presses ask for, or the middle (`None` inside):
/// Ctrl + an arrow or Ctrl + Home on the keyboard, View + the d-pad on a pad.
fn position_step(keys: &[u8], fresh: &[u8], pad: u32, before_pad: u32) -> Option<Option<(i16, i16)>> {
    let ctrl = keys.iter().any(|k| matches!(k, 0x11 | 0xA2 | 0xA3));
    if ctrl && fresh.contains(&0x24) {
        return Some(None);
    }
    let mut step = (0i16, 0i16);
    if ctrl {
        for (vk, d) in [(0x25u8, (-1, 0)), (0x27, (1, 0)), (0x26, (0, -1)), (0x28, (0, 1))] {
            if fresh.contains(&vk) {
                step = (step.0 + d.0, step.1 + d.1);
            }
        }
    }
    if pad & PAD_VIEW != 0 {
        let pressed = pad & !before_pad;
        for (bit, d) in [(0x100u32, (-1, 0)), (0x200, (1, 0)), (0x40, (0, -1)), (0x80, (0, 1))] {
            if pressed & bit != 0 {
                step = (step.0 + d.0, step.1 + d.1);
            }
        }
    }
    (step != (0, 0)).then_some(Some(step))
}

/// Moves the F1 window for this poll's presses and keeps its place; true when it moved.
fn move_menu(s: &mut State, keys: &[u8], fresh: &[u8], pad: u32, before_pad: u32) -> bool {
    let held_ctrl_arrow = keys.iter().any(|k| matches!(k, 0x11 | 0xA2 | 0xA3)) && keys.iter().any(|k| matches!(k, 0x24..=0x28));
    let Some(step) = position_step(keys, fresh, pad, before_pad) else {
        // Ctrl + an arrow held on: no list movement either.
        return held_ctrl_arrow || (pad & PAD_VIEW != 0 && pad & 0x3c0 != 0);
    };
    let (x, y) = match step {
        None => (50, 50),
        Some((dx, dy)) => {
            let (x, y) = crate::panels::f1::base::gpu::overlay::menu_position();
            let at = |v: u8, d: i16| (i16::from(v) + d * MOVE_STEP).clamp(0, 100) as u8;
            (at(x, dx), at(y, dy))
        }
    };
    crate::panels::f1::base::gpu::overlay::set_menu_position(x, y);
    set_value(s, "menu_position", Some(&format!("{x},{y}")));
    s.menu.note = Some(if (x, y) == (50, 50) {
        "Menu in the middle. Ctrl + arrows (pad: View + d-pad) move it.".to_owned()
    } else {
        format!("Menu moved ({x}% across, {y}% down). Ctrl + Home puts it back in the middle.")
    });
    true
}

/// Pad bits (`modules::gameinput`): View, and every other button (the PlayStation pad's
/// Create counts as View there).
const PAD_VIEW: u32 = 0x2 | 0x4000_0000;
/// The left and right stick clicks (GameInput's gamepad buttons).
const PAD_L3: u32 = 0x1000;
const PAD_R3: u32 = 0x2000;
const PAD_OTHERS: u32 = 0x3fff & !0x2;

/// Rows stepped per repeat of a held up or down: one at first, then three, then six.
fn hold_steps(repeats: u32) -> u32 {
    match repeats {
        0..=8 => 1,
        9..=20 => 3,
        _ => 6,
    }
}

/// A tap of View alone in the open menu: true on the poll it is let go, when nothing else
/// was pressed with it (View + Menu closes the menu; LB + RB + View too).
fn view_tap(armed: &mut bool, before: u32, now: u32, open: bool) -> bool {
    let view = now & PAD_VIEW != 0;
    let was = before & PAD_VIEW != 0;
    if !open || now & PAD_OTHERS != 0 {
        *armed = false;
        return false;
    }
    if view && !was && before & PAD_OTHERS == 0 {
        *armed = true;
        return false;
    }
    if !view && was && *armed {
        *armed = false;
        return true;
    }
    false
}

/// The menu's share of a poll of the input: `held` menu actions, `pad_buttons`
/// (OR of digital button bitmasks across connected pads, excluding analog
/// stick/trigger drift), and `raw_vks` (currently held keyboard virtual keys).
/// Returns true if the title is to get no input from this poll.
pub fn input_with_state(held: u32, pad_buttons: u32, raw_vks: &[u8]) -> bool {
    // Keep the settings menu's edge state current while Store details own the poll,
    // including the closing press, without routing input into the title.
    let details_blocked = crate::panels::f1::base::modules::offline_store::details_input(held, pad_buttons, raw_vks);
    let mut guard = state();
    if details_blocked {
        if let Some(s) = guard.as_mut() {
            s.menu.held = held;
        }
        mouse::clear_menu_clicks();
        return true;
    }
    let Some(s) = guard.as_mut() else {
        return false;
    };
    let now = Instant::now();
    let before_pad = s.menu.last_pad_buttons;
    let view_tapped = view_tap(&mut s.menu.view_tap, before_pad, pad_buttons, s.menu.open);
    if !s.menu.position_read {
        s.menu.position_read = true;
        if let Some((x, y)) = value(s, "menu_position").as_deref().and_then(parse_position) {
            crate::panels::f1::base::gpu::overlay::set_menu_position(x, y);
        }
        // Expert mode stays as it was left, across restarts.
        if value(s, "expert_mode").is_some_and(|v| v.trim() == "1") {
            s.menu.look.expert = true;
        }
    }
    s.menu.last_pad_buttons = pad_buttons;
    let last_vks = std::mem::replace(&mut s.menu.last_vks, raw_vks.to_vec());
    // F1's benchmark run (`super::bench_run`): its steps, and F1 or Esc cancels it.
    let fresh_keys: Vec<u8> = raw_vks.iter().copied().filter(|vk| !last_vks.contains(vk)).collect();
    if super::bench_run::tick(s, &fresh_keys, held & !s.menu.held) {
        s.menu.held = held;
        mouse::clear_menu_clicks();
        return true;
    }
    // The settings import's file dialog ran on a thread of its own: take its
    // result, and give the title and the menu nothing while it is open.
    // Each return below that gives the menu nothing also drops the clicks
    // queued for it: kept, they would fire on their own once input is back.
    if let Some(result) = share::take_picked() {
        let note = share::finish_pick(s, result);
        s.menu.note = Some(note);
        s.menu.held = held;
        s.menu.dialog_release = Some((now, now + DIALOG_RELEASE));
        if s.menu.open {
            show(s);
        }
        mouse::clear_menu_clicks();
        return true;
    }
    if share::picking() {
        s.menu.held = held;
        mouse::clear_menu_clicks();
        return true;
    }
    if let Some((started, until)) = s.menu.dialog_release {
        let dialog_held = held != 0 || pad_buttons != 0 || !raw_vks.is_empty();
        s.menu.dialog_release = release_step_bounded(started, until, now, dialog_held).map(|next| (started, next));
        // The wait can end by the cap with a key still down: remember it as
        // held, so the next poll does not take it for a fresh press.
        s.menu.held = held;
        mouse::clear_menu_clicks();
        return true;
    }
    // While listening for a keybind press, capture the next keyboard key.
    if s.menu.open
        && let Some(mut rb) = s.menu.rebind
    {
        let mouse_down = super::look::rebind_mouse_down();
        if rb.wait_release {
            let _ = mouse::take_rebind_mouse_vk();
            if (held & (CONFIRM | RIGHT)) == 0 && raw_vks.is_empty() && !mouse_down {
                rb.wait_release = false;
                s.menu.rebind = Some(rb);
            }
            s.menu.held = held;
            mouse::clear_menu_clicks();
            return true;
        }
        // Prefer a side/middle mouse button click or non-modifier keyboard key
        // if multiple keys are held at once, while still allowing standalone
        // Shift / Ctrl / Alt bindings.
        let is_modifier = |vk: u8| matches!(vk, 0x10..=0x12 | 0xA0..=0xA5);
        let key_vk = mouse::take_rebind_mouse_vk()
            .or_else(|| {
                raw_vks
                    .iter()
                    .copied()
                    .find(|&vk| vk != 0x79 && !is_modifier(vk))
            })
            .or_else(|| raw_vks.iter().copied().find(|&vk| vk != 0x79));
        if let Some(vk) = key_vk {
            s.menu.rebind = None;
            mouse::set_capturing_rebind(false);
            s.menu.rebind_swallow = Some(Swallow::start(held, pad_buttons, raw_vks, now));
            s.menu.held = held;
            let meta = mouse::CONTROLS[rb.control_idx.min(mouse::CONTROLS.len() - 1)];
            // Esc cancels, except on the Menu and Pause rows, where it is the key asked for.
            if vk == 0x1B && !matches!(meta.key, "menu" | "pause") {
                s.menu.note = Some("Rebind cancelled.".to_owned());
            } else if vk == 0x2E {
                match mouse::clear_control(meta.key) {
                    Ok(path) => {
                        s.menu.note = Some(format!(
                            "Cleared {} (saved to {}).",
                            meta.label,
                            path.file_name().unwrap_or_default().to_string_lossy()
                        ));
                    }
                    Err(e) => {
                        s.menu.note = Some(format!("Cleared {} (save failed: {e}).", meta.label));
                    }
                }
            } else {
                let bound = if rb.add { mouse::add_control_key(meta.key, vk) } else { mouse::rebind_control(meta.key, vk) };
                let shared = mouse::rows_sharing_key(meta.key, vk);
                let also = if shared.is_empty() { String::new() } else { format!(" Also on: {}.", shared.join(", ")) };
                match bound {
                    Ok((name, path)) => {
                        tracing::info!(
                            "controls       rebound {} -> {} (written to {})",
                            meta.key,
                            name,
                            path.display()
                        );
                        s.menu.note = Some(format!(
                            "Bound {} -> {name} (saved to {}).{also}",
                            meta.label,
                            path.file_name().unwrap_or_default().to_string_lossy()
                        ));
                    }
                    Err(e) => {
                        s.menu.note = Some(format!(
                            "Bound {} live, but could not save controls.ini ({e}).",
                            meta.label
                        ));
                    }
                }
            }
            show(s);
        }
        mouse::clear_menu_clicks();
        return true;
    }

    // F1 asks for a generic pad's buttons one by one (MAP CONTROLLER BUTTONS).
    if s.menu.open
        && let Some(redraw) = super::look::map_poll(s, raw_vks, now)
    {
        if redraw {
            if !super::look::mapping_now(s) {
                // The key that ended it does not also act in the menu.
                s.menu.rebind_swallow = Some(Swallow::start(held, pad_buttons, raw_vks, now));
            }
            show(s);
        }
        s.menu.held = held;
        mouse::clear_menu_clicks();
        return true;
    }

    // F1 waits for a pad button to find its controller binding's row.
    if s.menu.open
        && let Some(done) = super::look::find_poll(s, held, raw_vks, now)
    {
        if done {
            // The button that found the row does not also act in the menu.
            s.menu.rebind_swallow = Some(Swallow::start(held, pad_buttons, raw_vks, now));
            show(s);
        }
        s.menu.held = held;
        mouse::clear_menu_clicks();
        return true;
    }

    // The Trainer tab's Set hotkey waits for a combination (pad or keys).
    if s.menu.open
        && let Some(redraw) = super::look::capture_poll(s, held, raw_vks, now)
    {
        if redraw {
            // The press it read does not also act in the menu.
            s.menu.rebind_swallow = Some(Swallow::start(held, pad_buttons, raw_vks, now));
            show(s);
        }
        s.menu.held = held;
        mouse::clear_menu_clicks();
        return true;
    }

    if s.menu.open
        && let Some(ref sw) = s.menu.rebind_swallow
    {
        if !sw.active(held, pad_buttons, raw_vks, now) {
            s.menu.rebind_swallow = None;
            s.menu.held = held;
        } else {
            s.menu.held = held;
            mouse::clear_menu_clicks();
            return true;
        }
    }

    // The new look's search box: the keys pressed this poll type in it, and while it is
    // open the letters' own actions (Q/E tabs, Space and F defaults, Esc) are not taken.
    // The keys held are kept unmasked, so a key still down as the box closes is no press.
    let mut typing = false;
    if s.menu.open {
        let mut fresh: Vec<u8> = raw_vks.iter().copied().filter(|vk| !last_vks.contains(vk)).collect();
        // Ctrl + arrows (pad: View + d-pad) move the window, Ctrl + Home puts it back
        // in the middle; the menu takes nothing else from those presses.
        if move_menu(s, raw_vks, &fresh, pad_buttons, before_pad) {
            s.menu.held = held;
            show(s);
            return true;
        }
        // A View tap on a pad flips Expert mode (a pad player's one-press way to it;
        // anth_iv, 12-17); on the tools page it goes back, as T does.
        if view_tapped {
            if super::look::studio::active(s) {
                if !fresh.contains(&0x54) {
                    fresh.push(0x54);
                }
            } else {
                super::look::toggle_expert(s);
                s.menu.held = held;
                show(s);
                return true;
            }
        }
        // A pad's stick clicks are the tools' hold keys: L3 is V (the live scene full
        // screen), R3 is B (compare with the last edit) (anth_iv, 12-17).
        let mut keys = raw_vks.to_vec();
        for (bit, vk) in [(PAD_L3, 0x56u8), (PAD_R3, 0x42u8)] {
            if pad_buttons & bit != 0 && !keys.contains(&vk) {
                keys.push(vk);
                if before_pad & bit == 0 && !fresh.contains(&vk) {
                    fresh.push(vk);
                }
            }
        }
        if super::look::studio::shortcuts(s,&keys,&fresh){
            s.menu.held=held;
            return true
        }
        typing = super::look::searching(s);
        if !super::look::studio::active(s) && super::look::search_input(s, &fresh) {
            show(s);
        }
        typing |= super::look::searching(s);
        // H on a trainer option's row: Set hotkey.
        if !typing && !super::look::studio::active(s) && super::look::hotkey_key(s, &fresh) {
            s.menu.held = held;
            show(s);
            return true;
        }
    }
    let mask = if typing { !(PREV_PAGE | NEXT_PAGE | RESET | RESET_ALL | BACK) } else { !0 };
    let pressed = held & mask & !s.menu.held;
    s.menu.held = held;
    // The live card beside the values (fps, the card's memory) is read again every second.
    if s.menu.open && s.menu.look.live_at.is_none_or(|at| now.duration_since(at) >= Duration::from_secs(1)) {
        super::look::studio::tick(s);
        s.menu.look.live_at = Some(now);
        show(s);
    }
    if pressed & FIRST_PERSON != 0
        && let Some(o) = s.opts.iter().position(|o| o.def.target == Target::FirstPerson)
    {
        // Its choices are off, on.
        change(s, o, Some(usize::from(!crate::panels::f1::base::firstperson::on())));
        if s.menu.open {
            show(s);
        }
    }
    if pressed & TOGGLE != 0 {
        if s.menu.open {
            close(s);
        } else {
            if s.menu.values.is_none(){ s.menu.values=Some(super::menu_values(&s.path)); }
            super::look::studio::opened(s);
            s.menu.open = true;
            super::set_menu_open(true);
            s.menu.swallow = None;
            show(s);
        }
        return true;
    }
    if !s.menu.open {
        let snapshot = s.menu.swallow.as_ref().map(|sw| (sw.actions, sw.pad_buttons));
        let (block, expired_while_held) = post_close_step(&mut s.menu.swallow, held, pad_buttons, raw_vks, now);
        if expired_while_held && let Some((actions, sw_pad)) = snapshot {
            tracing::warn!(
                actions = held & actions,
                pad_buttons = pad_buttons & sw_pad,
                "settings menu: post-close input swallow expired after {} ms with closing input still held",
                SWALLOW_MAX.as_millis()
            );
        }
        return block;
    }
    let mut act = pressed;
    match s.menu.repeat {
        _ if pressed & DIRECTIONS != 0 => {
            let d = pressed & DIRECTIONS;
            s.menu.repeat = Some((d & d.wrapping_neg(), now + REPEAT_AFTER));
            s.menu.repeats = 0;
        }
        Some((d, _)) if held & d == 0 => s.menu.repeat = None,
        Some((d, at)) if now >= at => {
            act |= d;
            s.menu.repeat = Some((d, now + REPEAT_EVERY));
            s.menu.repeats = s.menu.repeats.saturating_add(1);
        }
        _ => {}
    }
    if act != 0 {
        // Up or down held long steps several rows a repeat, so a long list is crossed
        // in a few seconds whatever the frame rate (anth_iv, 12-17).
        let steps = if act & (UP | DOWN) != 0 && act & !(UP | DOWN) == 0 { hold_steps(s.menu.repeats) } else { 1 };
        for _ in 1..steps {
            act_on(s, act);
        }
        act_on(s, act);
        if act&(UP|DOWN|NEXT_PAGE|PREV_PAGE)!=0 {super::look::studio::animate(s,true);}
        super::look::studio::remember(s);
        if s.menu.open {
            show(s);
        }
    }
    // The mouse on Darner's menu (the new look): clicks and the wheel.
    if s.menu.open && super::look::mouse(s) {
        super::look::studio::animate(s,true);
        super::look::studio::remember(s);
        if s.menu.open {show(s);}
    } else if s.menu.open && super::look::studio::animate(s,false) {show(s);}
    true
}

/// Opens the menu as F1 does (the benchmark's results screen opens it when the player's
/// profile is back).
pub(super) fn open_now(s: &mut State) {
    if s.menu.open {
        return;
    }
    if s.menu.values.is_none() {
        s.menu.values = Some(super::menu_values(&s.path));
    }
    super::look::studio::opened(s);
    s.menu.open = true;
    super::set_menu_open(true);
    s.menu.swallow = None;
}

pub(super) fn close(s: &mut State) {
    s.menu.open = false;
    s.menu.look.shortcut = None;
    s.menu.look.choosing = None;
    s.menu.look.editing = false;
    super::look::stop_finding(s);
    // A bar menu left open would open again with the settings.
    s.menu.look.open = None;
    super::set_menu_open(false);
    s.menu.edit = None;
    s.menu.rebind = None;
    s.menu.rebind_swallow = None;
    s.menu.dialog_release = None;
    mouse::set_capturing_rebind(false);
    mouse::clear_menu_clicks();
    s.menu.repeat = None;
    s.menu.note = None;
    crate::panels::f1::base::gpu::overlay::dmenu::forget();
    // IMPORT SAVE's and AUTO-DETECT's lists (UNDO lasts until F1 closes).
    super::tools::close_list();
    s.menu.swallow = Some(Swallow::start(
        s.menu.held,
        s.menu.last_pad_buttons,
        &s.menu.last_vks,
        Instant::now(),
    ));
    overlay::hide();
}


fn act_on(s: &mut State, act: u32) {
    super::look::act_on(s, act);
    super::look::settle_top(s);
}







/// The file's value of option `o` becomes `to`: written to the file at
/// once, and given to the title at once or at the next start.
pub(super) fn change(s: &mut State, o: usize, to: Pick) {
    super::choose(s, o, to, true);
}

/// Preview and measurement only. Never write temporary values into the settings file.
pub(super) fn temporary(s:&mut State,o:usize,to:Pick) {
    super::choose(s, o, to, false);
}






pub(super) fn setting_label(def: &crate::panels::f1::base::game::settings::Setting) -> &str {
    let key = format!("setting.{}.label", def.key);
    crate::panels::f1::base::core::i18n::lookup(&key).unwrap_or(def.label)
}

pub(super) fn setting_about(def: &crate::panels::f1::base::game::settings::Setting) -> &str {
    let key = format!("setting.{}.about", def.key);
    crate::panels::f1::base::core::i18n::lookup(&key).unwrap_or(def.about)
}




/// The menu as it stands, shown from the next present: the new look, or
/// the classic panel if it is chosen or the new look cannot be painted.
fn show(s: &State) {
    super::look::show(s);
}

/// Changes keyboard driving, which counts from the next start on.
pub(super) fn set_keyboard_driving(s: &mut State, on: bool) {
    s.menu.note = mouse::set_keyboard_driving(on).err().map(|e| e.to_string());
}
