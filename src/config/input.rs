//! Keybinds: the inputs of every SNES button and every hotkey, in the
//! `[input]` and `[hotkeys]` sections of the configuration file.
//!
//! Each action lists the inputs that trigger it, keyboard, mouse and
//! controller alike:
//!
//! ```toml
//! [input.player1]
//! a = ["D", "Pad:b"]
//!
//! [hotkeys]
//! open_rom = ["Ctrl+L"]
//! ```
//!
//! An action the file leaves out keeps its default inputs, so a file only
//! needs the actions it changes.
//!
//! An input is written as a string, like "D", "Ctrl+L", "Mouse:Left",
//! "Pad:a" or "Pad:leftx-" (see [`InputBinding`]).

use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;
use std::sync::{Mutex, PoisonError};

use egui_sdl2::sdl2;
use enumset::{EnumSet, EnumSetType};
use sdl2::controller::{Axis as SdlAxis, Button as SdlButton};
use sdl2::keyboard::Keycode as SdlKeycode;
use sdl2::mouse::MouseButton as SdlMouseButton;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::gui::SnesButton;
use crate::gui::command::Command;

/// A host input that can trigger an action.
///
/// Written in the configuration file as a string (see [`FromStr`]):
/// - a key, by its SDL name, optionally with modifiers in any order: "D",
///   "Right Shift", "Ctrl+L", "Ctrl+Alt+Delete" (see [`Modifier`]);
/// - a mouse button: "Mouse:Left", "Mouse:Middle", "Mouse:Right", "Mouse:X1", "Mouse:X2";
/// - a controller button, by its SDL name: "Pad:a", "Pad:dpup", "Pad:leftshoulder";
/// - a stick or trigger pushed one way, by its SDL axis name and a sign:
///   "Pad:leftx-", "Pad:lefty+", "Pad:righttrigger+".
///
/// Names are case-insensitive.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum InputBinding {
    /// A keyboard key, pressed with `mods` held. A hotkey needs exactly its
    /// modifiers, a SNES button also works with other modifiers held.
    Key {
        key: SdlKeycode,
        mods: EnumSet<Modifier>,
    },
    Mouse(SdlMouseButton),
    PadButton(SdlButton),
    /// A stick or trigger pushed past the deadzone.
    PadAxis {
        axis: SdlAxis,
        positive: bool,
    },
}

impl InputBinding {
    /// A key pressed without modifiers.
    pub const fn key(key: SdlKeycode) -> Self {
        Self::Key {
            key,
            mods: EnumSet::empty(),
        }
    }

    /// A key pressed with `mods` held, like
    /// `key_with(SdlKeycode::Delete, Modifier::Ctrl | Modifier::Alt)`.
    pub fn key_with(key: SdlKeycode, mods: impl Into<EnumSet<Modifier>>) -> Self {
        Self::Key {
            key,
            mods: mods.into(),
        }
    }

    /// The same input, without modifiers.
    pub fn without_modifiers(self) -> Self {
        match self {
            Self::Key { key, .. } => Self::key(key),
            other => other,
        }
    }

    /// A stick or trigger pushed towards `positive` or negative values.
    pub const fn axis(axis: SdlAxis, positive: bool) -> Self {
        Self::PadAxis { axis, positive }
    }

    /// Whether this is a controller input.
    pub fn is_pad(self) -> bool {
        matches!(self, Self::PadButton(_) | Self::PadAxis { .. })
    }

    /// The text shown on screen. Keys are written like in the configuration,
    /// with Escape shortened to "Esc" and GUI named after the key of the OS.
    /// Controller inputs are named after an Xbox controller.
    pub fn label(self) -> String {
        match self {
            Self::Key { key, mods } => {
                let mods: String = mods.iter().map(|m| format!("{}+", m.label())).collect();
                let key = match key {
                    SdlKeycode::Escape => "Esc".to_owned(),
                    SdlKeycode::LGui => format!("Left {GUI_LABEL}"),
                    SdlKeycode::RGui => format!("Right {GUI_LABEL}"),
                    key => key_name(key),
                };
                mods + &key
            }
            Self::Mouse(button) => format!("Mouse {}", mouse_label(button)),
            Self::PadButton(button) => format!("Pad {}", pad_button_label(button)),
            Self::PadAxis { axis, positive } => format!("Pad {}", pad_axis_label(axis, positive)),
        }
    }
}

/// The name of a mouse button on screen.
fn mouse_label(button: SdlMouseButton) -> &'static str {
    match button {
        SdlMouseButton::Left => "Left",
        SdlMouseButton::Middle => "Middle",
        SdlMouseButton::Right => "Right",
        SdlMouseButton::X1 => "Back",
        SdlMouseButton::X2 => "Forward",
        SdlMouseButton::Unknown => "?",
    }
}

/// The name of a controller button on screen.
fn pad_button_label(button: SdlButton) -> &'static str {
    match button {
        SdlButton::A => "A",
        SdlButton::B => "B",
        SdlButton::X => "X",
        SdlButton::Y => "Y",
        SdlButton::Back => "Back",
        SdlButton::Guide => "Guide",
        SdlButton::Start => "Start",
        SdlButton::LeftStick => "L3",
        SdlButton::RightStick => "R3",
        SdlButton::LeftShoulder => "LB",
        SdlButton::RightShoulder => "RB",
        SdlButton::DPadUp => "D-pad Up",
        SdlButton::DPadDown => "D-pad Down",
        SdlButton::DPadLeft => "D-pad Left",
        SdlButton::DPadRight => "D-pad Right",
        SdlButton::Misc1 => "Misc",
        SdlButton::Paddle1 => "Paddle 1",
        SdlButton::Paddle2 => "Paddle 2",
        SdlButton::Paddle3 => "Paddle 3",
        SdlButton::Paddle4 => "Paddle 4",
        SdlButton::Touchpad => "Touchpad",
    }
}

/// The name of a stick or trigger pushed one way on screen.
fn pad_axis_label(axis: SdlAxis, positive: bool) -> &'static str {
    match (axis, positive) {
        (SdlAxis::LeftX, false) => "L-stick Left",
        (SdlAxis::LeftX, true) => "L-stick Right",
        (SdlAxis::LeftY, false) => "L-stick Up",
        (SdlAxis::LeftY, true) => "L-stick Down",
        (SdlAxis::RightX, false) => "R-stick Left",
        (SdlAxis::RightX, true) => "R-stick Right",
        (SdlAxis::RightY, false) => "R-stick Up",
        (SdlAxis::RightY, true) => "R-stick Down",
        (SdlAxis::TriggerLeft, true) => "LT",
        (SdlAxis::TriggerRight, true) => "RT",
        // Triggers only go from 0 to 32767, but the file can still say it.
        (SdlAxis::TriggerLeft, false) => "LT (negative)",
        (SdlAxis::TriggerRight, false) => "RT (negative)",
    }
}

/// A key held while another key is pressed, like Ctrl in "Ctrl+L". The left
/// and right keys of a modifier count as the same.
#[derive(EnumSetType, Debug)]
pub enum Modifier {
    Ctrl,
    Shift,
    Alt,
    /// The Windows key, Cmd on macOS, Super on Linux.
    Gui,
    /// AltGr on some Linux keyboard layouts.
    Mode,
}

impl Modifier {
    /// Its name in the configuration file.
    const fn name(self) -> &'static str {
        match self {
            Self::Ctrl => "Ctrl",
            Self::Shift => "Shift",
            Self::Alt => "Alt",
            Self::Gui => "GUI",
            Self::Mode => "Mode",
        }
    }

    /// Its name on screen: GUI is named after the key of the OS.
    const fn label(self) -> &'static str {
        match self {
            Self::Gui => GUI_LABEL,
            other => other.name(),
        }
    }
}

/// The GUI key, as the OS names it.
#[cfg(target_os = "windows")]
const GUI_LABEL: &str = "Win";
#[cfg(target_os = "macos")]
const GUI_LABEL: &str = "Cmd";
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const GUI_LABEL: &str = "Super";

/// The SDL name of `key`.
///
/// SDL writes the names of character keys in one buffer shared by
/// every thread, so only one thread at a time may ask for a name.
fn key_name(key: SdlKeycode) -> String {
    static SDL_NAME_BUFFER: Mutex<()> = Mutex::new(());
    let _guard = SDL_NAME_BUFFER.lock().unwrap_or_else(PoisonError::into_inner);
    key.name()
}

const MOUSE_PREFIX: &str = "Mouse:";
const PAD_PREFIX: &str = "Pad:";

/// The mouse buttons, with their names in the configuration file.
const MOUSE_BUTTONS: [(SdlMouseButton, &str); 5] = [
    (SdlMouseButton::Left, "Left"),
    (SdlMouseButton::Middle, "Middle"),
    (SdlMouseButton::Right, "Right"),
    (SdlMouseButton::X1, "X1"),
    (SdlMouseButton::X2, "X2"),
];

/// `text` without `prefix`, ignoring case. `None` if it doesn't start with it.
fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &text[prefix.len()..])
}

impl fmt::Display for InputBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Key { key, mods } => {
                for modifier in mods {
                    write!(f, "{}+", modifier.name())?;
                }
                write!(f, "{}", key_name(key))
            }
            Self::Mouse(button) => {
                let name = MOUSE_BUTTONS
                    .iter()
                    .find(|(b, _)| *b == button)
                    .map_or("Unknown", |(_, name)| name);
                write!(f, "{MOUSE_PREFIX}{name}")
            }
            Self::PadButton(button) => write!(f, "{PAD_PREFIX}{}", button.string()),
            Self::PadAxis { axis, positive } => {
                let sign = if positive { '+' } else { '-' };
                write!(f, "{PAD_PREFIX}{}{sign}", axis.string())
            }
        }
    }
}

/// Why a string isn't an [`InputBinding`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ParseInputError(String);

impl fmt::Display for ParseInputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "unknown input {:?}: expected a key name like \"D\", \"Right Shift\" or \"Ctrl+L\", \
             a mouse button like \"Mouse:Left\", a controller button like \"Pad:a\", \
             or a stick or trigger like \"Pad:leftx-\" or \"Pad:righttrigger+\"",
            self.0
        )
    }
}

impl std::error::Error for ParseInputError {}

impl FromStr for InputBinding {
    type Err = ParseInputError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let error = || ParseInputError(text.to_owned());

        if let Some(name) = strip_prefix_ignore_case(text, MOUSE_PREFIX) {
            return MOUSE_BUTTONS
                .iter()
                .find(|(_, n)| n.eq_ignore_ascii_case(name))
                .map(|(button, _)| Self::Mouse(*button))
                .ok_or_else(error);
        }

        if let Some(name) = strip_prefix_ignore_case(text, PAD_PREFIX) {
            let axis =
                |name: &str, positive| Some(Self::axis(SdlAxis::from_string(name)?, positive));
            let parsed = match (name.strip_suffix('+'), name.strip_suffix('-')) {
                (Some(axis_name), _) => axis(axis_name, true),
                (_, Some(axis_name)) => axis(axis_name, false),
                _ => SdlButton::from_string(name).map(Self::PadButton),
            };
            return parsed.ok_or_else(error);
        }

        // The modifiers come first, in any order.
        let mut mods = EnumSet::empty();
        let mut name = text;
        'modifiers: loop {
            for modifier in EnumSet::<Modifier>::all() {
                if let Some(rest) = strip_prefix_ignore_case(name, modifier.name())
                    .and_then(|rest| rest.strip_prefix('+'))
                    && !rest.is_empty()
                {
                    // Written twice, like "Ctrl+Ctrl+L".
                    if !mods.insert(modifier) {
                        return Err(error());
                    }
                    name = rest;
                    continue 'modifiers;
                }
            }
            break;
        }
        SdlKeycode::from_name(name)
            .map(|key| Self::Key { key, mods })
            .ok_or_else(error)
    }
}

impl Serialize for InputBinding {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for InputBinding {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// The `[input]` section: the inputs of the SNES controllers.
#[derive(Clone, PartialEq, Eq, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct InputConfig {
    /// The controller in the first port.
    #[serde(deserialize_with = "player1")]
    pub player1: PlayerInput,
    /// The controller in the second port.
    #[serde(deserialize_with = "player2")]
    pub player2: PlayerInput,
}

impl InputConfig {
    /// The inputs of `player`.
    pub fn player(&self, player: Player) -> &PlayerInput {
        match player {
            Player::One => &self.player1,
            Player::Two => &self.player2,
        }
    }

    pub fn player_mut(&mut self, player: Player) -> &mut PlayerInput {
        match player {
            Player::One => &mut self.player1,
            Player::Two => &mut self.player2,
        }
    }
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            player1: PlayerInput::default(),
            player2: PlayerInput::player2(),
        }
    }
}

/// A player, playing the SNES controller in its port.
#[derive(EnumSetType, Debug)]
pub enum Player {
    One,
    Two,
}

impl Player {
    /// Its controller port: 0 for player 1, 1 for player 2.
    pub fn port(self) -> usize {
        self as usize
    }

    /// Its name on screen: "Player 1" or "Player 2".
    pub fn label(self) -> String {
        format!("Player {}", self.port() + 1)
    }
}

/// Reads `[input.player1]`.
fn player1<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PlayerInput, D::Error> {
    read_player(deserializer, PlayerInput::default())
}

/// Reads `[input.player2]`.
fn player2<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PlayerInput, D::Error> {
    read_player(deserializer, PlayerInput::player2())
}

/// Reads a player's buttons: the buttons in the file replace their inputs in
/// `defaults`, the others keep them.
fn read_player<'de, D: Deserializer<'de>>(
    deserializer: D,
    defaults: PlayerInput,
) -> Result<PlayerInput, D::Error> {
    let mut player = defaults;
    for (button, inputs) in HashMap::<SnesButton, Vec<InputBinding>>::deserialize(deserializer)? {
        *player.inputs_mut(button) = inputs;
    }
    Ok(player)
}

/// The inputs of each button of a SNES controller. Any of a button's inputs
/// presses it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct PlayerInput {
    pub up: Vec<InputBinding>,
    pub down: Vec<InputBinding>,
    pub left: Vec<InputBinding>,
    pub right: Vec<InputBinding>,
    pub a: Vec<InputBinding>,
    pub b: Vec<InputBinding>,
    pub x: Vec<InputBinding>,
    pub y: Vec<InputBinding>,
    pub l: Vec<InputBinding>,
    pub r: Vec<InputBinding>,
    pub start: Vec<InputBinding>,
    pub select: Vec<InputBinding>,
}

impl PlayerInput {
    /// Every SNES button.
    pub const BUTTONS: [SnesButton; 12] = [
        SnesButton::Up,
        SnesButton::Down,
        SnesButton::Left,
        SnesButton::Right,
        SnesButton::A,
        SnesButton::B,
        SnesButton::X,
        SnesButton::Y,
        SnesButton::L,
        SnesButton::R,
        SnesButton::Start,
        SnesButton::Select,
    ];

    /// The inputs that press `button`.
    pub fn inputs(&self, button: SnesButton) -> &[InputBinding] {
        match button {
            SnesButton::Up => &self.up,
            SnesButton::Down => &self.down,
            SnesButton::Left => &self.left,
            SnesButton::Right => &self.right,
            SnesButton::A => &self.a,
            SnesButton::B => &self.b,
            SnesButton::X => &self.x,
            SnesButton::Y => &self.y,
            SnesButton::L => &self.l,
            SnesButton::R => &self.r,
            SnesButton::Start => &self.start,
            SnesButton::Select => &self.select,
        }
    }

    /// The inputs that press `button`, to change them.
    pub fn inputs_mut(&mut self, button: SnesButton) -> &mut Vec<InputBinding> {
        match button {
            SnesButton::Up => &mut self.up,
            SnesButton::Down => &mut self.down,
            SnesButton::Left => &mut self.left,
            SnesButton::Right => &mut self.right,
            SnesButton::A => &mut self.a,
            SnesButton::B => &mut self.b,
            SnesButton::X => &mut self.x,
            SnesButton::Y => &mut self.y,
            SnesButton::L => &mut self.l,
            SnesButton::R => &mut self.r,
            SnesButton::Start => &mut self.start,
            SnesButton::Select => &mut self.select,
        }
    }

    /// The buttons that `input` presses.
    pub fn buttons_of(&self, input: InputBinding) -> Vec<SnesButton> {
        Self::BUTTONS
            .into_iter()
            .filter(|&b| self.inputs(b).contains(&input))
            .collect()
    }

    /// The buttons that releasing `input` releases, whatever the modifiers.
    pub fn buttons_released_by(&self, input: InputBinding) -> Vec<SnesButton> {
        let input = input.without_modifiers();
        Self::BUTTONS
            .into_iter()
            .filter(|&b| self.inputs(b).iter().any(|i| i.without_modifiers() == input))
            .collect()
    }
}

impl PlayerInput {
    /// Player 2's defaults: the controller inputs of player 1, but no keys.
    pub fn player2() -> Self {
        Self::defaults(false)
    }

    /// Keyboard, if `keyboard`: arrows for the D-pad, Z = X, Q = Y, D = A,
    /// S = B, A = L, E = R, Return = Start, Right Shift = Select
    ///
    /// Controller: by position on an Xbox-style controller.
    #[rustfmt::skip]
    fn defaults(keyboard: bool) -> Self {
        use InputBinding as I;
        let pad = I::PadButton;
        let inputs = |key, pad: &[I]| -> Vec<I> {
            keyboard.then_some(I::key(key)).into_iter().chain(pad.iter().copied()).collect()
        };
        Self {
            up: inputs(SdlKeycode::Up, &[pad(SdlButton::DPadUp), I::axis(SdlAxis::LeftY, false)]),
            down: inputs(SdlKeycode::Down, &[pad(SdlButton::DPadDown), I::axis(SdlAxis::LeftY, true)]),
            left: inputs(SdlKeycode::Left, &[pad(SdlButton::DPadLeft), I::axis(SdlAxis::LeftX, false)]),
            right: inputs(SdlKeycode::Right, &[pad(SdlButton::DPadRight), I::axis(SdlAxis::LeftX, true)]),
            a: inputs(SdlKeycode::D, &[pad(SdlButton::B)]),
            b: inputs(SdlKeycode::S, &[pad(SdlButton::A)]),
            x: inputs(SdlKeycode::Z, &[pad(SdlButton::Y)]),
            y: inputs(SdlKeycode::Q, &[pad(SdlButton::X)]),
            l: inputs(SdlKeycode::A, &[pad(SdlButton::LeftShoulder)]),
            r: inputs(SdlKeycode::E, &[pad(SdlButton::RightShoulder)]),
            start: inputs(SdlKeycode::Return, &[pad(SdlButton::Start)]),
            select: inputs(SdlKeycode::RShift, &[pad(SdlButton::Back)]),
        }
    }
}

impl Default for PlayerInput {
    /// Player 1's defaults: the keyboard and a controller.
    fn default() -> Self {
        Self::defaults(true)
    }
}

/// The `[hotkeys]` section: the inputs of the menu commands. They take
/// priority over the SNES controller.
#[derive(Clone, PartialEq, Eq, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct HotkeysConfig {
    pub open_rom: Vec<InputBinding>,
    pub close_rom: Vec<InputBinding>,
    pub quit: Vec<InputBinding>,
    pub reset: Vec<InputBinding>,
    pub pause: Vec<InputBinding>,
    pub rom_info: Vec<InputBinding>,
    pub save_state: Vec<InputBinding>,
    pub load_latest_state: Vec<InputBinding>,
    pub undo_load_state: Vec<InputBinding>,
    pub save_state_window: Vec<InputBinding>,
    pub reload_config: Vec<InputBinding>,
    pub config_info: Vec<InputBinding>,
    pub settings: Vec<InputBinding>,
    pub load_plugin: Vec<InputBinding>,
    pub run_plugin: Vec<InputBinding>,
}

impl HotkeysConfig {
    /// The inputs that run `cmd`.
    pub fn inputs(&self, cmd: Command) -> &[InputBinding] {
        match cmd {
            Command::OpenRom => &self.open_rom,
            Command::CloseRom => &self.close_rom,
            Command::Quit => &self.quit,
            Command::Reset => &self.reset,
            Command::TogglePause => &self.pause,
            Command::ToggleRomInfo => &self.rom_info,
            Command::QuickSaveState => &self.save_state,
            Command::LoadLatestState => &self.load_latest_state,
            Command::UndoLoadState => &self.undo_load_state,
            Command::ChooseSaveState => &self.save_state_window,
            Command::ReloadConfig => &self.reload_config,
            Command::ToggleConfigErrors => &self.config_info,
            Command::ToggleSettings => &self.settings,
            #[cfg(feature = "plugins")]
            Command::LoadPlugin => &self.load_plugin,
            #[cfg(feature = "plugins")]
            Command::RunPluginDefault => &self.run_plugin,
        }
    }

    pub fn inputs_mut(&mut self, cmd: Command) -> &mut Vec<InputBinding> {
        match cmd {
            Command::OpenRom => &mut self.open_rom,
            Command::CloseRom => &mut self.close_rom,
            Command::Quit => &mut self.quit,
            Command::Reset => &mut self.reset,
            Command::TogglePause => &mut self.pause,
            Command::ToggleRomInfo => &mut self.rom_info,
            Command::QuickSaveState => &mut self.save_state,
            Command::LoadLatestState => &mut self.load_latest_state,
            Command::UndoLoadState => &mut self.undo_load_state,
            Command::ChooseSaveState => &mut self.save_state_window,
            Command::ReloadConfig => &mut self.reload_config,
            Command::ToggleConfigErrors => &mut self.config_info,
            Command::ToggleSettings => &mut self.settings,
            #[cfg(feature = "plugins")]
            Command::LoadPlugin => &mut self.load_plugin,
            #[cfg(feature = "plugins")]
            Command::RunPluginDefault => &mut self.run_plugin,
        }
    }

    /// The commands that `input` runs.
    pub fn commands_of(&self, input: InputBinding) -> Vec<Command> {
        Command::ALL
            .iter()
            .copied()
            .filter(|&cmd| self.inputs(cmd).contains(&input))
            .collect()
    }

    /// What the menu shows next to `cmd`: its first input, if any.
    pub fn label(&self, cmd: Command) -> Option<String> {
        self.inputs(cmd).first().map(|input| input.label())
    }
}

impl Default for HotkeysConfig {
    fn default() -> Self {
        use InputBinding as I;
        Self {
            open_rom: vec![I::key_with(SdlKeycode::L, Modifier::Ctrl)],
            close_rom: vec![I::key(SdlKeycode::Escape)],
            quit: vec![I::key_with(SdlKeycode::Q, Modifier::Ctrl)],
            reset: vec![I::key_with(SdlKeycode::R, Modifier::Ctrl)],
            pause: vec![I::key(SdlKeycode::P)],
            rom_info: vec![I::key(SdlKeycode::F1)],
            save_state: vec![I::key(SdlKeycode::F2)],
            load_latest_state: vec![I::key(SdlKeycode::F3)],
            undo_load_state: vec![I::key_with(SdlKeycode::F3, Modifier::Ctrl)],
            save_state_window: vec![I::key(SdlKeycode::F4)],
            reload_config: vec![I::key_with(SdlKeycode::T, Modifier::Ctrl)],
            config_info: vec![I::key_with(SdlKeycode::E, Modifier::Ctrl)],
            settings: vec![I::key_with(SdlKeycode::Comma, Modifier::Ctrl)],
            load_plugin: vec![I::key_with(SdlKeycode::P, Modifier::Ctrl)],
            run_plugin: vec![I::key(SdlKeycode::R)],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RSnesConfig;

    fn parse(text: &str) -> InputBinding {
        text.parse().unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn test_every_kind_of_input_parses() {
        assert_eq!(parse("D"), InputBinding::key(SdlKeycode::D));
        assert_eq!(parse("Right Shift"), InputBinding::key(SdlKeycode::RShift));
        assert_eq!(parse("Return"), InputBinding::key(SdlKeycode::Return));
        assert_eq!(parse("F2"), InputBinding::key(SdlKeycode::F2));
        assert_eq!(
            parse("Ctrl+L"),
            InputBinding::key_with(SdlKeycode::L, Modifier::Ctrl)
        );
        assert_eq!(parse("Mouse:X1"), InputBinding::Mouse(SdlMouseButton::X1));
        assert_eq!(parse("Pad:a"), InputBinding::PadButton(SdlButton::A));
        assert_eq!(
            parse("Pad:dpup"),
            InputBinding::PadButton(SdlButton::DPadUp)
        );
        assert_eq!(
            parse("Pad:leftstick"),
            InputBinding::PadButton(SdlButton::LeftStick)
        );
        assert_eq!(
            parse("Pad:leftx-"),
            InputBinding::axis(SdlAxis::LeftX, false)
        );
        assert_eq!(
            parse("Pad:righty+"),
            InputBinding::axis(SdlAxis::RightY, true)
        );
        assert_eq!(
            parse("Pad:lefttrigger+"),
            InputBinding::axis(SdlAxis::TriggerLeft, true)
        );
    }

    #[test]
    fn test_names_ignore_case() {
        assert_eq!(parse("d"), parse("D"));
        assert_eq!(parse("right shift"), parse("Right Shift"));
        assert_eq!(parse("ctrl+l"), parse("Ctrl+L"));
        assert_eq!(parse("MOUSE:left"), parse("Mouse:Left"));
        assert_eq!(parse("pad:LeftShoulder"), parse("Pad:leftshoulder"));
        assert_eq!(parse("PAD:LEFTX-"), parse("Pad:leftx-"));
    }

    #[test]
    fn test_plus_is_a_key_too() {
        assert_eq!(parse("+"), InputBinding::key(SdlKeycode::Plus));
        assert_eq!(
            parse("Ctrl++"),
            InputBinding::key_with(SdlKeycode::Plus, Modifier::Ctrl)
        );
    }

    #[test]
    fn test_unknown_inputs_are_refused() {
        for text in [
            "",
            "Foo",
            "Ctrl+",
            "Ctrl+Foo",
            "Shift+",
            "Ctrl+Shift",
            "Ctrl+Ctrl+L",
            "GUI+Foo",
            "Mouse:Thumb",
            "Pad:z",
            "Pad:leftx",
            "Pad:a+",
            "Pad:",
        ] {
            let error = text.parse::<InputBinding>().expect_err(text);
            assert!(error.to_string().contains(&format!("{text:?}")), "{error}");
        }
    }

    #[test]
    fn test_inputs_are_written_as_they_are_read() {
        let player = PlayerInput::default();
        let hotkeys = HotkeysConfig::default();
        let defaults = PlayerInput::BUTTONS
            .iter()
            .flat_map(|&button| player.inputs(button))
            .chain(Command::ALL.iter().flat_map(|&cmd| hotkeys.inputs(cmd)));
        let others = [
            InputBinding::key(SdlKeycode::D),
            InputBinding::key(SdlKeycode::RShift),
            InputBinding::key_with(SdlKeycode::L, Modifier::Ctrl),
            InputBinding::key(SdlKeycode::Plus),
            InputBinding::key_with(SdlKeycode::Plus, Modifier::Ctrl),
            InputBinding::key(SdlKeycode::LGui),
            InputBinding::key_with(SdlKeycode::RGui, EnumSet::all()),
            InputBinding::Mouse(SdlMouseButton::Middle),
            InputBinding::PadButton(SdlButton::DPadUp),
            InputBinding::axis(SdlAxis::LeftY, false),
            InputBinding::axis(SdlAxis::TriggerRight, true),
        ];
        for &input in defaults.chain(&others) {
            assert_eq!(parse(&input.to_string()), input, "{input}");
        }
    }

    #[test]
    fn test_key_names_can_be_written_from_several_threads() {
        let letters = [
            (SdlKeycode::A, "A"),
            (SdlKeycode::B, "B"),
            (SdlKeycode::C, "C"),
            (SdlKeycode::D, "D"),
        ];
        std::thread::scope(|scope| {
            for (key, name) in letters {
                scope.spawn(move || {
                    for _ in 0..2_000 {
                        assert_eq!(InputBinding::key(key).to_string(), name);
                        assert_eq!(InputBinding::key(key).label(), name);
                    }
                });
            }
        });
    }

    #[test]
    fn test_inputs_are_written_with_sdl_names() {
        let written = |text: &str| parse(text).to_string();
        assert_eq!(written("right shift"), "Right Shift");
        assert_eq!(written("ctrl+l"), "Ctrl+L");
        assert_eq!(written("PAD:DpUp"), "Pad:dpup");
        assert_eq!(written("pad:LeftY-"), "Pad:lefty-");
        assert_eq!(written("mouse:x2"), "Mouse:X2");
    }

    #[test]
    fn test_a_left_out_button_keeps_its_defaults() {
        let config: RSnesConfig = toml::from_str(
            "[input.player1]
a = [\"K\", \"Mouse:Left\"]
b = []
",
        )
        .unwrap();
        let defaults = PlayerInput::default();

        let player = &config.input.player1;
        assert_eq!(
            player.a,
            [
                InputBinding::key(SdlKeycode::K),
                InputBinding::Mouse(SdlMouseButton::Left)
            ]
        );
        assert_eq!(player.b, []);
        assert_eq!(player.up, defaults.up);
    }

    #[test]
    fn test_a_bad_input_is_a_config_error() {
        let error = toml::from_str::<RSnesConfig>(
            "[input.player1]
a = [\"Pad:q\"]
",
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("unknown input \"Pad:q\""), "{error}");

        let unknown_button = toml::from_str::<RSnesConfig>(
            "[input.player1]
turbo = []
",
        );
        assert!(unknown_button.is_err());
    }

    #[test]
    fn test_player2_has_no_default_keys() {
        let player1 = PlayerInput::default();
        let player2 = PlayerInput::player2();
        for button in PlayerInput::BUTTONS {
            let controller: Vec<_> = player1
                .inputs(button)
                .iter()
                .copied()
                .filter(|input| !matches!(input, InputBinding::Key { .. }))
                .collect();
            assert_eq!(player2.inputs(button), controller, "{button:?}");
        }
        assert_eq!(RSnesConfig::default().input.player2, player2);
    }

    #[test]
    fn test_a_left_out_player2_button_keeps_player2_defaults() {
        let config: RSnesConfig = toml::from_str(
            "[input.player2]
a = [\"K\"]
",
        )
        .unwrap();

        let player2 = &config.input.player2;
        assert_eq!(player2.a, [InputBinding::key(SdlKeycode::K)]);
        assert_eq!(player2.up, PlayerInput::player2().up);
        assert_eq!(config.input.player1, PlayerInput::default());
    }

    #[test]
    fn test_a_bad_player2_input_is_a_config_error() {
        let error = toml::from_str::<RSnesConfig>(
            "[input.player2]
a = [\"Pad:q\"]
",
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("unknown input \"Pad:q\""), "{error}");

        let unknown_button = toml::from_str::<RSnesConfig>(
            "[input.player2]
turbo = []
",
        );
        assert!(unknown_button.is_err());
    }

    #[test]
    fn test_every_button_is_found_from_its_inputs() {
        let player = PlayerInput::default();
        for button in PlayerInput::BUTTONS {
            for &input in player.inputs(button) {
                assert_eq!(player.buttons_of(input), [button]);
            }
        }
    }

    #[test]
    fn test_modifiers_are_read_in_any_order() {
        let ctrl_alt_delete =
            InputBinding::key_with(SdlKeycode::Delete, Modifier::Ctrl | Modifier::Alt);
        assert_eq!(parse("Ctrl+Alt+Delete"), ctrl_alt_delete);
        assert_eq!(parse("alt+CTRL+delete"), ctrl_alt_delete);
        assert_eq!(ctrl_alt_delete.to_string(), "Ctrl+Alt+Delete");
    }

    #[test]
    fn test_every_modifier_is_read() {
        for (text, modifier) in [
            ("Ctrl+L", Modifier::Ctrl),
            ("Shift+F2", Modifier::Shift),
            ("Alt+Return", Modifier::Alt),
            ("GUI+L", Modifier::Gui),
            ("Mode+E", Modifier::Mode),
        ] {
            let InputBinding::Key { mods, .. } = parse(text) else {
                panic!("{text} isn't a key");
            };
            assert_eq!(mods, EnumSet::only(modifier), "{text}");
        }
        assert_eq!(
            parse("ctrl+shift+alt+gui+mode+k").to_string(),
            "Ctrl+Shift+Alt+GUI+Mode+K"
        );
    }

    #[test]
    fn test_a_key_is_released_whatever_its_modifiers() {
        let player = PlayerInput {
            x: vec![parse("Ctrl+D")],
            ..PlayerInput::default()
        };
        assert_eq!(
            player.buttons_released_by(parse("D")),
            [SnesButton::A, SnesButton::X]
        );
        assert_eq!(
            player.buttons_released_by(parse("Shift+D")),
            [SnesButton::A, SnesButton::X]
        );
        assert_eq!(player.buttons_released_by(parse("Pad:b")), [SnesButton::A]);
    }

    #[test]
    fn test_labels_name_gui_after_the_os() {
        assert_eq!(parse("GUI+L").label(), format!("{GUI_LABEL}+L"));
        assert_eq!(parse("Left GUI").label(), format!("Left {GUI_LABEL}"));
        assert_eq!(parse("Right GUI").label(), format!("Right {GUI_LABEL}"));
        assert_eq!(
            parse("Ctrl+GUI+Escape").label(),
            format!("Ctrl+{GUI_LABEL}+Esc")
        );
    }

    #[test]
    fn test_labels_shorten_escape() {
        assert_eq!(parse("Escape").label(), "Esc");
        assert_eq!(parse("Ctrl+Escape").label(), "Ctrl+Esc");
        assert_eq!(parse("Ctrl+L").label(), "Ctrl+L");
    }

    #[test]
    fn test_controller_inputs_are_labelled_like_an_xbox_controller() {
        assert_eq!(parse("Pad:a").label(), "Pad A");
        assert_eq!(parse("Pad:leftshoulder").label(), "Pad LB");
        assert_eq!(parse("Pad:leftx-").label(), "Pad L-stick Left");
        assert_eq!(parse("Pad:righttrigger+").label(), "Pad RT");
        assert_eq!(parse("Mouse:X1").label(), "Mouse Back");
    }

    #[test]
    fn test_the_menu_shows_the_first_hotkey() {
        let mut hotkeys = HotkeysConfig::default();
        assert_eq!(hotkeys.label(Command::OpenRom).as_deref(), Some("Ctrl+L"));
        assert_eq!(hotkeys.label(Command::CloseRom).as_deref(), Some("Esc"));
        assert_eq!(hotkeys.label(Command::ToggleRomInfo).as_deref(), Some("F1"));

        hotkeys.pause = vec![parse("Pad:start"), parse("P")];
        assert_eq!(
            hotkeys.label(Command::TogglePause).as_deref(),
            Some("Pad Start")
        );
        hotkeys.pause = vec![];
        assert_eq!(hotkeys.label(Command::TogglePause), None);
    }

    #[test]
    fn test_a_left_out_hotkey_keeps_its_defaults() {
        let config: RSnesConfig = toml::from_str(
            "[hotkeys]
pause = []
quit = [\"Ctrl+Q\", \"Pad:guide\"]
",
        )
        .unwrap();
        let defaults = HotkeysConfig::default();

        let hotkeys = &config.hotkeys;
        assert_eq!(hotkeys.pause, []);
        assert_eq!(
            hotkeys.quit,
            [
                InputBinding::key_with(SdlKeycode::Q, Modifier::Ctrl),
                InputBinding::PadButton(SdlButton::Guide)
            ]
        );
        assert_eq!(hotkeys.open_rom, defaults.open_rom);
    }

    #[test]
    fn test_an_unknown_hotkey_is_a_config_error() {
        let unknown_hotkey = toml::from_str::<RSnesConfig>(
            "[hotkeys]
fly = []
",
        );
        assert!(unknown_hotkey.is_err());
    }

    #[test]
    fn test_every_command_is_found_from_its_default_hotkeys() {
        let hotkeys = HotkeysConfig::default();
        for &cmd in Command::ALL {
            for &input in hotkeys.inputs(cmd) {
                assert_eq!(hotkeys.commands_of(input), [cmd], "{input}");
            }
        }
    }

    #[test]
    fn test_default_hotkeys_dont_hide_default_buttons() {
        let hotkeys = HotkeysConfig::default();
        let player = PlayerInput::default();
        for button in PlayerInput::BUTTONS {
            for &input in player.inputs(button) {
                assert_eq!(hotkeys.commands_of(input), [], "{input}");
            }
        }
    }
}
