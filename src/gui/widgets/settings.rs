use std::path::Path;

use egui_sdl2::egui::{self, RichText};
use enumset::EnumSet;

use crate::config::input::{InputBinding, Player, PlayerInput};
use crate::config::{ConfigLoadError, GuiContext, LoadedConfig};
use crate::gui::command::Command;
use crate::gui::settings::{
    BindMode, BindTarget, SettingsAction, SettingsPage, SettingsTab, button_label,
};
use crate::gui::show_os_string::show_os_string;

/// The settings page, filling what `ui` has left (everything under the menu
/// bar), with its tabs along the top. `config` is the loaded configuration
/// file, shown in the about tab.
pub fn settings_page(ui: &mut egui::Ui, page: &mut SettingsPage, config: &LoadedConfig) {
    egui::CentralPanel::default().frame(sheet_frame(ui)).show(ui, |ui| {
        let under_tabs = egui::Margin {
            bottom: ui.spacing().window_margin.top,
            ..egui::Margin::ZERO
        };
        let tabs = egui::Panel::top("settings_tabs")
            .frame(egui::Frame::new().inner_margin(under_tabs))
            .show_separator_line(false)
            .show(ui, |ui| tab_bar(ui, page, config))
            .response;
        section_line(ui, tabs.rect.x_range(), tabs.rect.bottom());
        let above_footer = egui::Margin {
            top: ui.spacing().window_margin.top,
            ..egui::Margin::ZERO
        };
        let footer = egui::Panel::bottom("settings_footer")
            .frame(egui::Frame::new().inner_margin(above_footer))
            .show_separator_line(false)
            .show(ui, |ui| footer(ui, page, config))
            .response;
        section_line(ui, footer.rect.x_range(), footer.rect.top());
        egui::CentralPanel::no_frame().show(ui, |ui| {
            egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                // Measured before anything can widen the content.
                let row_width = ui.available_width();
                match page.tab {
                    SettingsTab::General => general_tab(ui, page),
                    SettingsTab::Input => input_tab(ui, page, row_width),
                    SettingsTab::Hotkeys => hotkeys_tab(ui, page, row_width),
                    SettingsTab::About => about_tab(ui, page, config, row_width),
                }
            });
        });
    });
    if page.confirming_overwrite {
        overwrite_question(ui.ctx(), page);
    }
}

/// The question asked before saving over a configuration file that couldn't
/// be loaded, over the whole window: Cancel keeps the file as it is, Overwrite saves.
fn overwrite_question(ctx: &egui::Context, page: &mut SettingsPage) {
    let width = (ctx.content_rect().width() * 0.6).min(600.0);
    let modal = egui::Modal::new(egui::Id::new("settings_overwrite")).show(ctx, |ui| {
        ui.set_width(width);
        ui.heading("Overwrite the configuration file?");
        ui.add_space(6.0);
        let text = "It couldn't be loaded, so the settings shown here started from the \
            defaults settings. Saving replaces the whole file with them, and what it holds \
            now will be lost.";
        ui.add(egui::Label::new(text).wrap());
        ui.add_space(12.0);
        let mut overwrite = None;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let warn = ui.visuals().warn_fg_color;
                if ui.button(RichText::new("Overwrite").color(warn)).clicked() {
                    overwrite = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    overwrite = Some(false);
                }
            });
        });
        overwrite
    });
    // Clicking outside or Escape cancels.
    let overwrite = modal.inner.or(modal.should_close().then_some(false));
    if let Some(overwrite) = overwrite {
        page.confirming_overwrite = false;
        if overwrite {
            page.action = Some(SettingsAction::Save);
        }
    }
}

/// The line between the content and the tabs or the footer: thicker and
/// darker than the lines between rows, to set them apart.
fn section_line(ui: &egui::Ui, x_range: egui::Rangef, y: f32) {
    let stroke = egui::Stroke::new(2.0, ui.visuals().weak_text_color());
    ui.painter().hline(x_range, y, stroke);
}

/// The frame of the page: a sheet set apart from the window's edges, with
/// an outline and a shadow like a window.
fn sheet_frame(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::window(ui.style()).outer_margin(12)
}

/// The tabs, then the cross closing the page. The about tab is orange
/// when the configuration file couldn't be loaded.
fn tab_bar(ui: &mut egui::Ui, page: &mut SettingsPage, config: &LoadedConfig) {
    ui.horizontal(|ui| {
        for tab in SettingsTab::ALL {
            let mut label = RichText::new(tab.label());
            if tab == SettingsTab::About && config.problem().is_some() {
                label = label.color(ui.visuals().warn_fg_color);
            }
            if ui.selectable_label(page.tab == tab, label).clicked() {
                page.select_tab(tab);
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if close_cross(ui).on_hover_text("Close (Esc)").clicked() {
                page.action = Some(SettingsAction::Close);
            }
        });
    });
}

/// The bar along the bottom: Reset to defaults for the current tab if it has
/// settings, then whether the draft has unsaved changes, Revert and Save.
/// Each button is greyed out when it has nothing to do.
fn footer(ui: &mut egui::Ui, page: &mut SettingsPage, config: &LoadedConfig) {
    let size = egui::vec2(80.0, 24.0);
    let changes = page.has_changes();
    ui.horizontal(|ui| {
        if let Some(hint) = reset_hint(page) {
            let reset = egui::Button::new("Reset to defaults").min_size(size);
            if ui
                .add_enabled(page.can_reset_tab(), reset)
                .on_hover_text(hint)
                .clicked()
            {
                page.reset_tab();
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(changes, egui::Button::new("Save").min_size(size))
                .clicked()
            {
                page.ask_save(config);
            }
            if ui
                .add_enabled(changes, egui::Button::new("Revert").min_size(size))
                .clicked()
            {
                page.revert();
            }
            if changes {
                ui.colored_label(ui.visuals().warn_fg_color, "Unsaved changes");
            } else {
                ui.weak("No changes");
            }
        });
    });
}

/// What Reset to defaults puts back in the current tab, `None` if it has
/// no settings.
fn reset_hint(page: &SettingsPage) -> Option<String> {
    match page.tab {
        SettingsTab::General => Some("Puts back the default options of this tab".to_owned()),
        SettingsTab::Input => Some(format!(
            "Puts back the default inputs of {}",
            page.player.label()
        )),
        SettingsTab::Hotkeys => Some("Puts back the default hotkeys".to_owned()),
        SettingsTab::About => None,
    }
}

/// A cross like the one closing egui windows, which egui keeps private.
fn close_cross(ui: &mut egui::Ui) -> egui::Response {
    let side = ui.text_style_height(&egui::TextStyle::Body);
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), "Close settings")
    });

    let visuals = ui.style().interact(&response);
    let rect = rect.shrink(2.0).expand(visuals.expansion);
    let stroke = visuals.fg_stroke;
    let painter = ui.painter();
    painter.line_segment([rect.left_top(), rect.right_bottom()], stroke);
    painter.line_segment([rect.right_top(), rect.left_bottom()], stroke);
    response
}

/// What `pause_when` calls `context`.
fn pause_reason(context: GuiContext) -> &'static str {
    match context {
        GuiContext::Navbar => "A menu or a window is open",
        GuiContext::PermRequest => "A plugin asks for permissions",
        GuiContext::ErrorPopup => "An error is shown",
        GuiContext::RomInfo => "The ROM information is shown",
        GuiContext::SaveState => "The save state window is open",
        GuiContext::Settings => "The settings are open",
    }
}

/// The general tab: the options that are neither inputs nor hotkeys.
fn general_tab(ui: &mut egui::Ui, page: &mut SettingsPage) {
    ui.add_space(6.0);
    egui::Grid::new("settings_general")
        .num_columns(2)
        .spacing([24.0, 8.0])
        .show(ui, |ui| {
            ui.label("Pause the game when");
            ui.vertical(|ui| {
                let pause_when = &mut page.draft.general.pause_when;
                for context in EnumSet::<GuiContext>::all() {
                    let mut on = pause_when.contains(context);
                    if ui.checkbox(&mut on, pause_reason(context)).changed() {
                        if on {
                            pause_when.insert(context);
                        } else {
                            pause_when.remove(context);
                        }
                    }
                }
            });
            ui.end_row();
        });
}

/// The about tab, `row_width` wide: the configuration file, then R-SNES
/// itself, each under a heading.
fn about_tab(ui: &mut egui::Ui, page: &mut SettingsPage, file: &LoadedConfig, row_width: f32) {
    let names = ["Location", "Status", "Version", "License", "Website"];
    let field_names = FieldNames {
        width: name_column_width(ui, names),
        right_edge: ui.cursor().min.x + row_width,
    };
    ui.add_space(12.0);
    section_heading(ui, "Configuration file", row_width);
    config_file_section(ui, page, file, field_names);
    ui.add_space(24.0);
    section_heading(ui, "R-SNES", row_width);
    rsnes_section(ui, page, field_names);
}

/// A heading `row_width` wide, with a line under it.
fn section_heading(ui: &mut egui::Ui, title: &str, row_width: f32) {
    ui.heading(title);
    row_separator(ui, row_width);
    ui.add_space(6.0);
}

/// Where the fields of the about tab go.
#[derive(Clone, Copy)]
struct FieldNames {
    /// The width of the column of names.
    width: f32,
    /// Where values stop and wrap.
    right_edge: f32,
}

/// A row of the about tab: `name`, then what `add_value` adds, one under
/// the other. Both start at the top, so the name stays on the first line
/// of a value spanning several.
fn field(ui: &mut egui::Ui, names: FieldNames, name: &str, add_value: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal_top(|ui| {
        let name_width = ui.label(name).rect.width();
        ui.add_space((names.width - name_width).max(0.0));
        ui.vertical(|ui| {
            ui.set_max_width(names.right_edge - ui.cursor().min.x);
            add_value(ui);
        });
    });
    ui.add_space(6.0);
}

/// Where the configuration file is and whether it was loaded, with buttons
/// to open, create or reload it.
fn config_file_section(
    ui: &mut egui::Ui,
    page: &mut SettingsPage,
    file: &LoadedConfig,
    names: FieldNames,
) {
    let Some(path) = &file.path else {
        let text = "No folder was found to keep it in, \
            so the default settings are used and can't be saved.";
        ui.vertical(|ui| {
            ui.set_max_width(names.right_edge - ui.cursor().min.x);
            let warn = ui.visuals().warn_fg_color;
            ui.add(egui::Label::new(RichText::new(text).color(warn)).wrap());
        });
        return;
    };
    let missing = file.error.as_ref().is_some_and(ConfigLoadError::is_missing_file);
    field(ui, names, "Location", |ui| {
        show_os_string(ui, path.as_os_str());
        ui.horizontal(|ui| location_buttons(ui, page, path, missing));
    });
    field(ui, names, "Status", |ui| {
        file_status(ui, file, missing);
        let reload = ui
            .button("Reload")
            .on_hover_text("Reads the file again. Unsaved changes are lost.");
        if reload.clicked() {
            page.action = Some(SettingsAction::ReloadConfig);
        }
    });
}

/// The version of R-SNES, its license and its website.
fn rsnes_section(ui: &mut egui::Ui, page: &mut SettingsPage, names: FieldNames) {
    field(ui, names, "Version", |ui| {
        ui.label(env!("CARGO_PKG_VERSION"));
    });
    field(ui, names, "License", |ui| {
        ui.label(env!("CARGO_PKG_LICENSE"));
    });
    field(ui, names, "Website", |ui| {
        let link = ui
            .link(env!("CARGO_PKG_HOMEPAGE"))
            .on_hover_text("Opens it in the browser");
        if link.clicked() {
            page.action = Some(SettingsAction::OpenWebsite);
        }
    });
}

/// The buttons under the path: Create file if it is `missing`, else Open
/// file and Open folder, then Copy path.
fn location_buttons(ui: &mut egui::Ui, page: &mut SettingsPage, path: &Path, missing: bool) {
    if missing {
        let create = ui
            .button("Create file")
            .on_hover_text("Writes every default setting in the file.");
        if create.clicked() {
            page.action = Some(SettingsAction::CreateConfigFile);
        }
    } else {
        let open = ui
            .button("Open file")
            .on_hover_text("Opens the file with the default editing app.");
        if open.clicked() {
            page.action = Some(SettingsAction::OpenConfigFile);
        }
        let folder = ui
            .button("Open folder")
            .on_hover_text("Shows the folder of the file in the file manager.");
        if folder.clicked() {
            page.action = Some(SettingsAction::OpenConfigFolder);
        }
    }
    if ui.button("Copy path").clicked() {
        ui.ctx().copy_text(path.to_string_lossy().into_owned());
    }
}

/// Whether the file was loaded, and why not if so.
fn file_status(ui: &mut egui::Ui, file: &LoadedConfig, missing: bool) {
    let warn = ui.visuals().warn_fg_color;
    if missing {
        let text = "Not created yet, the default settings are used.";
        ui.add(egui::Label::new(RichText::new(text).weak()).wrap());
    }
    let text = "Error, the default settings are used.";
    match file.problem() {
        Some(ConfigLoadError::TomlError(error, _)) => {
            ui.add(egui::Label::new(RichText::new(text).color(warn)).wrap());
            error_details(ui, error);
        }
        Some(ConfigLoadError::IoError(error, _)) => {
            ui.add(egui::Label::new(RichText::new(text).color(warn)).wrap());
            error_details(ui, error);
        }
        Some(ConfigLoadError::NoConfigPath) => {}
        None if missing => {}
        None => {
            ui.label("Loaded, the settings shown come from it.");
        }
    }
}

/// The text of `error`, folded away until asked for.
fn error_details(ui: &mut egui::Ui, error: &dyn std::error::Error) {
    /// The empty space above capital letters in a line of text.
    const BLANK_ABOVE_LETTERS: f32 = 2.0;
    let spacing = ui.spacing().clone();
    ui.add_space(-BLANK_ABOVE_LETTERS);
    let details = ui
        .scope(|ui| {
            // Only as tall as its text.
            ui.spacing_mut().interact_size.y = 0.0;
            ui.spacing_mut().button_padding.y = 0.0;
            egui::CollapsingHeader::new("Details")
                .id_salt("config_error_details")
                .show(ui, |ui| {
                    *ui.spacing_mut() = spacing;
                    ui.code(error.to_string());
                })
        })
        .inner;
    if details.fully_closed() {
        ui.add_space(2.5 - BLANK_ABOVE_LETTERS);
    }
}

/// The input tab: a player picker, then one row per SNES button of that
/// player, `row_width` wide.
fn input_tab(ui: &mut egui::Ui, page: &mut SettingsPage, row_width: f32) {
    ui.add_space(12.0);
    player_picker(ui, page, row_width);
    ui.add_space(12.0);
    let name_width = name_column_width(ui, PlayerInput::BUTTONS.map(button_label));
    for button in PlayerInput::BUTTONS {
        row_separator(ui, row_width);
        let target = BindTarget::Button {
            player: page.player,
            button,
        };
        binding_row(
            ui,
            page,
            target,
            button_label(button),
            name_width,
            row_width,
        );
    }
    ui.add_space(2.5);
}

/// The hotkeys tab: one row per command, `row_width` wide.
fn hotkeys_tab(ui: &mut egui::Ui, page: &mut SettingsPage, row_width: f32) {
    ui.add_space(3.5);
    let name_width = name_column_width(ui, Command::ALL.iter().map(|cmd| cmd.description()));
    for (index, &cmd) in Command::ALL.iter().enumerate() {
        if index > 0 {
            row_separator(ui, row_width);
        }
        binding_row(
            ui,
            page,
            BindTarget::Hotkey(cmd),
            cmd.description(),
            name_width,
            row_width,
        );
    }
    ui.add_space(2.5);
}

/// The width of the name column of binding rows: the longest of `names`,
/// with a gap before the inputs.
fn name_column_width<'a>(ui: &egui::Ui, names: impl IntoIterator<Item = &'a str>) -> f32 {
    names.into_iter().map(|name| text_width(ui, name)).fold(0.0, f32::max) + 12.0
}

/// The players to pick from, centered in `row_width`: outlined buttons,
/// the shown one filled, unlike the tabs above them so they stand out.
fn player_picker(ui: &mut egui::Ui, page: &mut SettingsPage, row_width: f32) {
    const MIN_SIZE: egui::Vec2 = egui::vec2(80.0, 24.0);
    const SPACING: f32 = 16.0;
    let players = EnumSet::<Player>::all();
    let width: f32 = players
        .iter()
        .map(|player| button_width(ui, &player.label()).max(MIN_SIZE.x) + SPACING)
        .sum::<f32>()
        - SPACING;

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SPACING;
        ui.add_space(((row_width - width) / 2.0).max(0.0));
        for player in players {
            let button = egui::Button::new(player.label())
                .selected(page.player == player)
                .min_size(MIN_SIZE);
            if ui.add(button).clicked() {
                page.select_player(player);
            }
        }
    });
}

/// A thin line between two binding rows, `row_width` wide.
fn row_separator(ui: &mut egui::Ui, row_width: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(row_width, 1.0), egui::Sense::hover());
    let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
    ui.painter().hline(rect.x_range(), rect.center().y, stroke);
}

/// What was clicked in a binding row.
enum RowClick {
    /// The row itself, or its + button.
    Listen(BindMode),
    /// The × of an input.
    Remove(usize),
    Clear,
}

/// One row of the input or hotkeys tab, `row_width` wide: what is bound (`name`, in a
/// column `name_width` wide at most), then its inputs, wrapping onto more
/// lines if needed, then buttons to add an input or clear them. Clicking the
/// row makes it wait for an input to replace them.
fn binding_row(
    ui: &mut egui::Ui,
    page: &mut SettingsPage,
    target: BindTarget,
    name: &str,
    name_width: f32,
    row_width: f32,
) {
    const MARGIN: i8 = 6;
    let waiting = page.listening.as_ref().filter(|l| l.target == target).map(|l| l.mode);
    let mut click = None;

    // The background goes under the row, but its color depends on the
    // row's response: keep its place, fill it in afterwards.
    let background = ui.painter().add(egui::Shape::Noop);
    let row = ui.scope_builder(
        egui::UiBuilder::new()
            .id_salt(("binding_row", name))
            .sense(egui::Sense::click()),
        |ui| {
            // Clicks on the labels go to the row instead of selecting text.
            ui.style_mut().interaction.selectable_labels = false;
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(MARGIN, 3))
                .show(ui, |ui| {
                    let width = row_width - 2.0 * f32::from(MARGIN);
                    ui.set_width(width);
                    ui.horizontal(|ui| {
                        let height = ui.spacing().interact_size.y;
                        let spacing = ui.spacing().item_spacing.x;
                        let name_width = name_width.min(width * 0.35);
                        ui.allocate_ui_with_layout(
                            egui::vec2(name_width, height),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_width(name_width);
                                ui.add(egui::Label::new(name).truncate());
                            },
                        );

                        let buttons_width =
                            button_width(ui, "+") + spacing + button_width(ui, "Clear");
                        let inputs_width =
                            (width - name_width - buttons_width - 2.0 * spacing).max(40.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(inputs_width, height),
                            egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
                            |ui| {
                                ui.set_width(inputs_width);
                                if let Some(mode) = waiting {
                                    let verb = match mode {
                                        BindMode::Replace => "Press the new input",
                                        BindMode::Add => "Press the input to add",
                                    };
                                    ui.label(
                                        RichText::new(format!("{verb}... (Esc cancels)"))
                                            .italics()
                                            .strong(),
                                    );
                                    return;
                                }
                                let inputs = target.inputs(&page.draft);
                                if inputs.is_empty() {
                                    ui.label(RichText::new("Not bound").weak());
                                }
                                for (index, &input) in inputs.iter().enumerate() {
                                    // egui can't wrap a frame: wrap by hand.
                                    let fits =
                                        ui.available_size_before_wrap().x >= chip_width(ui, input);
                                    if index > 0 && !fits {
                                        ui.end_row();
                                    }
                                    if input_chip(ui, page, target, input) {
                                        click = Some(RowClick::Remove(index));
                                    }
                                }
                            },
                        );

                        if waiting.is_some() {
                            return;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let bound = !target.inputs(&page.draft).is_empty();
                            let clear = ui.add_enabled(bound, egui::Button::new("Clear"));
                            if clear.on_hover_text("Remove every input").clicked() {
                                click = Some(RowClick::Clear);
                            }
                            if ui.button("+").on_hover_text("Add an input").clicked() {
                                click = Some(RowClick::Listen(BindMode::Add));
                            }
                        });
                    });
                });
        },
    );
    let row = row.response;

    let visuals = ui.visuals();
    let fill = if waiting.is_some() {
        visuals.selection.bg_fill.gamma_multiply(0.35)
    } else if row.contains_pointer() && page.listening.is_none() {
        visuals.widgets.hovered.weak_bg_fill
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter().set(
        background,
        egui::Shape::rect_filled(row.rect, visuals.widgets.hovered.corner_radius, fill),
    );

    if row.clicked() && waiting.is_none() {
        click = Some(RowClick::Listen(BindMode::Replace));
    }
    match click {
        Some(RowClick::Listen(mode)) => page.listen(target, mode),
        Some(RowClick::Remove(index)) => {
            target.inputs_mut(&mut page.draft).remove(index);
        }
        Some(RowClick::Clear) => target.inputs_mut(&mut page.draft).clear(),
        None => {}
    }
}

/// The width `text` takes in the body font.
fn text_width(ui: &egui::Ui, text: &str) -> f32 {
    egui::WidgetText::from(text)
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        )
        .size()
        .x
}

/// The width a button showing `text` takes.
fn button_width(ui: &egui::Ui, text: &str) -> f32 {
    text_width(ui, text) + 2.0 * ui.spacing().button_padding.x
}

/// Margin between the frame of [`input_chip`] and its content.
const CHIP_MARGIN: i8 = 6;

/// The width [`input_chip`] takes for `input`.
fn chip_width(ui: &egui::Ui, input: InputBinding) -> f32 {
    // + spacing between label and ×, margins, and the stroke on both sides.
    text_width(ui, &input.label())
        + 4.0
        + button_width(ui, "×")
        + 2.0 * f32::from(CHIP_MARGIN)
        + 3.0
}

/// One input of `target`'s row, with a × to remove it. Outlined when the
/// input also triggers something else. Returns whether the × was clicked.
fn input_chip(
    ui: &mut egui::Ui,
    page: &SettingsPage,
    target: BindTarget,
    input: InputBinding,
) -> bool {
    let conflicts = target.conflicts(&page.draft, input);
    let visuals = ui.visuals();
    let stroke = if conflicts.is_empty() {
        visuals.widgets.noninteractive.bg_stroke
    } else {
        egui::Stroke::new(1.5, visuals.warn_fg_color)
    };

    let mut removed = false;
    let chip = egui::Frame::new()
        .fill(visuals.widgets.inactive.weak_bg_fill)
        .stroke(stroke)
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(CHIP_MARGIN, 1))
        .show(ui, |ui| {
            // A chip never breaks: the row wraps whole chips instead.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.label(input.label());
                removed = ui.small_button("×").on_hover_text("Remove").clicked();
            });
        })
        .response;

    if !conflicts.is_empty() {
        let others: Vec<String> = conflicts.iter().map(|other| other.label()).collect();
        chip.on_hover_text(format!("Also bound to {}", others.join(", ")));
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RSnesConfig;
    use crate::gui::test_utils::{click, is_disabled};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    fn harness() -> Harness<'static, SettingsPage> {
        let mut harness = Harness::builder()
            .with_size(crate::gui::Gui::START_GAME_AREA)
            .build_ui_state(
                |ui, page: &mut SettingsPage| settings_page(ui, page, &LoadedConfig::default()),
                SettingsPage::new(RSnesConfig::default()),
            );
        harness.run();
        harness
    }

    #[test]
    fn test_the_top_bar_switches_tabs() {
        let mut harness = harness();
        assert_eq!(harness.state().tab, SettingsTab::General);

        harness.get_by_label("Input").click();
        harness.run();
        assert_eq!(harness.state().tab, SettingsTab::Input);

        harness.get_by_label("Hotkeys").click();
        harness.run();
        assert_eq!(harness.state().tab, SettingsTab::Hotkeys);

        harness.get_by_label("About").click();
        harness.run();
        assert_eq!(harness.state().tab, SettingsTab::About);
    }

    #[test]
    fn test_the_cross_asks_to_close() {
        let mut harness = harness();
        click(&mut harness, "Close settings");
        assert_eq!(harness.state().action, Some(SettingsAction::Close));
    }

    #[test]
    fn test_the_footer_tells_if_there_are_unsaved_changes() {
        let mut harness = harness();
        harness.get_by_label("No changes");

        harness.get_by_label("A menu or a window is open").click();
        harness.run();
        harness.get_by_label("Unsaved changes");
    }

    #[test]
    fn test_save_asks_to_save() {
        let mut harness = harness();
        harness.get_by_label("A menu or a window is open").click();
        harness.run();
        click(&mut harness, "Save");
        assert_eq!(harness.state().action, Some(SettingsAction::Save));
    }

    #[test]
    fn test_save_and_revert_are_greyed_out_without_changes() {
        let mut harness = harness();
        assert!(is_disabled(&harness, "Save"));
        assert!(is_disabled(&harness, "Revert"));

        harness.get_by_label("A menu or a window is open").click();
        harness.run();
        assert!(!is_disabled(&harness, "Save"));
        assert!(!is_disabled(&harness, "Revert"));
    }

    #[test]
    fn test_revert_throws_away_the_changes() {
        let mut harness = harness();
        harness.get_by_label("A menu or a window is open").click();
        harness.run();

        click(&mut harness, "Revert");
        assert!(!harness.state().has_changes());
        harness.get_by_label("No changes");
    }

    #[test]
    fn test_reset_to_defaults_resets_the_tab() {
        let mut harness = harness();
        assert!(is_disabled(&harness, "Reset to defaults"));

        harness.get_by_label("A menu or a window is open").click();
        harness.run();
        click(&mut harness, "Reset to defaults");
        assert!(!harness.state().has_changes());
        assert!(is_disabled(&harness, "Reset to defaults"));
    }

    #[test]
    fn test_reset_to_defaults_only_resets_the_shown_player() {
        let mut harness = input_harness();
        harness.state_mut().draft.input.player1.a.clear();
        harness.run();
        harness.get_by_label("Player 2").click();
        harness.run();
        assert!(is_disabled(&harness, "Reset to defaults"));

        harness.get_by_label("Player 1").click();
        harness.run();
        click(&mut harness, "Reset to defaults");
        assert!(!harness.state().has_changes());
    }

    /// The about tab, showing `file` as the loaded configuration file.
    fn file_harness(file: LoadedConfig) -> Harness<'static, (SettingsPage, LoadedConfig)> {
        let mut page = SettingsPage::new(file.config.clone());
        page.select_tab(SettingsTab::About);
        let mut harness = Harness::builder()
            .with_size(crate::gui::Gui::START_GAME_AREA)
            .build_ui_state(
                |ui, (page, file): &mut (SettingsPage, LoadedConfig)| settings_page(ui, page, file),
                (page, file),
            );
        harness.run();
        harness
    }

    fn failed_load(error: ConfigLoadError) -> LoadedConfig {
        LoadedConfig {
            path: Some("r-snes_config.toml".into()),
            error: Some(error),
            ..Default::default()
        }
    }

    #[test]
    fn test_a_missing_config_file_can_be_created() {
        let not_found = std::io::Error::from(std::io::ErrorKind::NotFound);
        let mut harness = file_harness(failed_load(ConfigLoadError::IoError(
            not_found,
            "r-snes_config.toml".into(),
        )));
        harness.get_by_label_contains("Not created yet");
        assert!(harness.query_by_label("Open file").is_none());

        click(&mut harness, "Create file");
        assert_eq!(
            harness.state().0.action,
            Some(SettingsAction::CreateConfigFile)
        );
    }

    #[test]
    fn test_a_broken_config_file_shows_its_error_and_opens() {
        let error = toml::de::from_str::<RSnesConfig>("nope").unwrap_err();
        let error_text = error.to_string();
        let mut harness = file_harness(failed_load(ConfigLoadError::TomlError(
            error,
            "r-snes_config.toml".into(),
        )));
        harness.get_by_label("Error, the default settings are used.");
        assert!(harness.query_by_label(&error_text).is_none(), "folded");

        harness.get_by_label("Details").click();
        harness.run();
        harness.get_by_label(&error_text);

        click(&mut harness, "Open file");
        assert_eq!(
            harness.state().0.action,
            Some(SettingsAction::OpenConfigFile)
        );
    }

    /// The about tab of a file that has an error, with an unsaved change.
    fn broken_file_harness() -> Harness<'static, (SettingsPage, LoadedConfig)> {
        let error = toml::de::from_str::<RSnesConfig>("nope").unwrap_err();
        let mut harness = file_harness(failed_load(ConfigLoadError::TomlError(
            error,
            "r-snes_config.toml".into(),
        )));
        harness.state_mut().0.draft.general.pause_when.clear();
        harness.run();
        harness
    }

    #[test]
    fn test_saving_over_a_broken_file_asks_before_overwriting_it() {
        let mut harness = broken_file_harness();
        click(&mut harness, "Save");
        harness.get_by_label("Overwrite the configuration file?");
        assert_eq!(harness.state().0.action, None);

        click(&mut harness, "Overwrite");
        assert_eq!(harness.state().0.action, Some(SettingsAction::Save));
        assert!(!harness.state().0.confirming_overwrite);
    }

    #[test]
    fn test_the_overwrite_question_widens_with_the_window() {
        for (window, question) in [(500.0, 300.0), (800.0, 480.0), (2000.0, 600.0)] {
            let mut harness = broken_file_harness();
            harness.set_size(egui::vec2(window, 600.0));
            harness.run();
            click(&mut harness, "Save");
            // From the left of its title to the right of its last button.
            let left = harness
                .get_by_label("Overwrite the configuration file?")
                .rect()
                .left();
            let right = harness.get_by_label("Overwrite").rect().right();
            let width = right - left;
            assert!((width - question).abs() < 1.0, "{window}: {width}");
        }
    }

    #[test]
    fn test_cancel_keeps_the_broken_file() {
        let mut harness = broken_file_harness();
        click(&mut harness, "Save");
        click(&mut harness, "Cancel");
        assert_eq!(harness.state().0.action, None);
        assert!(!harness.state().0.confirming_overwrite);
        assert!(harness.query_by_label("Overwrite the configuration file?").is_none());
    }

    #[test]
    fn test_reload_asks_to_read_the_file_again() {
        let mut harness = file_harness(LoadedConfig {
            path: Some("r-snes_config.toml".into()),
            ..Default::default()
        });
        harness.get_by_label("r-snes_config.toml");
        assert!(harness.query_by_label("Create file").is_none());

        click(&mut harness, "Reload");
        assert_eq!(harness.state().0.action, Some(SettingsAction::ReloadConfig));
    }

    #[test]
    fn test_open_folder_asks_to_open_the_folder_of_the_file() {
        let mut harness = file_harness(LoadedConfig {
            path: Some("r-snes_config.toml".into()),
            ..Default::default()
        });
        click(&mut harness, "Open folder");
        assert_eq!(
            harness.state().0.action,
            Some(SettingsAction::OpenConfigFolder)
        );
    }

    #[test]
    fn test_without_a_folder_the_config_file_section_only_explains_why() {
        let harness = file_harness(LoadedConfig::default());
        harness.get_by_label_contains("No folder was found");
        assert!(harness.query_by_label("Reload").is_none());
        harness.get_by_label("Version");
    }

    #[test]
    fn test_the_about_tab_shows_the_version() {
        let harness = file_harness(LoadedConfig::default());
        harness.get_by_label(env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn test_the_website_link_asks_to_open_it() {
        let mut harness = file_harness(LoadedConfig::default());
        harness.get_by_label(env!("CARGO_PKG_HOMEPAGE")).click();
        harness.run();
        assert_eq!(harness.state().0.action, Some(SettingsAction::OpenWebsite));
    }

    #[test]
    fn test_the_about_tab_has_no_reset_button() {
        let harness = file_harness(LoadedConfig::default());
        assert!(harness.query_by_label("Reset to defaults").is_none());
        harness.get_by_label("Save");
    }

    #[test]
    fn test_the_general_tab_edits_when_the_game_pauses() {
        let mut harness = harness();
        assert!(harness.state().draft.general.pause_when.contains(GuiContext::Navbar));

        harness.get_by_label("A menu or a window is open").click();
        harness.run();
        assert!(!harness.state().draft.general.pause_when.contains(GuiContext::Navbar));

        harness.get_by_label("A menu or a window is open").click();
        harness.run();
        assert!(harness.state().draft.general.pause_when.contains(GuiContext::Navbar));
    }

    /// The input tab, in a window tall enough to show every row.
    fn input_harness() -> Harness<'static, SettingsPage> {
        let mut harness = harness();
        harness.set_size(egui::vec2(512.0, 700.0));
        harness.state_mut().select_tab(SettingsTab::Input);
        harness.run();
        harness
    }

    #[test]
    fn test_the_input_tab_shows_the_inputs_of_the_chosen_player() {
        let mut harness = input_harness();
        harness.get_by_label("Select");
        harness.get_by_label("Pad D-pad Up");
        // Player 1's Start key.
        harness.get_by_label("Return");

        harness.get_by_label("Player 2").click();
        harness.run();

        assert_eq!(harness.state().player, Player::Two);
        harness.get_by_label("Pad D-pad Up");
        assert!(harness.query_by_label("Return").is_none());
    }

    #[test]
    fn test_the_cross_removes_an_input() {
        let mut harness = input_harness();
        let before = harness.state().draft.input.player1.up.clone();

        harness.get_all_by_label("×").next().unwrap().click();
        harness.run();

        assert_eq!(harness.state().draft.input.player1.up, before[1..]);
    }

    #[test]
    fn test_clear_removes_every_input_of_a_row() {
        let mut harness = input_harness();

        harness.get_all_by_label("Clear").next().unwrap().click();
        harness.run();

        assert_eq!(harness.state().draft.input.player1.up, []);
        harness.get_by_label("Not bound");
    }

    const P1_UP: BindTarget = BindTarget::Button {
        player: Player::One,
        button: crate::gui::SnesButton::Up,
    };

    #[test]
    fn test_clicking_a_row_waits_for_an_input_to_replace_its_inputs() {
        let mut harness = input_harness();

        harness.get_by_label("Select").click();
        harness.run();

        let listening = harness.state().listening.clone().expect("waiting");
        assert_eq!(
            listening.target,
            BindTarget::Button {
                player: Player::One,
                button: crate::gui::SnesButton::Select
            }
        );
        assert_eq!(listening.mode, BindMode::Replace);
        harness.get_by_label_contains("Press the new input");
    }

    #[test]
    fn test_plus_waits_for_an_input_to_add() {
        let mut harness = input_harness();

        harness.get_all_by_label("+").next().unwrap().click();
        harness.run();

        let listening = harness.state().listening.clone().expect("waiting");
        assert_eq!(listening.target, P1_UP);
        assert_eq!(listening.mode, BindMode::Add);
        harness.get_by_label_contains("Press the input to add");
    }

    #[test]
    fn test_switching_player_stops_waiting() {
        let mut harness = input_harness();
        harness.state_mut().listen(P1_UP, BindMode::Add);
        harness.run();

        harness.get_by_label("Player 2").click();
        harness.run();

        assert!(harness.state().listening.is_none());
    }

    #[test]
    fn test_the_hotkeys_tab_shows_the_inputs_of_every_command() {
        let mut harness = harness();
        harness.get_by_label("Hotkeys").click();
        harness.run();

        harness.get_by_label("Open ROM");
        harness.get_by_label("Ctrl+L");
        harness.get_by_label("Settings");
        harness.get_by_label("Ctrl+,");
    }

    #[test]
    fn test_a_hotkey_row_waits_for_an_input_to_replace_its_inputs() {
        let mut harness = harness();
        harness.state_mut().select_tab(SettingsTab::Hotkeys);
        harness.run();

        harness.get_by_label("Open ROM").click();
        harness.run();

        let listening = harness.state().listening.clone().expect("waiting");
        assert_eq!(listening.target, BindTarget::Hotkey(Command::OpenRom));
        assert_eq!(listening.mode, BindMode::Replace);
    }
}
