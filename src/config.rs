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

#[derive(Default, Deserialize)]
#[cfg_attr(test, derive(PartialEq, Debug))]
#[serde(deny_unknown_fields, default)]
pub struct RSnesConfig {
    /// simpler general options
    pub general: GeneralConfig,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(PartialEq, Debug))]
#[serde(deny_unknown_fields, default)]
pub struct GeneralConfig {
    #[serde(default = "gui_context_default_values")]
    pub pause_when: EnumSet<GuiContext>,

    /// How long notifications stay on screen, as a multiple of their default
    /// duration: 2.0 keeps them twice as long, 0.5 half as long.
    #[serde(deserialize_with = "deserialize_duration_multiplier")]
    pub notification_duration_multiplier: f32,
}
impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            pause_when: gui_context_default_values(),
            notification_duration_multiplier: 1.0,
        }
    }
}

/// Reads a duration multiplier, which has to be a finite, non-negative number.
fn deserialize_duration_multiplier<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = f32::deserialize(deserializer)?;
    if value.is_finite() && value >= 0.0 {
        Ok(value)
    } else {
        Err(serde::de::Error::custom(format!(
            "expected a finite, non-negative number, got {value}"
        )))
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
    fn parse_notification_duration_multiplier() {
        let parse = |src| {
            toml::de::from_str::<RSnesConfig>(src)
                .map(|cfg| cfg.general.notification_duration_multiplier)
        };

        assert_eq!(parse(""), Ok(1.0));
        assert_eq!(
            parse("general.notification_duration_multiplier = 2.5"),
            Ok(2.5)
        );
        assert_eq!(
            parse("general.notification_duration_multiplier = 0.0"),
            Ok(0.0)
        );
        assert_eq!(
            parse("general.notification_duration_multiplier = 3"),
            Ok(3.0)
        );
    }

    #[test]
    fn reject_invalid_notification_duration_multiplier() {
        for value in ["-1.0", "nan", "inf", "\"long\""] {
            assert!(
                toml::de::from_str::<RSnesConfig>(&format!(
                    "general.notification_duration_multiplier = {value}"
                ))
                .is_err(),
                "{value} should be rejected"
            );
        }
    }

    #[test]
    fn empty_general_tab() {
        assert_eq!(
            toml::de::from_str::<RSnesConfig>("[general]\n").unwrap(),
            Default::default(),
        );
    }
}
