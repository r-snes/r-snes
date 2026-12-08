use crate::config::RSnesConfig;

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

/// Something the page asks for, run after the egui pass.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SettingsAction {
    /// Close the page.
    Close,
}

/// The settings page, open over the game.
pub struct SettingsPage {
    pub tab: SettingsTab,
    /// A copy of the configuration, as edited.
    pub draft: RSnesConfig,
    /// What the user asked for this frame.
    pub action: Option<SettingsAction>,
}

impl SettingsPage {
    pub fn new(draft: RSnesConfig) -> Self {
        Self {
            tab: SettingsTab::default(),
            draft,
            action: None,
        }
    }

    pub fn select_tab(&mut self, tab: SettingsTab) {
        self.tab = tab;
    }
}
