pub mod command;
pub mod input;
pub mod settings;
pub mod show_os_string;
pub mod state;
#[cfg(test)]
mod test_utils;
pub mod widgets;

use std::error::Error;
#[cfg(not(tarpaulin_include))]
use std::io::Write;
#[cfg(not(tarpaulin_include))]
use std::path::{Path, PathBuf};

use egui_sdl2::canvas::EguiCanvas;
use egui_sdl2::{egui, sdl2};
#[cfg(not(tarpaulin_include))]
use enumset::EnumSet;
use sdl2::audio::{AudioQueue as SdlAudioQueue, AudioSpecDesired as SdlAudioSpecDesired};
use sdl2::controller::GameController as SdlGameController;
use sdl2::event::{Event as SdlEvent, WindowEvent as SdlWindowEvent};
use sdl2::keyboard::{Keycode as SdlKeycode, Scancode as SdlScancode};
use sdl2::pixels::Color as SdlColor;
use sdl2::rect::Rect as SdlRect;
use sdl2::render::{Canvas as SdlCanvas, Texture as SdlTexture};
use sdl2::video::Window as SdlWindow;

use ppu::constants::{FRAMEBUFFER_HEIGHT, FRAMEBUFFER_WIDTH, SCREEN_HEIGHT, SCREEN_WIDTH};

use crate::config::input::Player;
#[cfg(not(tarpaulin_include))]
use crate::config::{self, LoadedConfig, RSnesConfig};
#[cfg(not(tarpaulin_include))]
use crate::gui::widgets::config::ConfigUiAction;
use crate::rsnes::RomInfo;
use crate::save_state::slots::{GameSaveStates, SLOT_COUNT, Slot};
use command::Command;
use settings::{Capture, SettingsAction, SettingsPage};
use state::{GuiState, PickerContent, PickerEntry, SaveStatePicker};

#[cfg(feature = "plugins")]
use plugins::plugin::Plugin;
#[cfg(feature = "plugins")]
use state::PendingPlugin;

pub struct Gui {
    sdl_ctx: sdl2::Sdl,
    /// The window's canvas. The game and egui are both drawn on it.
    canvas: SdlCanvas<SdlWindow>,
    egui_canvas: EguiCanvas,
    event_pump: sdl2::EventPump,

    /// Host audio output. A push-model queue fed with interleaved stereo
    /// i16 at the DSP's native 32 kHz (`Apu::drain_samples` format), so no
    /// resampling or format conversion happens anywhere in between.
    /// Opened paused; call `audio_play` to start output.
    audio_queue: SdlAudioQueue<i16>,

    framebuffer_texture: Option<SdlTexture>,
    /// Persistent overlay state — survives across frames.
    state: GuiState,

    _controller_subsystem: sdl2::GameControllerSubsystem,
    /// The open controllers.
    controllers: Vec<SdlGameController>,
    /// The player of each controller, and where its sticks are pushed.
    pads: input::Pads,
}

/// Everything the GUI might need to display, handed in fresh each frame.
///
/// This is the *only* channel through which `main.rs` feeds the GUI.
/// Add a field here when a new overlay needs new data; `main.rs` never
/// touches egui directly.
#[derive(Default)]
pub struct GuiFrameData<'a> {
    /// The running ROM, or `None` on the idle screen.
    pub rom_info: Option<&'a RomInfo>,

    /// Whether the user paused emulation.
    pub paused: bool,

    /// Whether a plugin is running alongside the ROM.
    #[cfg(feature = "plugins")]
    pub plugin_loaded: bool,
}

/// A button on a SNES controller.
///
/// Each button maps to a fixed bit in the JOY1 auto-read register
/// (`$4218`/`$4219`) via [`SnesButton::mask`]. The GUI produces these in
/// response to key presses; the core stores the layout, so the GUI never
/// needs to know the hardware bit order.
#[derive(PartialEq, Eq, Hash, Debug, Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SnesButton {
    R = 4,
    L,
    X,
    A,
    Right,
    Left,
    Down,
    Up,
    Start,
    Select,
    Y,
    B,
}

impl SnesButton {
    /// The button's bit within the 16-bit JOY1 register.
    ///
    /// Layout, from bit 15 down to bit 4:
    /// B, Y, Select, Start, Up, Down, Left, Right, A, X, L, R.
    /// The low 4 bits are unused on a standard controller.
    pub fn mask(self) -> u16 {
        1 << self as u16
    }
}

#[derive(PartialEq, Eq, Debug)]
pub enum RSnesEvent {
    /// Load a new ROM, showing a file picker (closes current game)
    LoadRom { path: PathBuf },

    /// Close the currently open game (or quit if no game open)
    Close,

    /// Quit the emulator program altogether
    Quit,

    /// Reset the currently loaded game
    Reset,

    /// Pause or resume emulation
    TogglePause,

    /// A key mapped to an emulated button of a player has been pressed
    ButtonDown(Player, SnesButton),

    /// A key mapped to an emulated button of a player has been released
    ButtonUp(Player, SnesButton),

    /// Save the game to the first free save slot, or over the oldest one
    QuickSaveState,

    /// Load the most recent save slot
    LoadLatestState,

    /// Open the save state window
    ChooseSaveState,

    /// An action chosen in the save state window
    SlotAction(SlotAction),

    /// Go back to the state before the last load
    UndoLoadState,

    /// Run the `default` action of a plugin (if a plugin is loaded, and if it defines one)
    #[cfg(feature = "plugins")]
    RunPluginDefault,
}

/// An action chosen in the save state window. Slots are numbered from 1.
#[derive(PartialEq, Eq, Debug, Clone)]
pub enum SlotAction {
    /// Load a slot.
    Load(usize),
    /// Save the console to a slot, over what it holds.
    Save(usize),
    /// Delete a slot.
    Delete(usize),
    /// Name a slot (an empty name removes it).
    Rename(usize, String),
    /// Lock or unlock a slot.
    SetLocked(usize, bool),
    /// Open the game's save state folder in the file manager.
    OpenFolder,
}

/// One slot of `states`, as the save state window shows it. The saved
/// screen is turned into a texture here.
fn picker_entry(ctx: &egui::Context, states: &GameSaveStates, slot: usize) -> PickerEntry {
    let content = match states.slot(slot) {
        Slot::Empty => PickerContent::Empty,
        Slot::Saved {
            created_at,
            screen,
            file_size,
        } => PickerContent::Saved {
            created_at: *created_at,
            file_size: *file_size,
            screen: ctx.load_texture(
                format!("save state slot {slot}"),
                egui::ColorImage::from_rgb([FRAMEBUFFER_WIDTH, FRAMEBUFFER_HEIGHT], &screen[..]),
                // Sharp pixels when the thumbnail is larger than the SNES
                // screen, smooth ones when it is smaller.
                egui::TextureOptions {
                    magnification: egui::TextureFilter::Nearest,
                    ..egui::TextureOptions::LINEAR
                },
            ),
        },
        Slot::Unreadable {
            modified_at,
            reason,
        } => PickerContent::Unreadable {
            modified_at: *modified_at,
            reason: reason.clone(),
        },
    };
    let settings = states.settings(slot);
    PickerEntry {
        slot,
        content,
        name: settings.name.clone(),
        locked: settings.locked,
        latest: states.latest_slot() == Some(slot),
    }
}

/// Where to draw the game in a `width` x `height` drawable whose top
/// `menu_bar` pixel rows belong to the menu bar
///
/// The result never overlaps the bar. `None` when no space is left
/// (e.g. a minimised window).
fn game_rect(width: u32, height: u32, menu_bar: u32) -> Option<SdlRect> {
    let avail_height = height.checked_sub(menu_bar)?;
    if width == 0 || avail_height == 0 {
        return None;
    }

    let (snes_w, snes_h) = (SCREEN_WIDTH as f64, SCREEN_HEIGHT as f64);
    let scale = f64::min(width as f64 / snes_w, avail_height as f64 / snes_h);
    let w = ((snes_w * scale).round() as u32).clamp(1, width);
    let h = ((snes_h * scale).round() as u32).clamp(1, avail_height);

    let x = (width - w) / 2;
    let y = menu_bar + (avail_height - h) / 2;
    Some(SdlRect::new(x as i32, y as i32, w, h))
}

#[cfg(not(tarpaulin_include))]
impl Gui {
    pub const FRAME_RATE: u16 = 60;
    pub const FRAME_DURATION: f64 = 1.0 / Self::FRAME_RATE as f64;
    const MENU_BAR_HEIGHT: u32 = 23; // Height of the menu bar with egui's default style (22), plus 1 for its anti-aliased bottom edge, in window coordinates.
    /// Size of the game area when R-SNES opens: the SNES screen at twice
    /// its size. In window coordinates, which egui uses as points.
    pub const START_GAME_AREA: egui::Vec2 =
        egui::vec2(SCREEN_WIDTH as f32 * 2.0, SCREEN_HEIGHT as f32 * 2.0);
    /// Size of the game area in the smallest window: the SNES screen.
    pub const MIN_GAME_AREA: egui::Vec2 = egui::vec2(SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32);

    pub fn new(config_load: LoadedConfig) -> Result<Self, String> {
        let sdl_ctx = sdl2::init()?;
        let video_subsystem = sdl_ctx.video()?;

        // Sizes are in screen coordinates, not pixels (see `SDL_CreateWindow`).
        let mut window = video_subsystem
            .window(
                "R-SNES",
                Self::START_GAME_AREA.x as u32,
                Self::START_GAME_AREA.y as u32 + Self::MENU_BAR_HEIGHT,
            )
            .position_centered()
            .resizable()
            .build()
            .map_err(|e| e.to_string())?;
        window
            .set_minimum_size(
                Self::MIN_GAME_AREA.x as u32,
                Self::MIN_GAME_AREA.y as u32 + Self::MENU_BAR_HEIGHT,
            )
            .map_err(|e| e.to_string())?;

        let canvas = window.into_canvas().build().map_err(|e| e.to_string())?;
        let egui_canvas = EguiCanvas::new(&canvas);
        Self::setup_fonts(&egui_canvas.ctx);
        let event_pump = sdl_ctx.event_pump()?;

        let audio_subsystem = sdl_ctx.audio()?;
        let desired = SdlAudioSpecDesired {
            freq: Some(32_000), // native S-DSP output rate
            channels: Some(2),  // stereo, interleaved L R
            samples: Some(512), // device buffer: 16 ms — latency vs. underrun
        };
        // `None` = default output device. SDL may hand back a different
        // spec than desired; AudioQueue<i16> converts as needed, so the
        // queue always accepts our 32 kHz stereo i16 regardless.
        let audio_queue = audio_subsystem.open_queue::<i16, _>(None, &desired)?;

        // Controller subsystem. `set_event_state(true)` is required for SDL  to actually push button/axis events
        // into the pump, without it the pad opens fine but never emits anything.
        let controller_subsystem = sdl_ctx.game_controller()?;
        controller_subsystem.set_event_state(true);
        let joysticks = controller_subsystem.num_joysticks().unwrap_or(0);
        log::info!("Controller: {joysticks} joystick(s) found");

        let mut gui = Gui {
            sdl_ctx,
            canvas,
            egui_canvas,
            event_pump,
            audio_queue,
            framebuffer_texture: None,
            state: GuiState::new(config_load),
            _controller_subsystem: controller_subsystem,
            controllers: Vec::new(),
            pads: input::Pads::default(),
        };
        for index in 0..joysticks {
            if gui._controller_subsystem.is_game_controller(index) {
                gui.open_controller(index);
            }
        }
        Ok(gui)
    }

    /// Opens the controller at joystick `index`: it plays the first player
    /// without a controller.
    fn open_controller(&mut self, index: u32) {
        let controller = match self._controller_subsystem.open(index) {
            Ok(controller) => controller,
            Err(e) => {
                log::warn!("Couldn't open controller {index}: {e}");
                return;
            }
        };
        let id = controller.instance_id();
        // SDL also announces the controllers already opened at startup.
        if self.controllers.iter().any(|c| c.instance_id() == id) {
            return;
        }
        match self.pads.add(id) {
            Some(player) => log::info!(
                "Controller opened: {}, player {}",
                controller.name(),
                player.port() + 1
            ),
            None => log::info!(
                "Controller opened: {}, every player has a controller",
                controller.name()
            ),
        }
        self.controllers.push(controller);
    }

    // Setup fonts (call once during initialization)
    fn setup_fonts(ctx: &egui::Context) {
        let mut fonts = egui::FontDefinitions::default();
        egui_phosphor_icons::add_fonts(&mut fonts);
        ctx.set_fonts(fonts);
    }

    fn run_settings_action(&mut self, action: SettingsAction) {
        match action {
            SettingsAction::Close => self.state.settings = None,
            SettingsAction::Save => self.state.save_settings(),
        }
    }

    pub fn config(&self) -> &RSnesConfig {
        &self.state.config_load.config
    }

    /// Whether a menu (or any other egui popup) is open.
    fn popup_open(&self) -> bool {
        egui::Popup::is_any_open(&self.egui_canvas.ctx)
    }

    /// Whether the navbar is open
    pub fn navbar_open(&self) -> bool {
        // for now, the navbar (menu bar) is the only thing which creates pop-ups,
        // so we can just forward this
        self.popup_open()
    }

    /// Opens the save state window.
    pub fn open_save_state_picker(&mut self, states: &GameSaveStates) {
        let ctx = &self.egui_canvas.ctx;
        let entries = (1..=SLOT_COUNT).map(|slot| picker_entry(ctx, states, slot)).collect();
        let selected = match &self.state.save_state_picker {
            Some(picker) => picker.selected,
            None => states.latest_slot().map_or(0, |slot| slot - 1),
        };
        self.state.save_state_picker = Some(SaveStatePicker::new(entries, selected));
    }

    /// Shows the slots of `states` again in the save state window, if it is
    /// open.
    pub fn refresh_save_state_picker(&mut self, states: &GameSaveStates) {
        if self.state.save_state_picker.is_some() {
            self.open_save_state_picker(states);
        }
    }

    /// Shows a short message over the game for a moment.
    pub fn notify(&mut self, text: impl ToString) {
        let text = text.to_string();
        log::info!("Notification: {text}");
        self.state.notify(text);
    }

    /// Returns whether there is a perm request open
    #[cfg(feature = "plugins")]
    pub fn pending_perm_request(&self) -> bool {
        self.state.pending_plugin.is_some()
    }

    /// Returns whether there is an error popup open
    pub fn pending_error_popup(&self) -> bool {
        self.state.error_popup.is_some()
    }

    /// Returns whether the save state picker is open
    pub fn save_state_picker_open(&self) -> bool {
        self.state.save_state_picker.is_some()
    }

    /// Whether the settings page is open
    pub fn settings_open(&self) -> bool {
        self.state.settings.is_some()
    }

    /// Returns whether the config info window is open
    pub fn config_info_open(&self) -> bool {
        self.state.config_ui.is_some()
    }

    /// Whether the ROM info window is open
    pub fn rom_info_open(&self) -> bool {
        self.state.show_rom_info
    }

    /// Sets the SDL2 window title. Pass `None` to reset to the default.
    pub fn set_rom_title(&mut self, title: Option<&str>) {
        let window_title = match title {
            Some(t) => format!("R-SNES - {t}"),
            None => "R-SNES".to_string(),
        };

        // Ignore the error: a failed title update is cosmetic, not worth
        // propagating up through the emu loop.
        let _ = self.canvas.window_mut().set_title(&window_title);
    }

    /// Closes every open overlay. Called when a game starts or stops, so no
    /// window outlives the state it belongs to (e.g. ROM information with no
    /// ROM loaded, where its toggle is disabled and couldn't close it).
    pub fn close_overlays(&mut self) {
        self.state.close_all();
    }

    /// Takes the plugin the user granted this idle session, if any, and
    /// abandons any still-undecided prompt. Called when the idle loop exits.
    #[cfg(feature = "plugins")]
    pub fn take_granted_plugin(&mut self) -> Option<Plugin> {
        self.state.pending_plugin = None;
        self.state.granted_plugin.take()
    }

    /// Opens a .lua file picker; on success the plugin becomes pending (its
    /// permission prompt opens next frame), on failure it surfaces as an error.
    #[cfg(feature = "plugins")]
    fn load_plugin_dialog(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("Lua plugin", &["lua"]).pick_file()
        else {
            return;
        };

        match Plugin::load_from_file(&path) {
            Ok(plugin) => self.state.pending_plugin = Some(PendingPlugin::new(plugin)),
            Err(e) => self.pass_error(Box::new(e)),
        }
    }

    /// Runs a command picked from the menu bar or triggered by its shortcut.
    /// Called outside the egui pass, since some commands open blocking file
    /// dialogs.
    fn execute(&mut self, cmd: Command, data: &GuiFrameData, out: &mut Vec<RSnesEvent>) {
        if !cmd.is_enabled(data) && cmd != Command::CloseRom {
            return;
        }

        match cmd {
            Command::OpenRom => {
                if let Some(path) = rfd::FileDialog::new().pick_file() {
                    out.push(RSnesEvent::LoadRom { path });
                }
            }
            Command::CloseRom => out.push(RSnesEvent::Close),
            Command::Quit => out.push(RSnesEvent::Quit),
            Command::Reset => out.push(RSnesEvent::Reset),
            Command::TogglePause => out.push(RSnesEvent::TogglePause),
            Command::ToggleRomInfo => self.state.show_rom_info = !self.state.show_rom_info,
            Command::QuickSaveState => out.push(RSnesEvent::QuickSaveState),
            Command::LoadLatestState => out.push(RSnesEvent::LoadLatestState),
            Command::ChooseSaveState if self.state.save_state_picker.is_some() => {
                self.state.save_state_picker = None;
            }
            Command::ChooseSaveState => out.push(RSnesEvent::ChooseSaveState),
            Command::UndoLoadState => out.push(RSnesEvent::UndoLoadState),
            Command::ReloadConfig => self.state.reload_config(),
            Command::ToggleSettings if self.state.settings.is_some() => self.state.settings = None,
            Command::ToggleSettings => {
                self.state.settings =
                    Some(SettingsPage::new(self.state.config_load.config.clone()));
            }
            Command::ToggleConfigErrors => {
                self.state.config_ui = match self.state.config_ui {
                    None => Some(Default::default()),
                    Some(_) => None,
                };
            }
            #[cfg(feature = "plugins")]
            Command::LoadPlugin => self.load_plugin_dialog(),
            #[cfg(feature = "plugins")]
            Command::RunPluginDefault => out.push(RSnesEvent::RunPluginDefault),
        }
    }

    /// Start (or resume) audio playback. Queued samples begin draining
    /// to the device.
    pub fn audio_play(&self) {
        self.audio_queue.resume();
    }

    /// Pause audio playback, keeping whatever is queued so `audio_play`
    /// picks up exactly where it left off.
    pub fn audio_pause(&self) {
        self.audio_queue.pause();
    }

    /// Stop audio playback and discard anything still queued, so the next
    /// `audio_play` starts silent instead of replaying stale sound.
    pub fn audio_stop(&self) {
        self.audio_queue.pause();
        self.audio_queue.clear();
    }

    /// Queue interleaved stereo i16 samples (L, R, L, R, ...) at 32 kHz —
    /// exactly what `Apu::drain_samples` produces.
    pub fn audio_queue_samples(&self, samples: &[i16]) -> Result<(), String> {
        self.audio_queue.queue_audio(samples)
    }

    /// Number of stereo frames currently queued and not yet played.
    /// (`size` is in bytes; 1 frame = 2 channels × 2 bytes.)
    pub fn audio_buffered_frames(&self) -> u32 {
        self.audio_queue.size() / 4
    }

    /// Moves the picker's selection with the arrows and load with Enter.
    /// Returns whether the key was used.
    fn drive_save_state_picker(picker: &mut SaveStatePicker, key: SdlKeycode) -> bool {
        let row = SaveStatePicker::COLUMNS as isize;
        match key {
            SdlKeycode::Left => picker.move_selection(-1),
            SdlKeycode::Right => picker.move_selection(1),
            SdlKeycode::Up => picker.move_selection(-row),
            SdlKeycode::Down => picker.move_selection(row),
            SdlKeycode::Return | SdlKeycode::KpEnter => picker.load_selected(),
            _ => return false,
        }
        true
    }

    /// Brings egui-sdl2's held modifiers up to date before a wheel event.
    ///
    /// egui-sdl2 only reads the modifiers on keys egui knows, which leaves
    /// out Ctrl, Shift and Alt themselves. After Ctrl+, its copy stays at
    /// "Ctrl held", and the wheel zooms instead of scrolling. The release
    /// of a key nothing uses carries SDL's real modifiers to it.
    fn sync_egui_modifiers(&mut self) {
        let release = SdlEvent::KeyUp {
            timestamp: 0,
            window_id: self.canvas.window().id(),
            keycode: Some(SdlKeycode::Insert),
            scancode: Some(SdlScancode::Insert),
            keymod: self.sdl_ctx.keyboard().mod_state(),
            repeat: false,
        };
        let _ = self.egui_canvas.on_event(&self.canvas, &release);
    }

    /// Polls SDL, feeds everything to egui, then routes what egui didn't
    /// consume: first to GUI actions (handled here), then to emulator events
    /// (returned to the caller).
    fn handle_events(&mut self, commands: &mut Vec<Command>) -> Vec<RSnesEvent> {
        let pending: Vec<SdlEvent> = self.event_pump.poll_iter().collect();

        let mut out = Vec::new();
        for event in pending {
            // Consuming `WindowEvent::Minimized` to avoid egui-sdl2
            // recomputing its scale to 0x0, which breaks the UI.
            if let SdlEvent::Window {
                win_event: SdlWindowEvent::Minimized,
                ..
            } = event
            {
                continue;
            }

            // A settings row waiting for an input takes the next one, before
            // egui, hotkeys and the game see it.
            if let Some(settings) = &mut self.state.settings
                && settings.handle_event(&event) != Capture::PassThrough
            {
                continue;
            }

            // While the save state picker is open, arrows and Enter drive it,
            // unless a name is being typed.
            if let Some(picker) = &mut self.state.save_state_picker
                && !self.egui_canvas.ctx.egui_wants_keyboard_input()
                && let SdlEvent::KeyDown {
                    keycode: Some(key), ..
                } = &event
                && Self::drive_save_state_picker(picker, *key)
            {
                continue;
            }

            if let SdlEvent::MouseWheel { .. } = event {
                self.sync_egui_modifiers();
            }
            if self.egui_canvas.on_event(&self.canvas, &event).consumed {
                continue;
            }

            match &event {
                // `which` is the joystick index when added, the instance id when removed.
                SdlEvent::ControllerDeviceAdded { which, .. } => {
                    self.open_controller(*which);
                    continue;
                }
                SdlEvent::ControllerDeviceRemoved { which, .. } => {
                    log::info!("Controller removed: {which}");
                    if let Some(index) =
                        self.controllers.iter().position(|c| c.instance_id() == *which)
                    {
                        self.controllers.remove(index);
                    }
                    self.pads.remove(*which, &mut out);
                    continue;
                }
                _ => {}
            }

            if let SdlEvent::Quit { .. } = event {
                out.push(RSnesEvent::Quit);
                continue;
            }

            let mut hotkeys = Vec::new();
            let players = self.pads.players_of(&event);
            for edge in input::input_edges(&event, &mut self.pads) {
                input::route(
                    edge,
                    players,
                    &self.state.config_load.config,
                    &mut hotkeys,
                    &mut out,
                );
            }
            for cmd in hotkeys {
                // Escape closes the open overlays first, before closing the
                // ROM or quitting.
                let closed_menu =
                    cmd == Command::CloseRom && (self.popup_open() || self.state.close_all());
                if !closed_menu {
                    commands.push(cmd);
                }
            }
        }
        out
    }

    fn draw_framebuffer(
        &mut self,
        framebuffer: &ppu::rendering::RawFramebuffer,
        menu_bar: u32,
    ) -> Result<(), String> {
        use sdl2::pixels::PixelFormatEnum as SdlPixelFormatEnum;

        if self.framebuffer_texture.is_none() {
            let texture_creator = self.canvas.texture_creator();
            let texture = texture_creator
                .create_texture_streaming(
                    SdlPixelFormatEnum::RGB24,
                    FRAMEBUFFER_WIDTH as u32,
                    FRAMEBUFFER_HEIGHT as u32,
                )
                .map_err(|e| e.to_string())?;
            self.framebuffer_texture = Some(texture);
        }

        let texture = self.framebuffer_texture.as_mut().unwrap();
        texture
            .update(None, framebuffer, FRAMEBUFFER_WIDTH * 3)
            .map_err(|e| e.to_string())?;

        let canvas = &mut self.canvas;
        let (width, height) = canvas.output_size()?;
        if let Some(dst) = game_rect(width, height, menu_bar) {
            canvas.copy(texture, None, dst)?;
        }

        Ok(())
    }

    /// Draws every currently-open overlay, kept inside `area` (the space
    /// below the menu bar). Adding a new window means adding one line here
    /// plus one field in `GuiState` — nothing in `main.rs`.
    fn draw_overlays(
        state: &mut GuiState,
        data: &GuiFrameData,
        ctx: &egui::Context,
        area: egui::Rect,
    ) {
        widgets::rom_info(ctx, area, &mut state.show_rom_info, data.rom_info);
        widgets::error_box(ctx, area, &mut state.error_popup);
        widgets::warning_box(ctx, area, &mut state.warning_popup);
        widgets::save_state_picker(ctx, area, &mut state.save_state_picker);
        widgets::notification(ctx, area, &mut state.notification);
        widgets::config_error_box(
            ctx,
            area,
            state.config_ui.as_mut(),
            &state.config_load.error,
        );
        #[cfg(feature = "plugins")]
        widgets::plugin_perm_request(
            ctx,
            area,
            &mut state.pending_plugin,
            &mut state.granted_plugin,
        );
    }

    /// One frame: poll input, lay out the UI, blit the framebuffer below the
    /// menu bar, paint the UI, present, then run the frame's commands.
    pub fn update(
        &mut self,
        framebuffer: &ppu::rendering::RawFramebuffer,
        data: GuiFrameData,
    ) -> Vec<RSnesEvent> {
        let mut commands = Vec::new();
        let mut events = self.handle_events(&mut commands);

        // Lay out the UI before drawing the game: the game goes in the space
        // the menu bar leaves, so the bar's height must be known first.
        let mut menu_bar_bottom = 0.0;
        self.egui_canvas.run_ui(|ui| {
            menu_bar_bottom = widgets::menu_bar(ui, &self.state, &data, &mut commands);
            if let Some(settings) = &mut self.state.settings {
                widgets::settings::settings_page(ui, settings);
            }
            // Windows may cover the game, but not the menu bar.
            let mut area = ui.ctx().content_rect();
            area.min.y = area.min.y.max(menu_bar_bottom);
            Self::draw_overlays(&mut self.state, &data, ui.ctx(), area);
        });

        // An action chosen in the save state window. A load closes it.
        if let Some(picker) = &mut self.state.save_state_picker
            && let Some(action) = picker.action.take()
        {
            if matches!(action, SlotAction::Load(_)) {
                self.state.save_state_picker = None;
            }
            events.push(RSnesEvent::SlotAction(action));
        }
        if let Some(config_info) = &mut self.state.config_ui
            && let Some(action) = config_info.action.take()
        {
            self.run_config_ui_action(action);
        }
        if let Some(settings) = &mut self.state.settings
            && let Some(action) = settings.action.take()
        {
            self.run_settings_action(action);
        }

        let ctx = &self.egui_canvas.ctx;
        // How far down the bar is actually painted, in pixels. egui
        // anti-aliases shape edges by feathering half of `feathering_size`
        // outside them, so the bar's fill bleeds that far past its rect.
        // Rounded up so the game never shares a pixel row with the bar.
        let ppp = ctx.pixels_per_point();
        let feathering_size = ctx.tessellation_options(|o| {
            if o.feathering {
                o.feathering_size_in_pixels / 2.0
            } else {
                0.0
            }
        });
        let menu_bar_px = (menu_bar_bottom * ppp + feathering_size).ceil() as u32;

        self.canvas.set_draw_color(SdlColor::RGB(30, 30, 35));
        self.canvas.clear();
        let _ = self.draw_framebuffer(framebuffer, menu_bar_px);
        self.egui_canvas.paint(&mut self.canvas);
        self.canvas.present();

        // Run commands outside the egui pass: some open blocking file dialogs.
        for cmd in commands {
            self.execute(cmd, &data, &mut events);
        }

        // After the frame's presses, so that nothing stays held.
        if std::mem::take(&mut self.state.release_buttons) {
            input::release_buttons(EnumSet::all(), &mut events);
        }

        events
    }

    pub fn pass_error(&mut self, err: Box<dyn Error>) {
        self.state.error_popup = Some(err);
    }

    /// Shows a warning window, closed by the user or with the other overlays
    pub fn pass_warning(&mut self, warning: String) {
        self.state.warning_popup = Some(warning);
    }

    pub fn unwrap_result<T: Default, E: Error + 'static>(&mut self, res: Result<T, E>) -> T {
        match res {
            Ok(x) => x,
            Err(e) => {
                self.pass_error(Box::new(e));
                Default::default()
            }
        }
    }

    fn create_new_config(&mut self) -> Option<(&Path, std::fs::File)> {
        let Some(path) = self.state.config_load.path.as_ref() else {
            self.pass_error(Box::new(config::ConfigLoadError::NoConfigPath));
            return None;
        };

        if let Some(parent) = path.parent() {
            match std::fs::create_dir_all(parent) {
                Ok(()) => (),
                Err(e) => {
                    self.pass_error(Box::new(e));
                    return None;
                }
            }
        }
        match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
            Ok(file) => {
                let Some(path) = self.state.config_load.path.as_ref() else {
                    unreachable!()
                };
                Some((path, file))
            }
            Err(e) => {
                self.pass_error(Box::new(e));
                None
            }
        }
    }

    fn run_config_ui_action(&mut self, action: ConfigUiAction) {
        match action {
            ConfigUiAction::Close => self.state.config_ui = None,
            ConfigUiAction::Reload => self.state.reload_config(),
            ConfigUiAction::CreateEmptyConfig => {
                if self.create_new_config().is_some() {
                    self.state.reload_config();
                }
            }
            ConfigUiAction::CreateDefaultConfig => {
                let Some((path, mut file)) = self.create_new_config() else {
                    return;
                };
                match file.write_all(crate::assets::DEFAULT_CONFIG_FILE.as_bytes()) {
                    Ok(()) => {
                        drop(file);
                        self.state.reload_config();
                    }
                    Err(write_err) => match std::fs::remove_file(path) {
                        Ok(()) => self.pass_error(Box::new(write_err)),
                        Err(rm_err) => {
                            let path = format!("{path:?}");
                            self.pass_error(
                                format!(
                                    "\
                                Failed to create default config. \n\
                                The config file {path} was successfully created, \
                                but we failed to write in it because of [{write_err}], \
                                then tried to remove it since it might contain invalid data, \
                                and that failed too: [{rm_err}]\n\
                                You may try to remove or clean up the file yourself."
                                )
                                .into(),
                            );
                        }
                    },
                }
            }
            ConfigUiAction::OpenConfigFile => {
                if let Some(path) = &self.state.config_load.path {
                    self.unwrap_result(opener::open(path))
                } else {
                    // only fails when we don't have a path for the config file,
                    // trying to reload will open the config error box or show
                    // a notification that the config file is still invalid if
                    // it was already open
                    self.state.reload_config();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save_state::SaveStateError;
    use crate::save_state::test_utils::{setup, tick};
    use test_utils::test_picker;

    #[test]
    fn arrows_move_the_selection_and_enter_loads() {
        let mut picker = test_picker(&egui::Context::default());

        for (key, selected) in [
            (SdlKeycode::Right, 1),
            (SdlKeycode::Down, 6),
            (SdlKeycode::Left, 5),
            (SdlKeycode::Up, 0),
        ] {
            assert!(Gui::drive_save_state_picker(&mut picker, key), "{key}");
            assert_eq!(picker.selected, selected, "after {key}");
        }
        assert!(Gui::drive_save_state_picker(
            &mut picker,
            SdlKeycode::Return
        ));
        assert_eq!(picker.action, Some(SlotAction::Load(1)));

        picker.action = None;
        assert!(Gui::drive_save_state_picker(
            &mut picker,
            SdlKeycode::KpEnter
        ));
        assert_eq!(picker.action, Some(SlotAction::Load(1)));
    }

    #[test]
    fn other_keys_are_left_to_the_game() {
        let mut picker = test_picker(&egui::Context::default());

        for key in [
            SdlKeycode::Z,
            SdlKeycode::Space,
            SdlKeycode::Escape,
            SdlKeycode::F4,
        ] {
            assert!(!Gui::drive_save_state_picker(&mut picker, key), "{key}");
        }
        assert_eq!(picker.selected, 0);
        assert_eq!(picker.action, None);
    }

    #[test]
    fn picker_entries_show_the_slots_and_their_settings() {
        let (snes, mut states, _root) = setup();
        states.save(&snes).unwrap();
        tick();
        states.save(&snes).unwrap();
        states.rename(2, "boss").unwrap();
        states.set_locked(2, true).unwrap();
        std::fs::write(states.slot_path(5), b"damaged").unwrap();
        states.refresh();
        let ctx = egui::Context::default();

        let first = picker_entry(&ctx, &states, 1);
        let PickerContent::Saved {
            created_at,
            file_size,
            screen,
        } = &first.content
        else {
            panic!("slot 1 holds a save state");
        };
        assert_eq!(Some(*created_at), states.slot(1).time());
        assert_eq!(
            *file_size,
            std::fs::metadata(states.slot_path(1)).unwrap().len()
        );
        assert_eq!(screen.size(), [FRAMEBUFFER_WIDTH, FRAMEBUFFER_HEIGHT]);
        assert_eq!((first.slot, first.name.as_str()), (1, ""));
        assert!(!first.locked && !first.latest);

        let second = picker_entry(&ctx, &states, 2);
        assert_eq!(second.name, "boss");
        assert!(second.locked && second.latest);

        let PickerContent::Unreadable { reason, .. } = picker_entry(&ctx, &states, 5).content
        else {
            panic!("slot 5 is damaged");
        };
        assert_eq!(reason, SaveStateError::NotASaveState.to_string());
        assert!(matches!(
            picker_entry(&ctx, &states, 9).content,
            PickerContent::Empty
        ));
    }
}
