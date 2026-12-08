pub mod input;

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
}

#[derive(Clone, Default, Deserialize)]
#[cfg_attr(test, derive(PartialEq, Eq, Debug))]
#[serde(deny_unknown_fields, default)]
pub struct RSnesConfig {
    /// simpler general options
    pub general: GeneralConfig,
    /// the inputs of the SNES controllers
    pub input: input::InputConfig,
    /// the inputs of the menu commands
    pub hotkeys: input::HotkeysConfig,
}

#[derive(Clone, Deserialize)]
#[cfg_attr(test, derive(PartialEq, Eq, Debug))]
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
        GuiContext::ConfigInfo |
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
    ConfigInfo,
}

#[derive(Debug)]
pub enum ConfigLoadError {
    NoConfigPath,
    IoError(std::io::Error, PathBuf),
    TomlError(toml::de::Error, PathBuf),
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
    fn empty_general_tab() {
        assert_eq!(
            toml::de::from_str::<RSnesConfig>("[general]\n").unwrap(),
            Default::default(),
        );
    }
}
