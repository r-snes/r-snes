use egui_sdl2::egui;
use enumset::EnumSet;

use crate::config::GuiContext;
use crate::gui::settings::{SettingsAction, SettingsPage, SettingsTab};

/// The settings page, filling what `ui` has left (everything under the menu
/// bar), with its tabs along the top.
pub fn settings_page(ui: &mut egui::Ui, page: &mut SettingsPage) {
    egui::CentralPanel::default().frame(sheet_frame(ui)).show(ui, |ui| {
        let under_tabs = egui::Margin {
            bottom: ui.spacing().window_margin.top,
            ..egui::Margin::ZERO
        };
        egui::Panel::top("settings_tabs")
            .frame(egui::Frame::new().inner_margin(under_tabs))
            .show(ui, |ui| tab_bar(ui, page));
        egui::CentralPanel::no_frame().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| match page.tab {
                    SettingsTab::General => general_tab(ui, page),
                    SettingsTab::Input | SettingsTab::Hotkeys => {}
                });
        });
    });
}

/// The frame of the page: a sheet set apart from the window's edges, with
/// an outline and a shadow like a window.
fn sheet_frame(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::window(ui.style()).outer_margin(12)
}

fn tab_bar(ui: &mut egui::Ui, page: &mut SettingsPage) {
    ui.horizontal(|ui| {
        for tab in SettingsTab::ALL {
            if ui.selectable_label(page.tab == tab, tab.label()).clicked() {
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
        GuiContext::ConfigInfo => "The config info window is open",
    }
}

fn general_tab(ui: &mut egui::Ui, page: &mut SettingsPage) {
    ui.add_space(6.0);
    egui::Grid::new("settings_general")
        .num_columns(2)
        .spacing([24.0, 8.0])
        .show(ui, |ui| {
            ui.label("Pause the game when");
            ui.vertical(|ui| {
                let pause_when = &mut page.draft.general.pause_when.0;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RSnesConfig;
    use crate::gui::test_utils::click;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    fn harness() -> Harness<'static, SettingsPage> {
        let mut harness = Harness::builder()
            .with_size(crate::gui::Gui::START_GAME_AREA)
            .build_ui_state(
                |ui, page: &mut SettingsPage| settings_page(ui, page),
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
    }

    #[test]
    fn test_the_cross_asks_to_close() {
        let mut harness = harness();
        click(&mut harness, "Close settings");
        assert_eq!(harness.state().action, Some(SettingsAction::Close));
    }

    #[test]
    fn test_the_general_tab_edits_when_the_game_pauses() {
        let mut harness = harness();
        assert!(
            harness
                .state()
                .draft
                .general
                .pause_when
                .0
                .contains(GuiContext::Navbar)
        );

        harness.get_by_label("A menu or a window is open").click();
        harness.run();
        assert!(
            !harness
                .state()
                .draft
                .general
                .pause_when
                .0
                .contains(GuiContext::Navbar)
        );

        harness.get_by_label("A menu or a window is open").click();
        harness.run();
        assert!(
            harness
                .state()
                .draft
                .general
                .pause_when
                .0
                .contains(GuiContext::Navbar)
        );
    }
}
