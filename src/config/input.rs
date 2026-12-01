//! Keybinds: the inputs the configuration file can bind to an action, and
//! how they are written there.
//!
//! An input is written as a string, like "D", "Ctrl+L", "Mouse:Left",
//! "Pad:a" or "Pad:leftx-" (see [`InputBinding`]).

use std::fmt;
use std::str::FromStr;

use egui_sdl2::sdl2;
use sdl2::controller::{Axis, Button as PadButton};
use sdl2::keyboard::Keycode;
use sdl2::mouse::MouseButton;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A host input that can trigger an action.
///
/// Written in the configuration file as a string (see [`FromStr`]):
/// - a key, by its SDL name, optionally with Ctrl: "D", "Right Shift", "Ctrl+L";
/// - a mouse button: "Mouse:Left", "Mouse:Middle", "Mouse:Right", "Mouse:X1", "Mouse:X2";
/// - a controller button, by its SDL name: "Pad:a", "Pad:dpup", "Pad:leftshoulder";
/// - a stick or trigger pushed one way, by its SDL axis name and a sign:
///   "Pad:leftx-", "Pad:lefty+", "Pad:righttrigger+".
///
/// Names are case-insensitive.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum InputBinding {
    /// A keyboard key, pressed with Ctrl held if `ctrl`, without otherwise.
    Key {
        key: Keycode,
        ctrl: bool,
    },
    Mouse(MouseButton),
    PadButton(PadButton),
    /// A stick or trigger pushed past the deadzone.
    PadAxis {
        axis: Axis,
        positive: bool,
    },
}

impl InputBinding {
    /// A key pressed without Ctrl.
    pub const fn key(key: Keycode) -> Self {
        Self::Key { key, ctrl: false }
    }

    /// A key pressed with Ctrl.
    pub const fn ctrl(key: Keycode) -> Self {
        Self::Key { key, ctrl: true }
    }

    /// A stick or trigger pushed towards `positive` or negative values.
    pub const fn axis(axis: Axis, positive: bool) -> Self {
        Self::PadAxis { axis, positive }
    }
}

const CTRL_PREFIX: &str = "Ctrl+";
const MOUSE_PREFIX: &str = "Mouse:";
const PAD_PREFIX: &str = "Pad:";

/// The mouse buttons, with their names in the configuration file.
const MOUSE_BUTTONS: [(MouseButton, &str); 5] = [
    (MouseButton::Left, "Left"),
    (MouseButton::Middle, "Middle"),
    (MouseButton::Right, "Right"),
    (MouseButton::X1, "X1"),
    (MouseButton::X2, "X2"),
];

/// `text` without `prefix`, ignoring case. `None` if it doesn't start with it.
fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &text[prefix.len()..])
}

impl fmt::Display for InputBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Key { key, ctrl } => {
                let ctrl = if ctrl { CTRL_PREFIX } else { "" };
                write!(f, "{ctrl}{}", key.name())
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
            let axis = |name: &str, positive| Some(Self::axis(Axis::from_string(name)?, positive));
            let parsed = match (name.strip_suffix('+'), name.strip_suffix('-')) {
                (Some(axis_name), _) => axis(axis_name, true),
                (_, Some(axis_name)) => axis(axis_name, false),
                _ => PadButton::from_string(name).map(Self::PadButton),
            };
            return parsed.ok_or_else(error);
        }

        // "Ctrl++" is Ctrl with the + key, but "+" alone is the + key.
        let (name, ctrl) = match strip_prefix_ignore_case(text, CTRL_PREFIX) {
            Some(name) if !name.is_empty() => (name, true),
            _ => (text, false),
        };
        Keycode::from_name(name)
            .map(|key| Self::Key { key, ctrl })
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> InputBinding {
        text.parse().unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn every_kind_of_input_parses() {
        assert_eq!(parse("D"), InputBinding::key(Keycode::D));
        assert_eq!(parse("Right Shift"), InputBinding::key(Keycode::RShift));
        assert_eq!(parse("Return"), InputBinding::key(Keycode::Return));
        assert_eq!(parse("F2"), InputBinding::key(Keycode::F2));
        assert_eq!(parse("Ctrl+L"), InputBinding::ctrl(Keycode::L));
        assert_eq!(parse("Mouse:X1"), InputBinding::Mouse(MouseButton::X1));
        assert_eq!(parse("Pad:a"), InputBinding::PadButton(PadButton::A));
        assert_eq!(
            parse("Pad:dpup"),
            InputBinding::PadButton(PadButton::DPadUp)
        );
        assert_eq!(
            parse("Pad:leftstick"),
            InputBinding::PadButton(PadButton::LeftStick)
        );
        assert_eq!(parse("Pad:leftx-"), InputBinding::axis(Axis::LeftX, false));
        assert_eq!(parse("Pad:righty+"), InputBinding::axis(Axis::RightY, true));
        assert_eq!(
            parse("Pad:lefttrigger+"),
            InputBinding::axis(Axis::TriggerLeft, true)
        );
    }

    #[test]
    fn names_ignore_case() {
        assert_eq!(parse("d"), parse("D"));
        assert_eq!(parse("right shift"), parse("Right Shift"));
        assert_eq!(parse("ctrl+l"), parse("Ctrl+L"));
        assert_eq!(parse("MOUSE:left"), parse("Mouse:Left"));
        assert_eq!(parse("pad:LeftShoulder"), parse("Pad:leftshoulder"));
        assert_eq!(parse("PAD:LEFTX-"), parse("Pad:leftx-"));
    }

    #[test]
    fn plus_is_a_key_too() {
        assert_eq!(parse("+"), InputBinding::key(Keycode::Plus));
        assert_eq!(parse("Ctrl++"), InputBinding::ctrl(Keycode::Plus));
    }

    #[test]
    fn unknown_inputs_are_refused() {
        for text in [
            "",
            "Foo",
            "Ctrl+",
            "Ctrl+Foo",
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
    fn inputs_are_written_as_they_are_read() {
        for input in [
            InputBinding::key(Keycode::D),
            InputBinding::key(Keycode::RShift),
            InputBinding::ctrl(Keycode::L),
            InputBinding::key(Keycode::Plus),
            InputBinding::ctrl(Keycode::Plus),
            InputBinding::Mouse(MouseButton::Middle),
            InputBinding::PadButton(PadButton::DPadUp),
            InputBinding::axis(Axis::LeftY, false),
            InputBinding::axis(Axis::TriggerRight, true),
        ] {
            assert_eq!(parse(&input.to_string()), input, "{input}");
        }
    }

    #[test]
    fn inputs_are_written_with_sdl_names() {
        let written = |text: &str| parse(text).to_string();
        assert_eq!(written("right shift"), "Right Shift");
        assert_eq!(written("ctrl+l"), "Ctrl+L");
        assert_eq!(written("PAD:DpUp"), "Pad:dpup");
        assert_eq!(written("pad:LeftY-"), "Pad:lefty-");
        assert_eq!(written("mouse:x2"), "Mouse:X2");
    }

    #[test]
    fn inputs_are_read_from_toml_strings() {
        #[derive(Deserialize)]
        struct Binds {
            inputs: Vec<InputBinding>,
        }
        let binds: Binds = toml::from_str("inputs = [\"Ctrl+L\", \"Pad:a\"]").unwrap();
        assert_eq!(
            binds.inputs,
            [
                InputBinding::ctrl(Keycode::L),
                InputBinding::PadButton(PadButton::A)
            ]
        );

        let error = toml::from_str::<Binds>("inputs = [\"Pad:q\"]")
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("unknown input \"Pad:q\""), "{error}");
    }
}
