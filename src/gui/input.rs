//! Turning host input events into hotkeys and SNES button presses, through
//! the keybinds of the configuration (see [`crate::config::input`]).

use egui_sdl2::sdl2;
use enumset::EnumSet;
use sdl2::controller::Axis as SdlAxis;
use sdl2::event::Event as SdlEvent;
use sdl2::keyboard::{Keycode as SdlKeycode, Mod as SdlMod};

use super::RSnesEvent;
use super::command::Command;
use crate::config::RSnesConfig;
use crate::config::input::{InputBinding, Modifier};

/// How far a stick or trigger must be pushed to count as pressed: about 40%
/// of its range.
pub const STICK_DEADZONE: i16 = 13_000;

/// An input pressed or released.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct InputEdge {
    pub input: InputBinding,
    pub pressed: bool,
}

impl InputEdge {
    fn press(input: InputBinding) -> Self {
        Self {
            input,
            pressed: true,
        }
    }

    fn release(input: InputBinding) -> Self {
        Self {
            input,
            pressed: false,
        }
    }
}

/// Where a stick or trigger is pushed, based on the deadzone.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum AxisPush {
    #[default]
    Rest,
    /// Left, or up.
    Negative,
    /// Right, down, or a pressed trigger.
    Positive,
}

impl AxisPush {
    fn of(value: i16) -> Self {
        if value < -STICK_DEADZONE {
            Self::Negative
        } else if value > STICK_DEADZONE {
            Self::Positive
        } else {
            Self::Rest
        }
    }

    /// The input held while `axis` is pushed this way.
    fn input(self, axis: SdlAxis) -> Option<InputBinding> {
        match self {
            Self::Rest => None,
            Self::Negative => Some(InputBinding::axis(axis, false)),
            Self::Positive => Some(InputBinding::axis(axis, true)),
        }
    }
}

/// Where each stick and trigger is pushed.
#[derive(Default)]
pub struct HeldAxes {
    /// By axis, in SDL's order (indexed by `axis as usize`): left stick X,
    /// left stick Y, right stick X, right stick Y, left trigger, right trigger.
    pushed: [AxisPush; 6],
}

impl HeldAxes {
    /// The edges of `axis` moving to `value`: nothing while it stays on the
    /// same side of the deadzone.
    fn motion(&mut self, axis: SdlAxis, value: i16) -> Vec<InputEdge> {
        let now = AxisPush::of(value);
        let before = std::mem::replace(&mut self.pushed[axis as usize], now);
        if before == now {
            return Vec::new();
        }
        // Release the old direction before pressing the new one.
        let released = before.input(axis).map(InputEdge::release);
        let pressed = now.input(axis).map(InputEdge::press);
        released.into_iter().chain(pressed).collect()
    }
}

/// The keys of each modifier, with the SDL flag each of them sets. The lock
/// flags (Num Lock, Caps Lock, Scroll Lock) aren't modifiers: they stay on.
const MODIFIER_KEYS: [(Modifier, &[(SdlKeycode, SdlMod)]); 5] = [
    (
        Modifier::Ctrl,
        &[
            (SdlKeycode::LCtrl, SdlMod::LCTRLMOD),
            (SdlKeycode::RCtrl, SdlMod::RCTRLMOD),
        ],
    ),
    (
        Modifier::Shift,
        &[
            (SdlKeycode::LShift, SdlMod::LSHIFTMOD),
            (SdlKeycode::RShift, SdlMod::RSHIFTMOD),
        ],
    ),
    (
        Modifier::Alt,
        &[
            (SdlKeycode::LAlt, SdlMod::LALTMOD),
            (SdlKeycode::RAlt, SdlMod::RALTMOD),
        ],
    ),
    (
        Modifier::Gui,
        &[
            (SdlKeycode::LGui, SdlMod::LGUIMOD),
            (SdlKeycode::RGui, SdlMod::RGUIMOD),
        ],
    ),
    (Modifier::Mode, &[(SdlKeycode::Mode, SdlMod::MODEMOD)]),
];

/// The modifiers held while `key` is pressed. A key never modifies itself:
/// SDL counts a modifier key as held in its own press, so Left Ctrl alone
/// would be "Ctrl+Left Ctrl".
fn held_modifiers(key: SdlKeycode, keymod: SdlMod) -> EnumSet<Modifier> {
    MODIFIER_KEYS
        .iter()
        .filter(|(_, keys)| keys.iter().any(|&(k, flag)| k != key && keymod.intersects(flag)))
        .map(|&(modifier, _)| modifier)
        .collect()
}

/// The inputs `event` presses or releases.
///
/// A key is pressed with the modifiers held, and released without them (see
/// [`route`]). Key repeats press nothing.
pub fn input_edges(event: &SdlEvent, held_axes: &mut HeldAxes) -> Vec<InputEdge> {
    match *event {
        SdlEvent::KeyDown { repeat: true, .. } => Vec::new(),
        SdlEvent::KeyDown {
            keycode: Some(key),
            keymod,
            ..
        } => {
            let mods = held_modifiers(key, keymod);
            vec![InputEdge::press(InputBinding::key_with(key, mods))]
        }
        SdlEvent::KeyUp {
            keycode: Some(key), ..
        } => vec![InputEdge::release(InputBinding::key(key))],
        SdlEvent::MouseButtonDown { mouse_btn, .. } => {
            vec![InputEdge::press(InputBinding::Mouse(mouse_btn))]
        }
        SdlEvent::MouseButtonUp { mouse_btn, .. } => {
            vec![InputEdge::release(InputBinding::Mouse(mouse_btn))]
        }
        SdlEvent::ControllerButtonDown { button, .. } => {
            vec![InputEdge::press(InputBinding::PadButton(button))]
        }
        SdlEvent::ControllerButtonUp { button, .. } => {
            vec![InputEdge::release(InputBinding::PadButton(button))]
        }
        SdlEvent::ControllerAxisMotion { axis, value, .. } => held_axes.motion(axis, value),
        _ => Vec::new(),
    }
}

/// What `edge` does with the keybinds of `config`.
///
/// A press runs the hotkeys of the input, which need exactly its modifiers.
/// Without hotkeys, it presses the SNES buttons of the input, or else of the
/// key without modifiers: holding a modifier doesn't stop the other buttons.
///
/// A release releases the SNES buttons of the input whatever the modifiers,
/// since they may have changed since the press.
pub fn route(
    edge: InputEdge,
    config: &RSnesConfig,
    commands: &mut Vec<Command>,
    events: &mut Vec<RSnesEvent>,
) {
    let player = &config.input.player1;
    if !edge.pressed {
        let buttons = player.buttons_released_by(edge.input);
        events.extend(buttons.into_iter().map(RSnesEvent::ButtonUp));
        return;
    }

    let hotkeys = config.hotkeys.commands_of(edge.input);
    if !hotkeys.is_empty() {
        commands.extend(hotkeys);
        return;
    }
    let mut buttons = player.buttons_of(edge.input);
    let bare = edge.input.without_modifiers();
    if buttons.is_empty() && bare != edge.input {
        buttons = player.buttons_of(bare);
    }
    events.extend(buttons.into_iter().map(RSnesEvent::ButtonDown));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::SnesButton;
    use sdl2::controller::Button as SdlButton;
    use sdl2::mouse::MouseButton as SdlMouseButton;

    fn key_down(key: SdlKeycode, keymod: SdlMod) -> SdlEvent {
        SdlEvent::KeyDown {
            timestamp: 0,
            window_id: 0,
            keycode: Some(key),
            scancode: None,
            keymod,
            repeat: false,
        }
    }

    fn key_up(key: SdlKeycode, keymod: SdlMod) -> SdlEvent {
        SdlEvent::KeyUp {
            timestamp: 0,
            window_id: 0,
            keycode: Some(key),
            scancode: None,
            keymod,
            repeat: false,
        }
    }

    fn pad_down(button: SdlButton) -> SdlEvent {
        SdlEvent::ControllerButtonDown {
            timestamp: 0,
            which: 0,
            button,
        }
    }

    fn mouse_down(mouse_btn: SdlMouseButton) -> SdlEvent {
        SdlEvent::MouseButtonDown {
            timestamp: 0,
            window_id: 0,
            which: 0,
            mouse_btn,
            clicks: 1,
            x: 0,
            y: 0,
        }
    }

    fn axis(axis: SdlAxis, value: i16) -> SdlEvent {
        SdlEvent::ControllerAxisMotion {
            timestamp: 0,
            which: 0,
            axis,
            value,
        }
    }

    /// The commands and emulator events of `events`, one after the other,
    /// with the keybinds of `config`.
    fn run(config: &RSnesConfig, events: &[SdlEvent]) -> (Vec<Command>, Vec<RSnesEvent>) {
        let mut held_axes = HeldAxes::default();
        let (mut commands, mut out) = (Vec::new(), Vec::new());
        for event in events {
            for edge in input_edges(event, &mut held_axes) {
                route(edge, config, &mut commands, &mut out);
            }
        }
        (commands, out)
    }

    fn defaults(events: &[SdlEvent]) -> (Vec<Command>, Vec<RSnesEvent>) {
        run(&RSnesConfig::default(), events)
    }

    #[test]
    fn test_default_inputs_press_and_release_snes_buttons() {
        let (commands, events) = defaults(&[
            key_down(SdlKeycode::D, SdlMod::NOMOD),
            key_up(SdlKeycode::D, SdlMod::NOMOD),
            pad_down(SdlButton::A),
        ]);
        assert_eq!(
            events,
            [
                RSnesEvent::ButtonDown(SnesButton::A),
                RSnesEvent::ButtonUp(SnesButton::A),
                RSnesEvent::ButtonDown(SnesButton::B),
            ]
        );
        assert_eq!(commands, []);
    }

    #[test]
    fn test_held_modifiers_dont_stop_snes_buttons() {
        let (commands, events) = defaults(&[
            key_down(SdlKeycode::D, SdlMod::LCTRLMOD),
            key_down(SdlKeycode::D, SdlMod::RALTMOD),
            key_down(SdlKeycode::D, SdlMod::LSHIFTMOD | SdlMod::RGUIMOD),
        ]);
        assert_eq!(
            events,
            [
                RSnesEvent::ButtonDown(SnesButton::A),
                RSnesEvent::ButtonDown(SnesButton::A),
                RSnesEvent::ButtonDown(SnesButton::A),
            ]
        );
        assert_eq!(commands, []);
    }

    #[test]
    fn test_hotkeys_need_their_exact_modifiers() {
        let (commands, events) = defaults(&[
            // Ctrl+L is a hotkey, but not L, nor Ctrl+Alt+L.
            key_down(SdlKeycode::L, SdlMod::NOMOD),
            key_down(SdlKeycode::L, SdlMod::LCTRLMOD | SdlMod::LALTMOD),
            key_down(SdlKeycode::P, SdlMod::LSHIFTMOD),
            // AltGr on Windows is Ctrl+Alt: AltGr+E isn't Ctrl+E, it presses
            // the SNES button of E.
            key_down(SdlKeycode::E, SdlMod::LCTRLMOD | SdlMod::RALTMOD),
        ]);
        assert_eq!(commands, []);
        assert_eq!(events, [RSnesEvent::ButtonDown(SnesButton::R)]);
    }

    #[test]
    fn test_snes_buttons_try_the_exact_modifiers_first() {
        let mut config = RSnesConfig::default();
        config.input.player1.x = vec![InputBinding::key_with(SdlKeycode::D, Modifier::Ctrl)];

        let (_, events) = run(
            &config,
            &[
                key_down(SdlKeycode::D, SdlMod::RCTRLMOD),
                key_down(SdlKeycode::D, SdlMod::NOMOD),
            ],
        );
        assert_eq!(
            events,
            [
                RSnesEvent::ButtonDown(SnesButton::X),
                RSnesEvent::ButtonDown(SnesButton::A),
            ]
        );
    }

    #[test]
    fn test_a_key_released_with_modifiers_held_still_releases_its_button() {
        let (_, events) = defaults(&[
            key_down(SdlKeycode::D, SdlMod::NOMOD),
            key_up(SdlKeycode::D, SdlMod::LCTRLMOD | SdlMod::LALTMOD),
            key_down(SdlKeycode::S, SdlMod::LSHIFTMOD),
            key_up(SdlKeycode::S, SdlMod::NOMOD),
        ]);
        assert_eq!(
            events,
            [
                RSnesEvent::ButtonDown(SnesButton::A),
                RSnesEvent::ButtonUp(SnesButton::A),
                RSnesEvent::ButtonDown(SnesButton::B),
                RSnesEvent::ButtonUp(SnesButton::B),
            ]
        );
    }

    #[test]
    fn test_modifier_keys_can_be_bound_alone() {
        let mut config = RSnesConfig::default();
        config.input.player1.a = vec![InputBinding::key(SdlKeycode::LCtrl)];
        config.input.player1.b = vec![InputBinding::key(SdlKeycode::LAlt)];
        config.hotkeys.pause = vec![InputBinding::key(SdlKeycode::RGui)];

        // SDL counts each modifier key as held in its own press.
        let (commands, events) = run(
            &config,
            &[
                key_down(SdlKeycode::LCtrl, SdlMod::LCTRLMOD),
                // Ctrl is held: Ctrl+Left Alt falls back to Left Alt.
                key_down(SdlKeycode::LAlt, SdlMod::LCTRLMOD | SdlMod::LALTMOD),
                key_up(SdlKeycode::LCtrl, SdlMod::LALTMOD),
                key_up(SdlKeycode::LAlt, SdlMod::NOMOD),
                key_down(SdlKeycode::RGui, SdlMod::RGUIMOD),
            ],
        );
        assert_eq!(
            events,
            [
                RSnesEvent::ButtonDown(SnesButton::A),
                RSnesEvent::ButtonDown(SnesButton::B),
                RSnesEvent::ButtonUp(SnesButton::A),
                RSnesEvent::ButtonUp(SnesButton::B),
            ]
        );
        assert_eq!(commands, [Command::TogglePause]);
    }

    #[test]
    fn test_lock_keys_are_not_modifiers() {
        let locks = SdlMod::CAPSMOD | SdlMod::NUMMOD | SdlMod::RESERVEDMOD;
        let (commands, events) = defaults(&[
            key_down(SdlKeycode::F2, locks),
            key_down(SdlKeycode::L, locks | SdlMod::LCTRLMOD),
            key_down(SdlKeycode::D, locks),
        ]);
        assert_eq!(commands, [Command::QuickSaveState, Command::OpenRom]);
        assert_eq!(events, [RSnesEvent::ButtonDown(SnesButton::A)]);
    }

    #[test]
    fn test_every_modifier_is_seen() {
        let mut config = RSnesConfig::default();
        let all = |key| InputBinding::key_with(key, EnumSet::all());
        config.hotkeys.pause = vec![all(SdlKeycode::K)];

        let every_flag = SdlMod::LCTRLMOD
            | SdlMod::RSHIFTMOD
            | SdlMod::LALTMOD
            | SdlMod::RGUIMOD
            | SdlMod::MODEMOD;
        let (commands, _) = run(&config, &[key_down(SdlKeycode::K, every_flag)]);
        assert_eq!(commands, [Command::TogglePause]);
    }

    #[test]
    fn test_key_repeats_press_nothing() {
        let repeat = |key| SdlEvent::KeyDown {
            timestamp: 0,
            window_id: 0,
            keycode: Some(key),
            scancode: None,
            keymod: SdlMod::NOMOD,
            repeat: true,
        };
        let (commands, events) = defaults(&[repeat(SdlKeycode::D), repeat(SdlKeycode::F2)]);
        assert_eq!(events, []);
        assert_eq!(commands, []);
    }

    #[test]
    fn test_an_input_can_press_several_buttons() {
        let mut config = RSnesConfig::default();
        let middle = InputBinding::Mouse(SdlMouseButton::Middle);
        config.input.player1.a.push(middle);
        config.input.player1.b.push(middle);

        let (_, events) = run(&config, &[mouse_down(SdlMouseButton::Middle)]);
        assert_eq!(
            events,
            [
                RSnesEvent::ButtonDown(SnesButton::A),
                RSnesEvent::ButtonDown(SnesButton::B),
            ]
        );
    }

    #[test]
    fn test_default_hotkeys_run_their_commands() {
        let (commands, events) = defaults(&[
            key_down(SdlKeycode::L, SdlMod::RCTRLMOD),
            key_down(SdlKeycode::Escape, SdlMod::NOMOD),
            key_down(SdlKeycode::F3, SdlMod::NOMOD),
            key_down(SdlKeycode::F3, SdlMod::LCTRLMOD),
            key_down(SdlKeycode::P, SdlMod::NOMOD),
            key_down(SdlKeycode::R, SdlMod::LCTRLMOD),
        ]);
        assert_eq!(
            commands,
            [
                Command::OpenRom,
                Command::CloseRom,
                Command::LoadLatestState,
                Command::UndoLoadState,
                Command::TogglePause,
                Command::Reset,
            ]
        );
        assert_eq!(events, []);
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn test_r_runs_the_plugin_and_ctrl_r_resets() {
        let (commands, _) = defaults(&[
            key_down(SdlKeycode::R, SdlMod::NOMOD),
            key_down(SdlKeycode::R, SdlMod::RCTRLMOD),
        ]);
        assert_eq!(commands, [Command::RunPluginDefault, Command::Reset]);
    }

    #[test]
    fn test_hotkeys_take_priority_over_snes_buttons() {
        let mut config = RSnesConfig::default();
        config.hotkeys.pause.push(InputBinding::key(SdlKeycode::D));

        let (commands, events) = run(
            &config,
            &[
                key_down(SdlKeycode::D, SdlMod::NOMOD),
                key_up(SdlKeycode::D, SdlMod::NOMOD),
            ],
        );
        assert_eq!(commands, [Command::TogglePause]);
        // The release is harmless: the button was never pressed.
        assert_eq!(events, [RSnesEvent::ButtonUp(SnesButton::A)]);
    }

    #[test]
    fn test_hotkeys_can_be_any_input() {
        let mut config = RSnesConfig::default();
        config.hotkeys.save_state = vec![InputBinding::PadButton(SdlButton::Guide)];
        config.hotkeys.pause = vec![InputBinding::Mouse(SdlMouseButton::X1)];
        config.hotkeys.reset = vec![InputBinding::axis(SdlAxis::TriggerRight, true)];

        let (commands, events) = run(
            &config,
            &[
                pad_down(SdlButton::Guide),
                mouse_down(SdlMouseButton::X1),
                axis(SdlAxis::TriggerRight, 32_767),
            ],
        );
        assert_eq!(
            commands,
            [
                Command::QuickSaveState,
                Command::TogglePause,
                Command::Reset
            ]
        );
        assert_eq!(events, []);
    }

    #[test]
    fn test_sticks_press_and_release_when_crossing_the_deadzone() {
        let (_, events) = defaults(&[
            axis(SdlAxis::LeftX, -20_000),
            axis(SdlAxis::LeftX, -30_000),
            axis(SdlAxis::LeftX, 30_000),
            axis(SdlAxis::LeftX, 1_000),
            axis(SdlAxis::LeftY, -20_000),
        ]);
        assert_eq!(
            events,
            [
                RSnesEvent::ButtonDown(SnesButton::Left),
                RSnesEvent::ButtonUp(SnesButton::Left),
                RSnesEvent::ButtonDown(SnesButton::Right),
                RSnesEvent::ButtonUp(SnesButton::Right),
                RSnesEvent::ButtonDown(SnesButton::Up),
            ]
        );
    }

    #[test]
    fn test_the_right_stick_and_triggers_are_their_own_inputs() {
        let mut config = RSnesConfig::default();
        config.input.player1.l = vec![InputBinding::axis(SdlAxis::TriggerLeft, true)];
        config.input.player1.x = vec![InputBinding::axis(SdlAxis::RightY, false)];

        let (_, events) = run(
            &config,
            &[
                axis(SdlAxis::RightX, -30_000),
                axis(SdlAxis::RightY, -30_000),
                axis(SdlAxis::TriggerLeft, 32_767),
                axis(SdlAxis::TriggerLeft, 0),
            ],
        );
        assert_eq!(
            events,
            [
                RSnesEvent::ButtonDown(SnesButton::X),
                RSnesEvent::ButtonDown(SnesButton::L),
                RSnesEvent::ButtonUp(SnesButton::L),
            ]
        );
    }

    #[test]
    fn test_the_config_file_rebinds() {
        let config: RSnesConfig = toml::from_str("[input.player1]\na = [\"K\"]\n").unwrap();
        let (_, events) = run(
            &config,
            &[
                key_down(SdlKeycode::D, SdlMod::NOMOD),
                key_down(SdlKeycode::K, SdlMod::NOMOD),
            ],
        );
        assert_eq!(events, [RSnesEvent::ButtonDown(SnesButton::A)]);
    }
}
