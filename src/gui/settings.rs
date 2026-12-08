use super::SnesButton;
use crate::config::RSnesConfig;
use crate::config::input::{InputBinding, Player};

/// A section of the settings page, picked in its top bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SettingsTab {
    #[default]
    General,
    Input,
    Hotkeys,
}

impl SettingsTab {
    /// Every tab, in the order of the top bar.
    pub const ALL: [SettingsTab; 3] = [
        SettingsTab::General,
        SettingsTab::Input,
        SettingsTab::Hotkeys,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SettingsTab::General => "General",
            SettingsTab::Input => "Input",
            SettingsTab::Hotkeys => "Hotkeys",
        }
    }
}

/// The name of `button` in the input tab.
pub fn button_label(button: SnesButton) -> &'static str {
    match button {
        SnesButton::Up => "Up",
        SnesButton::Down => "Down",
        SnesButton::Left => "Left",
        SnesButton::Right => "Right",
        SnesButton::A => "A",
        SnesButton::B => "B",
        SnesButton::X => "X",
        SnesButton::Y => "Y",
        SnesButton::L => "L",
        SnesButton::R => "R",
        SnesButton::Start => "Start",
        SnesButton::Select => "Select",
    }
}

/// What a row of the page binds inputs to: a button of a player's SNES
/// controller.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BindTarget {
    pub player: Player,
    pub button: SnesButton,
}

impl BindTarget {
    /// The inputs bound to it in `config`.
    pub fn inputs(self, config: &RSnesConfig) -> &[InputBinding] {
        config.input.player(self.player).inputs(self.button)
    }

    pub fn inputs_mut(self, config: &mut RSnesConfig) -> &mut Vec<InputBinding> {
        config.input.player_mut(self.player).inputs_mut(self.button)
    }
}

/// Something the page asks for, run after the egui pass.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SettingsAction {
    /// Close the page.
    Close,
}

/// The settings page, open over the game.
pub struct SettingsPage {
    pub tab: SettingsTab,
    /// The player shown in the input tab.
    pub player: Player,
    /// A copy of the configuration, as edited.
    pub draft: RSnesConfig,
    /// What the user asked for this frame.
    pub action: Option<SettingsAction>,
}

impl SettingsPage {
    pub fn new(draft: RSnesConfig) -> Self {
        Self {
            tab: SettingsTab::default(),
            player: Player::One,
            draft,
            action: None,
        }
    }

    pub fn select_tab(&mut self, tab: SettingsTab) {
        self.tab = tab;
    }

    pub fn select_player(&mut self, player: Player) {
        self.player = player;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_button_target_edits_the_inputs_of_its_player() {
        let mut config = RSnesConfig::default();
        let p2_a = BindTarget {
            player: Player::Two,
            button: SnesButton::A,
        };
        assert_eq!(p2_a.inputs(&config), config.input.player2.a);

        p2_a.inputs_mut(&mut config).clear();

        assert_eq!(config.input.player2.a, []);
        assert_ne!(config.input.player1.a, []);
    }
}
