use crate::gui::command::Command::ToggleConfigErrors;

use super::GuiFrameData;

/// A user action, reachable both from the menu bar and from its hotkeys.
///
/// The hotkeys come from the `[hotkeys]` section of the configuration (see
/// [`crate::config::input::HotkeysConfig`]), and the menu bar shows the first
/// one of each command. Adding an action means adding a variant here, its
/// hotkeys in `HotkeysConfig`, and its handling in `Gui::execute`.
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
    /// Open the settings page, or close it if it is open.
    ToggleSettings,
    /// Pick a Lua plugin with a file dialog. Only possible with no game running,
    /// since the plugin is injected when the next ROM starts.
    #[cfg(feature = "plugins")]
    LoadPlugin,
    /// Run the `default` action of the loaded plugin.
    #[cfg(feature = "plugins")]
    RunPluginDefault,
}

impl Command {
    /// Every command.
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
        Command::ToggleSettings,
        #[cfg(feature = "plugins")]
        Command::LoadPlugin,
        #[cfg(feature = "plugins")]
        Command::RunPluginDefault,
    ];

    /// Its name in the hotkeys tab of the settings page.
    pub fn description(self) -> &'static str {
        match self {
            Command::OpenRom => "Open ROM",
            Command::CloseRom => "Close ROM / close windows",
            Command::Quit => "Quit",
            Command::Reset => "Reset",
            Command::TogglePause => "Pause / resume",
            Command::ToggleRomInfo => "ROM information",
            Command::QuickSaveState => "Save state",
            Command::LoadLatestState => "Load latest state",
            Command::UndoLoadState => "Undo load",
            Command::ChooseSaveState => "Save state window",
            Command::ReloadConfig => "Reload configuration file",
            Command::ToggleConfigErrors => "Config info window",
            Command::ToggleSettings => "Settings",
            #[cfg(feature = "plugins")]
            Command::LoadPlugin => "Load plugin",
            #[cfg(feature = "plugins")]
            Command::RunPluginDefault => "Run plugin action",
        }
    }

    /// Whether the command makes sense in the current state. The menu greys
    /// out disabled entries; the same check filters hotkeys.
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

            Command::ReloadConfig | Command::ToggleSettings => true,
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
}
