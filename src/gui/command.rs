use egui_sdl2::sdl2::keyboard::{Keycode as SdlKeycode, Mod as SdlMod};

use crate::gui::command::Command::ToggleConfigErrors;

use super::GuiFrameData;

/// A user action, reachable both from the menu bar and from a keyboard shortcut.
///
/// This is the single source of truth for shortcuts: key presses are matched
/// against [`Command::shortcut`], and the menu bar displays that same binding,
/// so the two can never drift apart. Adding an action means adding a variant
/// here, its shortcut, and its handling in `Gui::execute`.
#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub enum Command {
    /// Pick a ROM with a file dialog and load it (closes the current game).
    OpenRom,
    /// Close the current game. On the idle screen, Escape quits instead.
    CloseRom,
    /// Quit the emulator.
    Quit,
    /// Reset the running game, like the console's reset button.
    Reset,
    /// Pause or resume emulation.
    TogglePause,
    /// Show or hide the ROM information window.
    ToggleRomInfo,
    /// Save the game to the first free save slot, or over the oldest one.
    QuickSaveState,
    /// Load the most recent save slot.
    LoadLatestState,
    /// Go back to the state before the last load.
    UndoLoadState,
    /// Open the save state window, or close it if it is open.
    ChooseSaveState,
    /// Reload the configuration from the filesystem
    ReloadConfig,
    /// Show or hide the config error window.
    ToggleConfigErrors,
    /// Pick a Lua plugin with a file dialog. Only possible with no game running,
    /// since the plugin is injected when the next ROM starts.
    #[cfg(feature = "plugins")]
    LoadPlugin,
    /// Run the `default` action of the loaded plugin.
    #[cfg(feature = "plugins")]
    RunPluginDefault,
}

/// A key, optionally combined with Ctrl.
#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub struct Shortcut {
    ctrl: bool,
    key: SdlKeycode,
}

impl Shortcut {
    const fn plain(key: SdlKeycode) -> Self {
        Self { ctrl: false, key }
    }

    const fn ctrl(key: SdlKeycode) -> Self {
        Self { ctrl: true, key }
    }

    /// Whether this key press triggers the shortcut. Ctrl must match exactly
    /// and Alt must be released, so e.g. Ctrl+R doesn't trigger R.
    pub fn matches(self, key: SdlKeycode, keymod: SdlMod) -> bool {
        let ctrl = keymod.intersects(SdlMod::LCTRLMOD | SdlMod::RCTRLMOD);
        let alt = keymod.intersects(SdlMod::LALTMOD | SdlMod::RALTMOD);
        key == self.key && ctrl == self.ctrl && !alt
    }

    /// Human-readable form shown next to menu entries, e.g. `Ctrl+L`.
    pub fn label(self) -> String {
        let key = match self.key {
            SdlKeycode::Escape => "Esc".to_owned(),
            key => key.name(),
        };
        if self.ctrl {
            format!("Ctrl+{key}")
        } else {
            key
        }
    }
}

impl Command {
    /// Every command, in the order shortcuts are matched.
    pub const ALL: &[Command] = &[
        Command::OpenRom,
        Command::CloseRom,
        Command::Quit,
        Command::Reset,
        Command::TogglePause,
        Command::ToggleRomInfo,
        Command::QuickSaveState,
        Command::LoadLatestState,
        Command::UndoLoadState,
        Command::ChooseSaveState,
        Command::ToggleConfigErrors,
        Command::ReloadConfig,
        #[cfg(feature = "plugins")]
        Command::LoadPlugin,
        #[cfg(feature = "plugins")]
        Command::RunPluginDefault,
    ];

    pub fn shortcut(self) -> Shortcut {
        match self {
            Command::OpenRom => Shortcut::ctrl(SdlKeycode::L),
            Command::CloseRom => Shortcut::plain(SdlKeycode::Escape),
            Command::Quit => Shortcut::ctrl(SdlKeycode::Q),
            Command::Reset => Shortcut::ctrl(SdlKeycode::R),
            Command::TogglePause => Shortcut::plain(SdlKeycode::P),
            Command::ToggleRomInfo => Shortcut::plain(SdlKeycode::F1),
            Command::QuickSaveState => Shortcut::plain(SdlKeycode::F2),
            Command::LoadLatestState => Shortcut::plain(SdlKeycode::F3),
            Command::UndoLoadState => Shortcut::ctrl(SdlKeycode::F3),
            Command::ChooseSaveState => Shortcut::plain(SdlKeycode::F4),
            Command::ReloadConfig => Shortcut::ctrl(SdlKeycode::T),
            Command::ToggleConfigErrors => Shortcut::ctrl(SdlKeycode::E),
            #[cfg(feature = "plugins")]
            Command::LoadPlugin => Shortcut::ctrl(SdlKeycode::P),
            #[cfg(feature = "plugins")]
            Command::RunPluginDefault => Shortcut::plain(SdlKeycode::R),
        }
    }

    /// The command bound to this key press, if any.
    pub fn from_key(key: SdlKeycode, keymod: SdlMod) -> Option<Command> {
        Self::ALL
            .iter()
            .copied()
            .find(|cmd| cmd.shortcut().matches(key, keymod))
    }

    /// Whether the command makes sense in the current state. The menu greys
    /// out disabled entries; the same check filters keyboard shortcuts.
    pub fn is_enabled(self, data: &GuiFrameData) -> bool {
        let rom_loaded = data.rom_info.is_some();
        match self {
            Command::OpenRom | Command::Quit => true,
            Command::CloseRom
            | Command::Reset
            | Command::TogglePause
            | Command::ToggleRomInfo
            | Command::QuickSaveState
            | Command::LoadLatestState
            | Command::UndoLoadState
            | Command::ChooseSaveState => rom_loaded,

            // we allow the user to open the config error box even when there's no error
            // so that they can see the "Config file OK" message
            ToggleConfigErrors => true,

            Command::ReloadConfig => true,
            #[cfg(feature = "plugins")]
            Command::LoadPlugin => !rom_loaded,
            #[cfg(feature = "plugins")]
            Command::RunPluginDefault => data.plugin_loaded,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_are_unique() {
        for (i, a) in Command::ALL.iter().enumerate() {
            for b in &Command::ALL[i + 1..] {
                assert_ne!(
                    a.shortcut(),
                    b.shortcut(),
                    "{a:?} and {b:?} share a shortcut"
                );
            }
        }
    }

    #[test]
    fn every_command_is_reachable_from_its_shortcut() {
        for &cmd in Command::ALL {
            let Shortcut { ctrl, key } = cmd.shortcut();
            let keymod = if ctrl {
                SdlMod::LCTRLMOD
            } else {
                SdlMod::NOMOD
            };
            assert_eq!(Command::from_key(key, keymod), Some(cmd));
        }
    }

    #[test]
    fn modifiers_must_match_exactly() {
        assert_eq!(Command::from_key(SdlKeycode::L, SdlMod::NOMOD), None);
        assert_eq!(
            Command::from_key(SdlKeycode::L, SdlMod::RCTRLMOD),
            Some(Command::OpenRom)
        );
        assert_eq!(
            Command::from_key(SdlKeycode::L, SdlMod::LCTRLMOD | SdlMod::LALTMOD),
            None
        );
        assert_eq!(
            Command::from_key(SdlKeycode::P, SdlMod::NOMOD),
            Some(Command::TogglePause)
        );
    }

    #[test]
    fn ctrl_r_maps_to_reset_instead_of_plugin_action() {
        assert_eq!(
            Command::from_key(SdlKeycode::R, SdlMod::LCTRLMOD),
            Some(Command::Reset)
        );
        assert_eq!(
            Command::from_key(SdlKeycode::R, SdlMod::RCTRLMOD),
            Some(Command::Reset)
        );
        #[cfg(feature = "plugins")]
        assert_eq!(
            Command::from_key(SdlKeycode::R, SdlMod::NOMOD),
            Some(Command::RunPluginDefault)
        );
    }

    #[test]
    fn labels_are_readable() {
        assert_eq!(Command::OpenRom.shortcut().label(), "Ctrl+L");
        assert_eq!(Command::CloseRom.shortcut().label(), "Esc");
        assert_eq!(Command::ToggleRomInfo.shortcut().label(), "F1");
    }

    #[test]
    fn rom_only_commands_are_disabled_when_idle() {
        let idle = GuiFrameData::default();
        assert!(!Command::CloseRom.is_enabled(&idle));
        assert!(!Command::Reset.is_enabled(&idle));
        assert!(!Command::TogglePause.is_enabled(&idle));
        assert!(!Command::ToggleRomInfo.is_enabled(&idle));
        assert!(!Command::QuickSaveState.is_enabled(&idle));
        assert!(!Command::LoadLatestState.is_enabled(&idle));
        assert!(!Command::UndoLoadState.is_enabled(&idle));
        assert!(!Command::ChooseSaveState.is_enabled(&idle));
        assert!(Command::OpenRom.is_enabled(&idle));
    }

    #[test]
    fn f3_loads_the_latest_state_and_ctrl_f3_undoes_a_load() {
        assert_eq!(
            Command::from_key(SdlKeycode::F3, SdlMod::NOMOD),
            Some(Command::LoadLatestState)
        );
        assert_eq!(
            Command::from_key(SdlKeycode::F3, SdlMod::RCTRLMOD),
            Some(Command::UndoLoadState)
        );
    }
}
