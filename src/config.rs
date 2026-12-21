pub mod input;
pub mod update;

use common::atomic_write::write_atomic;
use enumset::{EnumSet, EnumSetType, enum_set};
use serde::{Deserialize, Serialize};
use std::{
    fmt::Debug,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct LoadedConfig {
    pub config: RSnesConfig,
    pub path: Option<PathBuf>,
    pub error: Option<ConfigLoadError>,
}

impl LoadedConfig {
    pub fn load(path: Option<PathBuf>) -> Self {
        match self::read_config(path.as_ref()) {
            Ok(config) => Self {
                config,
                path,
                error: None,
            },
            Err(error) => Self {
                config: Default::default(),
                path,
                error: Some(error),
            },
        }
    }

    pub fn reload(&self) -> Self {
        Self::load(self.path.clone())
    }

    /// The error that kept the file from loading, unless it just doesn't
    /// exist yet.
    pub fn problem(&self) -> Option<&ConfigLoadError> {
        self.error.as_ref().filter(|e| !e.is_missing_file())
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct RSnesConfig {
    /// simpler general options
    pub general: GeneralConfig,
    /// the inputs of the SNES controllers
    pub input: input::InputConfig,
    /// the inputs of the menu commands
    pub hotkeys: input::HotkeysConfig,
}

#[derive(Clone, PartialEq, Eq, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct GeneralConfig {
    #[serde(default = "gui_context_default_values")]
    pub pause_when: EnumSet<GuiContext>,
}
impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            pause_when: gui_context_default_values(),
        }
    }
}

fn gui_context_default_values() -> EnumSet<GuiContext> {
    enum_set!(
        GuiContext::Navbar |
        GuiContext::PermRequest |
        GuiContext::RomInfo |
        GuiContext::ErrorPopup |
        GuiContext::SaveState |
        GuiContext::Settings |
    )
}

#[derive(Deserialize, Serialize, EnumSetType, Debug)]
#[serde(rename_all = "snake_case")]
#[enumset(serialize_repr = "list")]
pub enum GuiContext {
    Navbar,
    PermRequest,
    ErrorPopup,
    RomInfo,
    SaveState,
    /// Called config_info before the settings page replaced the config window.
    #[serde(alias = "config_info")]
    Settings,
}

#[derive(Debug)]
pub enum ConfigLoadError {
    NoConfigPath,
    IoError(std::io::Error, PathBuf),
    TomlError(toml::de::Error, PathBuf),
}

impl ConfigLoadError {
    /// Whether the file doesn't exist yet.
    pub fn is_missing_file(&self) -> bool {
        matches!(self, Self::IoError(e, _) if e.kind() == std::io::ErrorKind::NotFound)
    }
}

impl std::fmt::Display for ConfigLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoConfigPath => write!(f, "Failed to resolve a system-specific config folder"),
            Self::IoError(_, path) => write!(f, "Failed to open config file {path:?} for reading"),
            Self::TomlError(_, path) => write!(
                f,
                "Failed to deserialize config file {path:?} as an RSnesConfig"
            ),
        }
    }
}
impl std::error::Error for ConfigLoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NoConfigPath => None,
            Self::IoError(e, _) => Some(e),
            Self::TomlError(e, _) => Some(e),
        }
    }
}

#[derive(Debug)]
pub enum ConfigSaveError {
    NoConfigPath,
    IoError(std::io::Error, PathBuf),
    TomlError(toml::ser::Error),
}

impl std::fmt::Display for ConfigSaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoConfigPath => write!(f, "Failed to resolve a system-specific config folder"),
            Self::IoError(_, path) => write!(f, "Failed to write config file {path:?}"),
            Self::TomlError(_) => write!(f, "Failed to serialize the config as TOML"),
        }
    }
}
impl std::error::Error for ConfigSaveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NoConfigPath => None,
            Self::IoError(e, _) => Some(e),
            Self::TomlError(e) => Some(e),
        }
    }
}

pub fn config_path() -> Option<PathBuf> {
    Some(
        directories::ProjectDirs::from("", "", "r-snes")?
            .config_dir()
            .join("r-snes_config.toml"),
    )
}

pub fn read_config(path: Option<impl AsRef<Path>>) -> Result<RSnesConfig, ConfigLoadError> {
    let path = path.ok_or(ConfigLoadError::NoConfigPath)?;
    let contents = std::fs::read(&path)
        .map_err(|e| ConfigLoadError::IoError(e, path.as_ref().to_path_buf()))?;
    let cfg = toml::de::from_slice(&contents)
        .map_err(|e| ConfigLoadError::TomlError(e, path.as_ref().to_path_buf()))?;

    Ok(cfg)
}

/// Writes the file at `path` with `config`, creating its folder if needed.
pub fn write_config(
    path: Option<impl AsRef<Path>>,
    config: &RSnesConfig,
) -> Result<(), ConfigSaveError> {
    let path = path.ok_or(ConfigSaveError::NoConfigPath)?;
    let path = path.as_ref();
    let io_error = |e| ConfigSaveError::IoError(e, path.to_path_buf());
    let old = std::fs::read_to_string(path).ok();
    let contents =
        update::updated_text(old.as_deref(), config).map_err(ConfigSaveError::TomlError)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io_error)?;
    }
    write_atomic(path, contents.as_bytes()).map_err(io_error)
}

#[cfg(test)]
mod test {
    #![expect(clippy::needless_update, reason = "used for forward compatibility")]
    use super::*;

    #[test]
    fn empty_config_parses_default_values() {
        assert_eq!(
            toml::de::from_str::<RSnesConfig>(""),
            Ok(Default::default())
        )
    }

    #[test]
    fn parse_pause_when() {
        assert_eq!(
            toml::de::from_str::<RSnesConfig>("general.pause_when = [\"navbar\"]"),
            Ok(RSnesConfig {
                general: GeneralConfig {
                    pause_when: enum_set![GuiContext::Navbar],
                    ..Default::default()
                },
                ..Default::default()
            })
        );
        assert_eq!(
            toml::de::from_str::<RSnesConfig>("general.pause_when = []"),
            Ok(RSnesConfig {
                general: GeneralConfig {
                    pause_when: enum_set![],
                    ..Default::default()
                },
                ..Default::default()
            })
        );
        assert_eq!(
            toml::de::from_str::<RSnesConfig>("general.pause_when = [\"navbar\", \"error_popup\"]"),
            Ok(RSnesConfig {
                general: GeneralConfig {
                    pause_when: enum_set![GuiContext::Navbar | GuiContext::ErrorPopup],
                    ..Default::default()
                },
                ..Default::default()
            })
        );
    }

    #[test]
    fn fail_on_unexpected_field() {
        assert!(toml::de::from_str::<RSnesConfig>("non_existent_option = 3").is_err())
    }

    #[test]
    fn default_config_equals_empty() {
        assert_eq!(
            toml::de::from_str::<RSnesConfig>(crate::assets::DEFAULT_CONFIG_FILE).unwrap(),
            toml::de::from_str::<RSnesConfig>("").unwrap(),
        )
    }

    #[test]
    fn default_config_contains_the_correct_version() {
        let current_version = env!("CARGO_PKG_VERSION");
        assert!(
            crate::assets::DEFAULT_CONFIG_FILE.contains(current_version),
            "Default config file doesn't contain the current version number ({current_version})"
        )
    }

    #[test]
    fn test_a_written_config_reads_back_the_same() {
        use crate::config::input::{InputBinding, Modifier, Player};
        use crate::gui::SnesButton;
        use sdl2::keyboard::Keycode as SdlKeycode;

        let mut config = RSnesConfig::default();
        config.general.pause_when = enum_set![GuiContext::RomInfo];
        *config.input.player_mut(Player::Two).inputs_mut(SnesButton::A) =
            vec![InputBinding::key_with(SdlKeycode::K, Modifier::Shift)];
        config.hotkeys.quit.clear();

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("missing folder").join("r-snes_config.toml");
        write_config(Some(&path), &config).unwrap();
        assert_eq!(read_config(Some(&path)).unwrap(), config);
    }

    #[test]
    fn test_writing_without_a_path_fails() {
        assert!(matches!(
            write_config(None::<PathBuf>, &RSnesConfig::default()),
            Err(ConfigSaveError::NoConfigPath)
        ));
    }

    #[test]
    fn test_the_settings_pause_the_game_by_default() {
        let pause_when = RSnesConfig::default().general.pause_when;
        assert!(pause_when.contains(GuiContext::Settings));
    }

    #[test]
    fn test_config_info_is_read_as_settings() {
        let config = toml::de::from_str::<RSnesConfig>("general.pause_when = [\"config_info\"]");
        assert_eq!(
            config.unwrap().general.pause_when,
            enum_set![GuiContext::Settings]
        );
    }

    #[test]
    fn empty_general_tab() {
        assert_eq!(
            toml::de::from_str::<RSnesConfig>("[general]\n").unwrap(),
            Default::default(),
        );
    }
}
