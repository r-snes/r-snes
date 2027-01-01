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
use crate::config::input::{InputBinding, Modifier, Player, PlayerInput};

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

/// The connected controllers, by SDL instance id, in connection order.
///
/// A controller plays the first player without one: the first two play
/// player 1 and player 2, the others only run hotkeys until a player's
/// controller is removed.
#[derive(Default)]
pub struct Pads {
    pads: Vec<Pad>,
}

/// A connected controller.
struct Pad {
    id: u32,
    player: Option<Player>,
    held_axes: HeldAxes,
}

impl Pads {
    /// Adds the controller `id`, and returns its player.
    pub fn add(&mut self, id: u32) -> Option<Player> {
        if let Some(pad) = self.pads.iter().find(|pad| pad.id == id) {
            return pad.player;
        }
        let player = EnumSet::<Player>::all()
            .iter()
            .find(|&player| self.pads.iter().all(|pad| pad.player != Some(player)));
        self.pads.push(Pad {
            id,
            player,
            held_axes: HeldAxes::default(),
        });
        player
    }

    /// Removes the controller `id`, releasing the SNES buttons of its player.
    /// The player goes to the first controller without one.
    pub fn remove(&mut self, id: u32, events: &mut Vec<RSnesEvent>) {
        let Some(index) = self.pads.iter().position(|pad| pad.id == id) else {
            return;
        };
        let Some(player) = self.pads.remove(index).player else {
            return;
        };
        release_buttons(player.into(), events);
        if let Some(pad) = self.pads.iter_mut().find(|pad| pad.player.is_none()) {
            pad.player = Some(player);
        }
    }

    /// The players the inputs of `event` play for: every player for the
    /// keyboard and mouse, the controller's player for a controller.
    pub fn players_of(&self, event: &SdlEvent) -> EnumSet<Player> {
        match *event {
            SdlEvent::ControllerButtonDown { which, .. }
            | SdlEvent::ControllerButtonUp { which, .. }
            | SdlEvent::ControllerAxisMotion { which, .. } => self
                .pads
                .iter()
                .find(|pad| pad.id == which)
                .and_then(|pad| pad.player)
                .into_iter()
                .collect(),
            _ => EnumSet::all(),
        }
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
pub fn held_modifiers(key: SdlKeycode, keymod: SdlMod) -> EnumSet<Modifier> {
    MODIFIER_KEYS
        .iter()
        .filter(|(_, keys)| keys.iter().any(|&(k, flag)| k != key && keymod.intersects(flag)))
        .map(|&(modifier, _)| modifier)
        .collect()
}

/// Whether `key` is one of the keys of a modifier, like Left Ctrl.
pub fn is_modifier_key(key: SdlKeycode) -> bool {
    MODIFIER_KEYS
        .iter()
        .any(|(_, keys)| keys.iter().any(|&(k, _)| k == key))
}

/// The inputs `event` presses or releases.
///
/// A key is pressed with the modifiers held, and released without them (see
/// [`route`]). Key repeats press nothing.
pub fn input_edges(event: &SdlEvent, pads: &mut Pads) -> Vec<InputEdge> {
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
        SdlEvent::ControllerAxisMotion {
            which, axis, value, ..
        } => match pads.pads.iter_mut().find(|pad| pad.id == which) {
            Some(pad) => pad.held_axes.motion(axis, value),
            None => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// What `edge` does with the keybinds of `config`, for `players` (see
/// [`Pads::players_of`]).
///
/// A press runs the hotkeys of the input, which need exactly its modifiers.
/// Without hotkeys, it presses the SNES buttons of the input, or else of the
/// key without modifiers: holding a modifier doesn't stop the other buttons.
///
/// A release releases the SNES buttons of the input whatever the modifiers,
/// since they may have changed since the press.
pub fn route(
    edge: InputEdge,
    players: EnumSet<Player>,
    config: &RSnesConfig,
    commands: &mut Vec<Command>,
    events: &mut Vec<RSnesEvent>,
) {
    if !edge.pressed {
        for player in players {
            let buttons = config.input.player(player).buttons_released_by(edge.input);
            events.extend(buttons.into_iter().map(|b| RSnesEvent::ButtonUp(player, b)));
        }
        return;
    }

    let hotkeys = config.hotkeys.commands_of(edge.input);
    if !hotkeys.is_empty() {
        commands.extend(hotkeys);
        return;
    }
    let bare = edge.input.without_modifiers();
    for player in players {
        let inputs = config.input.player(player);
        let mut buttons = inputs.buttons_of(edge.input);
        if buttons.is_empty() && bare != edge.input {
            buttons = inputs.buttons_of(bare);
        }
        events.extend(buttons.into_iter().map(|b| RSnesEvent::ButtonDown(player, b)));
    }
}

/// Releases every SNES button of `players`, held or not.
pub fn release_buttons(players: EnumSet<Player>, events: &mut Vec<RSnesEvent>) {
    for player in players {
        let buttons = PlayerInput::BUTTONS.into_iter();
        events.extend(buttons.map(|button| RSnesEvent::ButtonUp(player, button)));
    }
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
        pad_down_on(0, button)
    }

    /// `button` pressed on the controller `which`.
    fn pad_down_on(which: u32, button: SdlButton) -> SdlEvent {
        SdlEvent::ControllerButtonDown {
            timestamp: 0,
            which,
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
        axis_on(0, axis, value)
    }

    /// `axis` moved to `value` on the controller `which`.
    fn axis_on(which: u32, axis: SdlAxis, value: i16) -> SdlEvent {
        SdlEvent::ControllerAxisMotion {
            timestamp: 0,
            which,
            axis,
            value,
        }
    }

    /// The commands and emulator events of `events`, one after the other,
    /// with the keybinds of `config` and the controllers of `pads`.
    fn run_with(
        config: &RSnesConfig,
        pads: &mut Pads,
        events: &[SdlEvent],
    ) -> (Vec<Command>, Vec<RSnesEvent>) {
        let (mut commands, mut out) = (Vec::new(), Vec::new());
        for event in events {
            let players = pads.players_of(event);
            for edge in input_edges(event, pads) {
                route(edge, players, config, &mut commands, &mut out);
            }
        }
        (commands, out)
    }

    /// The same as [`run_with`], with one controller: 0, playing player 1.
    fn run(config: &RSnesConfig, events: &[SdlEvent]) -> (Vec<Command>, Vec<RSnesEvent>) {
        let mut pads = Pads::default();
        pads.add(0);
        run_with(config, &mut pads, events)
    }

    /// `pads` with the controllers `ids` connected, in this order.
    fn pads(ids: &[u32]) -> Pads {
        let mut pads = Pads::default();
        for &id in ids {
            pads.add(id);
        }
        pads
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
                RSnesEvent::ButtonDown(Player::One, SnesButton::A),
                RSnesEvent::ButtonUp(Player::One, SnesButton::A),
                RSnesEvent::ButtonDown(Player::One, SnesButton::B),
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
                RSnesEvent::ButtonDown(Player::One, SnesButton::A),
                RSnesEvent::ButtonDown(Player::One, SnesButton::A),
                RSnesEvent::ButtonDown(Player::One, SnesButton::A),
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
        assert_eq!(events, [RSnesEvent::ButtonDown(Player::One, SnesButton::R)]);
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
                RSnesEvent::ButtonDown(Player::One, SnesButton::X),
                RSnesEvent::ButtonDown(Player::One, SnesButton::A),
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
                RSnesEvent::ButtonDown(Player::One, SnesButton::A),
                RSnesEvent::ButtonUp(Player::One, SnesButton::A),
                RSnesEvent::ButtonDown(Player::One, SnesButton::B),
                RSnesEvent::ButtonUp(Player::One, SnesButton::B),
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
                RSnesEvent::ButtonDown(Player::One, SnesButton::A),
                RSnesEvent::ButtonDown(Player::One, SnesButton::B),
                RSnesEvent::ButtonUp(Player::One, SnesButton::A),
                RSnesEvent::ButtonUp(Player::One, SnesButton::B),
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
        assert_eq!(events, [RSnesEvent::ButtonDown(Player::One, SnesButton::A)]);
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
                RSnesEvent::ButtonDown(Player::One, SnesButton::A),
                RSnesEvent::ButtonDown(Player::One, SnesButton::B),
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
        assert_eq!(events, [RSnesEvent::ButtonUp(Player::One, SnesButton::A)]);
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
                RSnesEvent::ButtonDown(Player::One, SnesButton::Left),
                RSnesEvent::ButtonUp(Player::One, SnesButton::Left),
                RSnesEvent::ButtonDown(Player::One, SnesButton::Right),
                RSnesEvent::ButtonUp(Player::One, SnesButton::Right),
                RSnesEvent::ButtonDown(Player::One, SnesButton::Up),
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
                RSnesEvent::ButtonDown(Player::One, SnesButton::X),
                RSnesEvent::ButtonDown(Player::One, SnesButton::L),
                RSnesEvent::ButtonUp(Player::One, SnesButton::L),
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
        assert_eq!(events, [RSnesEvent::ButtonDown(Player::One, SnesButton::A)]);
    }

    #[test]
    fn test_each_controller_plays_its_player() {
        let mut pads = pads(&[7, 3]);
        let (_, events) = run_with(
            &RSnesConfig::default(),
            &mut pads,
            &[
                pad_down_on(7, SdlButton::A),
                pad_down_on(3, SdlButton::A),
                axis_on(3, SdlAxis::LeftX, -30_000),
                axis_on(7, SdlAxis::LeftX, 0),
            ],
        );
        assert_eq!(
            events,
            [
                RSnesEvent::ButtonDown(Player::One, SnesButton::B),
                RSnesEvent::ButtonDown(Player::Two, SnesButton::B),
                // Each controller has its own sticks.
                RSnesEvent::ButtonDown(Player::Two, SnesButton::Left),
            ]
        );
    }

    #[test]
    fn test_keys_play_every_player_they_are_bound_to() {
        let mut config = RSnesConfig::default();
        config.input.player2.a = vec![InputBinding::key(SdlKeycode::K)];
        config.input.player2.b = vec![InputBinding::key(SdlKeycode::D)];

        let (_, events) = run(
            &config,
            &[
                key_down(SdlKeycode::K, SdlMod::NOMOD),
                key_down(SdlKeycode::D, SdlMod::NOMOD),
                key_up(SdlKeycode::D, SdlMod::NOMOD),
            ],
        );
        assert_eq!(
            events,
            [
                RSnesEvent::ButtonDown(Player::Two, SnesButton::A),
                RSnesEvent::ButtonDown(Player::One, SnesButton::A),
                RSnesEvent::ButtonDown(Player::Two, SnesButton::B),
                RSnesEvent::ButtonUp(Player::One, SnesButton::A),
                RSnesEvent::ButtonUp(Player::Two, SnesButton::B),
            ]
        );
    }

    #[test]
    fn test_player2_has_no_keys_by_default() {
        let (_, events) = defaults(&[
            key_down(SdlKeycode::Up, SdlMod::NOMOD),
            key_down(SdlKeycode::D, SdlMod::NOMOD),
        ]);
        assert_eq!(
            events,
            [
                RSnesEvent::ButtonDown(Player::One, SnesButton::Up),
                RSnesEvent::ButtonDown(Player::One, SnesButton::A),
            ]
        );
    }

    #[test]
    fn test_a_third_controller_only_runs_hotkeys() {
        let mut config = RSnesConfig::default();
        config.hotkeys.pause = vec![InputBinding::PadButton(SdlButton::Guide)];
        let mut pads = pads(&[0, 1, 2]);

        let (commands, events) = run_with(
            &config,
            &mut pads,
            &[
                pad_down_on(2, SdlButton::A),
                axis_on(2, SdlAxis::LeftX, -30_000),
                pad_down_on(2, SdlButton::Guide),
            ],
        );
        assert_eq!(events, []);
        assert_eq!(commands, [Command::TogglePause]);
    }

    #[test]
    fn test_a_removed_controller_gives_its_player_to_the_next_one() {
        let mut pads = pads(&[0, 1, 2]);
        let mut released = Vec::new();
        pads.remove(0, &mut released);
        assert_eq!(released.len(), PlayerInput::BUTTONS.len());
        assert!(
            released
                .iter()
                .all(|event| matches!(event, RSnesEvent::ButtonUp(Player::One, _)))
        );

        let (_, events) = run_with(
            &RSnesConfig::default(),
            &mut pads,
            &[pad_down_on(2, SdlButton::A), pad_down_on(1, SdlButton::A)],
        );
        assert_eq!(
            events,
            [
                RSnesEvent::ButtonDown(Player::One, SnesButton::B),
                RSnesEvent::ButtonDown(Player::Two, SnesButton::B),
            ]
        );
    }

    #[test]
    fn test_a_new_controller_takes_the_free_player() {
        let mut pads = pads(&[0, 1]);
        pads.remove(0, &mut Vec::new());
        assert_eq!(pads.add(5), Some(Player::One));
        assert_eq!(pads.add(6), None);
        // A controller announced twice keeps its player.
        assert_eq!(pads.add(1), Some(Player::Two));
    }

    #[test]
    fn test_release_buttons_releases_every_button_of_the_players() {
        let mut events = Vec::new();
        release_buttons(EnumSet::all(), &mut events);

        assert_eq!(events.len(), 2 * PlayerInput::BUTTONS.len());
        for player in EnumSet::<Player>::all() {
            for button in PlayerInput::BUTTONS {
                assert!(events.contains(&RSnesEvent::ButtonUp(player, button)));
            }
        }
    }

    #[test]
    fn test_unknown_controllers_play_no_one() {
        let mut config = RSnesConfig::default();
        config.hotkeys.pause = vec![InputBinding::PadButton(SdlButton::Guide)];

        let (commands, events) = run_with(
            &config,
            &mut Pads::default(),
            &[
                pad_down_on(4, SdlButton::A),
                axis_on(4, SdlAxis::LeftX, -30_000),
                pad_down_on(4, SdlButton::Guide),
            ],
        );
        assert_eq!(events, []);
        assert_eq!(commands, [Command::TogglePause]);
    }
}
