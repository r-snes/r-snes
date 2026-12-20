use egui_sdl2::sdl2;
use enumset::EnumSet;
use sdl2::event::Event as SdlEvent;
use sdl2::keyboard::Keycode as SdlKeycode;

use super::SnesButton;
use super::command::Command;
use super::input::{STICK_DEADZONE, held_modifiers, is_modifier_key};
use crate::config::input::{InputBinding, Player, PlayerInput};
use crate::config::{LoadedConfig, RSnesConfig};

/// A section of the settings page, picked in its top bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SettingsTab {
    #[default]
    General,
    Input,
    Hotkeys,
    About,
}

impl SettingsTab {
    /// Every tab, in the order of the top bar.
    pub const ALL: [SettingsTab; 4] = [
        SettingsTab::General,
        SettingsTab::Input,
        SettingsTab::Hotkeys,
        SettingsTab::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SettingsTab::General => "General",
            SettingsTab::Input => "Input",
            SettingsTab::Hotkeys => "Hotkeys",
            SettingsTab::About => "About",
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

/// What a row of the page binds inputs to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BindTarget {
    /// A button of a player's SNES controller.
    Button {
        player: Player,
        button: SnesButton,
    },
    Hotkey(Command),
}

impl BindTarget {
    /// Every target: the buttons of each player, then the hotkeys.
    fn all() -> impl Iterator<Item = BindTarget> {
        let buttons = EnumSet::<Player>::all().iter().flat_map(|player| {
            PlayerInput::BUTTONS
                .into_iter()
                .map(move |button| BindTarget::Button { player, button })
        });
        buttons.chain(Command::ALL.iter().map(|&cmd| BindTarget::Hotkey(cmd)))
    }

    /// The player of a SNES button, `None` for a hotkey.
    pub fn player(self) -> Option<Player> {
        match self {
            BindTarget::Button { player, .. } => Some(player),
            BindTarget::Hotkey(_) => None,
        }
    }

    /// Its name in conflict tooltips, like Player 2 A or Hotkey "Pause / resume".
    pub fn label(self) -> String {
        match self {
            BindTarget::Button { player, button } => {
                format!("{} {}", player.label(), button_label(button))
            }
            BindTarget::Hotkey(cmd) => format!("Hotkey \"{}\"", cmd.description()),
        }
    }

    /// The inputs bound to it in `config`.
    pub fn inputs(self, config: &RSnesConfig) -> &[InputBinding] {
        match self {
            BindTarget::Button { player, button } => config.input.player(player).inputs(button),
            BindTarget::Hotkey(cmd) => config.hotkeys.inputs(cmd),
        }
    }

    #[rustfmt::skip]
    pub fn inputs_mut(self, config: &mut RSnesConfig) -> &mut Vec<InputBinding> {
        match self {
            BindTarget::Button { player, button } => config.input.player_mut(player).inputs_mut(button),
            BindTarget::Hotkey(cmd) => config.hotkeys.inputs_mut(cmd),
        }
    }

    /// The other targets that `input` also triggers in `config`.
    ///
    /// A controller plays a single player, so the controller inputs of two
    /// players never clash. A hotkey's controller input works from any
    /// controller, so it clashes with every player.
    pub fn conflicts(self, config: &RSnesConfig, input: InputBinding) -> Vec<BindTarget> {
        Self::all()
            .filter(|&other| other != self && other.inputs(config).contains(&input))
            .filter(|&other| match (self.player(), other.player()) {
                (Some(p), Some(q)) => !input.is_pad() || p == q,
                _ => true,
            })
            .collect()
    }
}

/// What a captured input does to the row it is captured for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BindMode {
    /// Becomes the row's only input.
    Replace,
    /// Adds to the row's inputs.
    Add,
}

/// A row waiting for the user to press the input to bind. Only Escape can cancel it.
#[derive(Clone, Debug)]
pub struct Listening {
    pub target: BindTarget,
    pub mode: BindMode,
    /// The modifier key pressed last. Is bound alone if released first.
    pub modifier: Option<SdlKeycode>,
}

impl Listening {
    pub fn new(target: BindTarget, mode: BindMode) -> Self {
        Self {
            target,
            mode,
            modifier: None,
        }
    }

    /// What `event` means to the row.
    ///
    /// A key is bound with the modifiers held. A modifier key waits for the
    /// key it goes with, and is bound alone if released first.
    pub fn capture(&mut self, event: &SdlEvent) -> Capture {
        match *event {
            SdlEvent::KeyDown {
                keycode: Some(SdlKeycode::Escape),
                ..
            } => Capture::Cancel,
            SdlEvent::KeyDown { repeat: true, .. } | SdlEvent::KeyDown { keycode: None, .. } => {
                Capture::Swallowed
            }
            SdlEvent::KeyDown {
                keycode: Some(key), ..
            } if is_modifier_key(key) => {
                self.modifier = Some(key);
                Capture::Swallowed
            }
            SdlEvent::KeyDown {
                keycode: Some(key),
                keymod,
                ..
            } => Capture::Bound(InputBinding::key_with(key, held_modifiers(key, keymod))),
            SdlEvent::KeyUp {
                keycode: Some(key),
                keymod,
                ..
            } if self.modifier == Some(key) => {
                Capture::Bound(InputBinding::key_with(key, held_modifiers(key, keymod)))
            }
            SdlEvent::MouseButtonDown { mouse_btn, .. } => {
                Capture::Bound(InputBinding::Mouse(mouse_btn))
            }
            SdlEvent::ControllerButtonDown { button, .. } => {
                Capture::Bound(InputBinding::PadButton(button))
            }
            SdlEvent::ControllerAxisMotion { axis, value, .. }
                if !(-STICK_DEADZONE..=STICK_DEADZONE).contains(&value) =>
            {
                Capture::Bound(InputBinding::axis(axis, value > 0))
            }
            _ => Capture::PassThrough,
        }
    }
}

/// What a host event means to a row waiting for an input.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Capture {
    /// The input to bind.
    Bound(InputBinding),
    /// Escape, stop waiting.
    Cancel,
    /// An input that binds nothing yet (a key repeat, a modifier waiting for its key)
    Swallowed,
    /// Not an input press, handled as usual.
    PassThrough,
}

/// Something the page asks for, run after the egui pass.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SettingsAction {
    /// Close the page.
    Close,
    /// Use the draft and write it to the config file.
    Save,
    /// Read the config file again.
    ReloadConfig,
    /// Open the config file in the app that edits it.
    OpenConfigFile,
    /// Open the folder of the config file with the file manager.
    OpenConfigFolder,
    /// Open the website of R-SNES in the browser.
    OpenWebsite,
    /// Create the config file with every default setting written out.
    CreateConfigFile,
}

/// The settings page, open over the game.
pub struct SettingsPage {
    pub tab: SettingsTab,
    /// The player shown in the input tab.
    pub player: Player,
    /// A copy of the configuration, as edited.
    pub draft: RSnesConfig,
    /// The configuration as last saved, to tell if the draft has changes.
    pub saved: RSnesConfig,
    /// The row waiting for an input, if any.
    pub listening: Option<Listening>,
    /// What the user asked for this frame.
    pub action: Option<SettingsAction>,
    /// Whether Save waits for an answer to overwrite a file that couldn't be loaded.
    pub confirming_overwrite: bool,
}

impl SettingsPage {
    pub fn new(config: RSnesConfig) -> Self {
        Self {
            tab: SettingsTab::default(),
            player: Player::One,
            draft: config.clone(),
            saved: config.clone(),
            listening: None,
            action: None,
            confirming_overwrite: false,
        }
    }

    /// The page as it opens on `file`
    pub fn open(file: &LoadedConfig) -> Self {
        let mut page = Self::new(file.config.clone());
        if file.problem().is_some() {
            page.tab = SettingsTab::About;
        }
        page
    }

    /// Whether the draft differs from the saved configuration.
    pub fn has_changes(&self) -> bool {
        self.draft != self.saved
    }

    /// Shows `config` as saved, like when the page opens. Unsaved changes
    /// are lost.
    pub fn load(&mut self, config: RSnesConfig) {
        self.draft = config.clone();
        self.saved = config;
        self.listening = None;
        self.confirming_overwrite = false;
    }

    /// Asks to save the draft to `file`. If `file` couldn't be loaded,
    /// it asks first whether to overwrite it.
    pub fn ask_save(&mut self, file: &LoadedConfig) {
        if file.problem().is_some() {
            self.confirming_overwrite = true;
        } else {
            self.action = Some(SettingsAction::Save);
        }
    }

    /// Throws away the unsaved changes.
    pub fn revert(&mut self) {
        self.draft = self.saved.clone();
        self.listening = None;
    }

    /// The draft with what the current tab shows put back to its defaults:
    /// only the shown player in the input tab.
    fn with_tab_reset(&self) -> RSnesConfig {
        let mut defaults = RSnesConfig::default();
        let mut config = self.draft.clone();
        match self.tab {
            SettingsTab::General => config.general = defaults.general,
            SettingsTab::Input => {
                let player = std::mem::take(defaults.input.player_mut(self.player));
                *config.input.player_mut(self.player) = player;
            }
            SettingsTab::Hotkeys => config.hotkeys = defaults.hotkeys,
            SettingsTab::About => {}
        }
        config
    }

    /// Whether the current tab shows something other than its defaults.
    pub fn can_reset_tab(&self) -> bool {
        self.with_tab_reset() != self.draft
    }

    /// Puts back the defaults of what the current tab shows. Like any
    /// edit, it's only kept once saved.
    pub fn reset_tab(&mut self) {
        self.draft = self.with_tab_reset();
        self.listening = None;
    }

    pub fn select_tab(&mut self, tab: SettingsTab) {
        self.tab = tab;
        self.listening = None;
    }

    pub fn select_player(&mut self, player: Player) {
        self.player = player;
        self.listening = None;
    }

    /// Makes `target` wait for an input.
    pub fn listen(&mut self, target: BindTarget, mode: BindMode) {
        self.listening = Some(Listening::new(target, mode));
    }

    /// Binds `input` to the row waiting for one, which stops waiting.
    pub fn bind(&mut self, input: InputBinding) {
        let Some(listening) = self.listening.take() else {
            return;
        };
        let inputs = listening.target.inputs_mut(&mut self.draft);
        match listening.mode {
            BindMode::Replace => *inputs = vec![input],
            BindMode::Add if inputs.contains(&input) => {}
            BindMode::Add => inputs.push(input),
        }
    }

    /// Hands a host event to the row waiting for an input, if any. The
    /// caller drops the event unless this returns [`Capture::PassThrough`].
    pub fn handle_event(&mut self, event: &SdlEvent) -> Capture {
        let Some(listening) = &mut self.listening else {
            return Capture::PassThrough;
        };
        let capture = listening.capture(event);
        match capture {
            Capture::Bound(input) => self.bind(input),
            Capture::Cancel => self.listening = None,
            Capture::Swallowed | Capture::PassThrough => {}
        }
        capture
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdl2::controller::{Axis as SdlAxis, Button as SdlButton};
    use sdl2::keyboard::Mod as SdlMod;
    use sdl2::mouse::MouseButton as SdlMouseButton;

    use crate::config::ConfigLoadError;
    use crate::config::input::Modifier;

    const P1_A: BindTarget = BindTarget::Button {
        player: Player::One,
        button: SnesButton::A,
    };

    fn page() -> SettingsPage {
        SettingsPage::new(RSnesConfig::default())
    }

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

    fn axis(axis: SdlAxis, value: i16) -> SdlEvent {
        SdlEvent::ControllerAxisMotion {
            timestamp: 0,
            which: 0,
            axis,
            value,
        }
    }

    /// What `events` mean, one after the other, to a row waiting for an
    /// input.
    fn captures(events: &[SdlEvent]) -> Vec<Capture> {
        let mut listening = Listening::new(P1_A, BindMode::Replace);
        events.iter().map(|event| listening.capture(event)).collect()
    }

    #[test]
    fn test_a_bound_input_is_a_change_until_saved() {
        let mut page = page();
        assert!(!page.has_changes());

        page.listen(P1_A, BindMode::Add);
        page.bind(InputBinding::key(SdlKeycode::K));
        assert!(page.has_changes());

        page.saved = page.draft.clone();
        assert!(!page.has_changes());
    }

    #[test]
    fn test_revert_throws_away_the_changes() {
        let mut page = page();
        page.listen(P1_A, BindMode::Replace);
        page.bind(InputBinding::key(SdlKeycode::K));
        page.listen(P1_A, BindMode::Add);

        page.revert();
        assert!(!page.has_changes());
        assert!(page.listening.is_none());
    }

    #[test]
    fn test_reset_puts_back_the_defaults_of_the_general_tab() {
        let mut page = page();
        assert!(!page.can_reset_tab());
        page.draft.general.pause_when.clear();
        page.draft.hotkeys.quit.clear();
        assert!(page.can_reset_tab());

        page.reset_tab();
        assert_eq!(page.draft.general, RSnesConfig::default().general);
        assert!(page.draft.hotkeys.quit.is_empty(), "other tabs are kept");
        assert!(!page.can_reset_tab());
    }

    #[test]
    fn test_reset_puts_back_the_defaults_of_the_shown_player_only() {
        let mut page = page();
        page.select_tab(SettingsTab::Input);
        page.select_player(Player::Two);
        page.draft.input.player1.a.clear();
        assert!(!page.can_reset_tab(), "player 1 isn't shown");
        page.draft.input.player2.a.clear();
        page.listen(P1_A, BindMode::Add);

        page.reset_tab();
        let defaults = RSnesConfig::default();
        assert_eq!(page.draft.input.player2, defaults.input.player2);
        assert!(page.draft.input.player1.a.is_empty());
        assert!(page.listening.is_none());
    }

    #[test]
    fn test_reset_puts_back_the_default_hotkeys() {
        let mut page = page();
        page.select_tab(SettingsTab::Hotkeys);
        page.draft.hotkeys.quit.clear();
        page.draft.general.pause_when.clear();

        page.reset_tab();
        assert_eq!(page.draft.hotkeys, RSnesConfig::default().hotkeys);
        assert!(page.draft.general.pause_when.is_empty());
    }

    #[test]
    fn test_a_button_target_edits_the_inputs_of_its_player() {
        let mut config = RSnesConfig::default();
        let p2_a = BindTarget::Button {
            player: Player::Two,
            button: SnesButton::A,
        };
        assert_eq!(p2_a.inputs(&config), config.input.player2.a);

        p2_a.inputs_mut(&mut config).clear();

        assert_eq!(config.input.player2.a, []);
        assert_ne!(config.input.player1.a, []);
    }

    #[test]
    fn test_a_hotkey_target_edits_the_inputs_of_its_command() {
        let mut config = RSnesConfig::default();
        let pause = BindTarget::Hotkey(Command::TogglePause);
        assert_eq!(pause.inputs(&config), config.hotkeys.pause);

        pause.inputs_mut(&mut config).clear();

        assert_eq!(config.hotkeys.pause, []);
        assert_ne!(config.hotkeys.reset, []);
    }

    #[test]
    fn test_keys_mice_pads_and_sticks_are_captured() {
        let mouse = SdlEvent::MouseButtonDown {
            timestamp: 0,
            window_id: 0,
            which: 0,
            mouse_btn: SdlMouseButton::Left,
            clicks: 1,
            x: 0,
            y: 0,
        };
        let pad = SdlEvent::ControllerButtonDown {
            timestamp: 0,
            which: 0,
            button: SdlButton::Y,
        };
        assert_eq!(
            captures(&[
                key_down(SdlKeycode::K, SdlMod::NOMOD),
                mouse,
                pad,
                axis(SdlAxis::RightY, -20_000),
                axis(SdlAxis::TriggerLeft, 30_000),
            ]),
            [
                Capture::Bound(InputBinding::key(SdlKeycode::K)),
                Capture::Bound(InputBinding::Mouse(SdlMouseButton::Left)),
                Capture::Bound(InputBinding::PadButton(SdlButton::Y)),
                Capture::Bound(InputBinding::axis(SdlAxis::RightY, false)),
                Capture::Bound(InputBinding::axis(SdlAxis::TriggerLeft, true)),
            ]
        );
    }

    #[test]
    fn test_keys_are_captured_with_their_modifiers() {
        assert_eq!(
            captures(&[
                key_down(SdlKeycode::LCtrl, SdlMod::LCTRLMOD),
                key_down(SdlKeycode::LShift, SdlMod::LCTRLMOD | SdlMod::LSHIFTMOD),
                key_down(SdlKeycode::K, SdlMod::LCTRLMOD | SdlMod::LSHIFTMOD),
            ]),
            [
                Capture::Swallowed,
                Capture::Swallowed,
                Capture::Bound(InputBinding::key_with(
                    SdlKeycode::K,
                    Modifier::Ctrl | Modifier::Shift
                )),
            ]
        );
    }

    #[test]
    fn test_a_modifier_key_released_alone_is_captured() {
        assert_eq!(
            captures(&[
                key_down(SdlKeycode::RAlt, SdlMod::RALTMOD),
                key_up(SdlKeycode::RAlt, SdlMod::NOMOD),
            ]),
            [
                Capture::Swallowed,
                Capture::Bound(InputBinding::key(SdlKeycode::RAlt)),
            ]
        );
        // Released while Ctrl is still held.
        assert_eq!(
            captures(&[
                key_down(SdlKeycode::LCtrl, SdlMod::LCTRLMOD),
                key_down(SdlKeycode::LShift, SdlMod::LCTRLMOD | SdlMod::LSHIFTMOD),
                key_up(SdlKeycode::LShift, SdlMod::LCTRLMOD),
            ])[2],
            Capture::Bound(InputBinding::key_with(SdlKeycode::LShift, Modifier::Ctrl))
        );
    }

    #[test]
    fn test_escape_cancels_and_releases_go_through() {
        assert_eq!(
            captures(&[
                key_down(SdlKeycode::Escape, SdlMod::NOMOD),
                key_up(SdlKeycode::D, SdlMod::NOMOD),
                axis(SdlAxis::LeftX, 3_000),
                SdlEvent::KeyDown {
                    timestamp: 0,
                    window_id: 0,
                    keycode: Some(SdlKeycode::K),
                    scancode: None,
                    keymod: SdlMod::NOMOD,
                    repeat: true,
                },
            ]),
            [
                Capture::Cancel,
                Capture::PassThrough,
                Capture::PassThrough,
                Capture::Swallowed,
            ]
        );
    }

    #[test]
    fn test_a_captured_input_replaces_or_joins_the_row() {
        let mut page = page();
        let k = InputBinding::key(SdlKeycode::K);
        let defaults = P1_A.inputs(&page.draft).len();

        page.listen(P1_A, BindMode::Add);
        assert_eq!(
            page.handle_event(&key_down(SdlKeycode::K, SdlMod::NOMOD)),
            Capture::Bound(k)
        );
        assert!(page.listening.is_none());
        let inputs = P1_A.inputs(&page.draft);
        assert_eq!(inputs.len(), defaults + 1);
        assert_eq!(inputs.last(), Some(&k));

        page.listen(P1_A, BindMode::Add);
        page.bind(k);
        assert_eq!(P1_A.inputs(&page.draft).len(), defaults + 1, "no duplicate");

        page.listen(P1_A, BindMode::Replace);
        page.bind(InputBinding::Mouse(SdlMouseButton::X1));
        assert_eq!(
            P1_A.inputs(&page.draft),
            [InputBinding::Mouse(SdlMouseButton::X1)]
        );
    }

    #[test]
    fn test_nothing_is_captured_without_a_waiting_row() {
        let mut page = page();
        assert_eq!(
            page.handle_event(&key_down(SdlKeycode::K, SdlMod::NOMOD)),
            Capture::PassThrough
        );
        assert_eq!(page.draft, RSnesConfig::default());
    }

    #[test]
    fn test_escape_leaves_the_row_as_it_was() {
        let mut page = page();
        page.listen(P1_A, BindMode::Replace);
        page.handle_event(&key_down(SdlKeycode::Escape, SdlMod::NOMOD));
        assert!(page.listening.is_none());
        assert_eq!(page.draft, RSnesConfig::default());
    }

    #[test]
    fn test_keys_clash_across_players_and_hotkeys() {
        let mut config = RSnesConfig::default();
        let p2_b = BindTarget::Button {
            player: Player::Two,
            button: SnesButton::B,
        };
        let pause = BindTarget::Hotkey(Command::TogglePause);
        let d = InputBinding::key(SdlKeycode::D);
        p2_b.inputs_mut(&mut config).push(d);
        pause.inputs_mut(&mut config).push(d);

        assert_eq!(P1_A.conflicts(&config, d), [p2_b, pause]);
        assert_eq!(pause.conflicts(&config, d), [P1_A, p2_b]);
    }

    #[test]
    fn test_controller_inputs_only_clash_for_one_player_or_hotkeys() {
        let mut config = RSnesConfig::default();
        let p1_b = BindTarget::Button {
            player: Player::One,
            button: SnesButton::B,
        };
        let pad_b = InputBinding::PadButton(SdlButton::B);
        // Player 2's A has it too, but plays another controller.
        assert_eq!(P1_A.conflicts(&config, pad_b), []);

        p1_b.inputs_mut(&mut config).push(pad_b);
        let pause = BindTarget::Hotkey(Command::TogglePause);
        pause.inputs_mut(&mut config).push(pad_b);
        assert_eq!(P1_A.conflicts(&config, pad_b), [p1_b, pause]);
    }

    #[test]
    fn test_the_defaults_have_no_conflicts() {
        let config = RSnesConfig::default();
        for target in BindTarget::all() {
            for &input in target.inputs(&config) {
                assert_eq!(
                    target.conflicts(&config, input),
                    [],
                    "{input:?} of {target:?}"
                );
            }
        }
    }

    fn loaded_with(error: ConfigLoadError) -> LoadedConfig {
        LoadedConfig {
            path: Some("r-snes_config.toml".into()),
            error: Some(error),
            ..Default::default()
        }
    }

    #[test]
    fn test_the_page_opens_on_about_when_the_config_file_is_broken() {
        let error = toml::de::from_str::<RSnesConfig>("nope").unwrap_err();
        let broken = loaded_with(ConfigLoadError::TomlError(
            error,
            "r-snes_config.toml".into(),
        ));
        assert_eq!(SettingsPage::open(&broken).tab, SettingsTab::About);

        let not_found = std::io::Error::from(std::io::ErrorKind::NotFound);
        let missing = loaded_with(ConfigLoadError::IoError(
            not_found,
            "r-snes_config.toml".into(),
        ));
        assert_eq!(SettingsPage::open(&missing).tab, SettingsTab::General);
    }

    #[test]
    fn test_the_about_tab_has_nothing_to_reset() {
        let mut page = SettingsPage::new(RSnesConfig::default());
        page.draft.general.pause_when.clear();
        page.select_tab(SettingsTab::About);
        assert!(!page.can_reset_tab());
    }

    #[test]
    fn test_saving_over_a_broken_file_asks_first() {
        let error = toml::de::from_str::<RSnesConfig>("nope").unwrap_err();
        let broken = loaded_with(ConfigLoadError::TomlError(
            error,
            "r-snes_config.toml".into(),
        ));
        let mut page = SettingsPage::open(&broken);
        page.ask_save(&broken);
        assert!(page.confirming_overwrite);
        assert_eq!(page.action, None);
    }

    #[test]
    fn test_saving_over_a_missing_file_doesnt_ask() {
        let not_found = std::io::Error::from(std::io::ErrorKind::NotFound);
        let missing = loaded_with(ConfigLoadError::IoError(
            not_found,
            "r-snes_config.toml".into(),
        ));
        let mut page = SettingsPage::open(&missing);
        page.ask_save(&missing);
        assert!(!page.confirming_overwrite);
        assert_eq!(page.action, Some(SettingsAction::Save));
    }
}
