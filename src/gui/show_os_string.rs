use std::{char, ffi::OsStr};

use egui_phosphor_icons::icons;
use egui_sdl2::egui::{self, Stroke, Ui, Vec2};

pub enum DisplayOsString<'a> {
    Clean(&'a str),
    UnusualSpaces(&'a str),
    ControlChars(&'a str),
    NonUnicode(&'a OsStr),
}

impl<'a> From<&'a OsStr> for DisplayOsString<'a> {
    fn from(value: &'a OsStr) -> Self {
        let Some(utf8) = value.to_str() else {
            return Self::NonUnicode(value);
        };
        if utf8.chars().any(char::is_control) {
            return Self::ControlChars(utf8);
        }
        if utf8
            .chars()
            .any(|c| c.is_whitespace() && !matches!(c, ' ' | '\u{3000}'))
        {
            return Self::UnusualSpaces(utf8);
        }

        Self::Clean(utf8)
    }
}

fn boxed_frame(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.style_mut().spacing.item_spacing = Vec2::splat(4.0);
        egui::Frame::new()
            .stroke(Stroke::new(1.0, ui.style().visuals.text_color()))
            .inner_margin(2.0)
            .show(ui, add_contents)
    });
}

pub fn show_os_string(ui: &mut egui::Ui, os_str: &OsStr) {
    match DisplayOsString::from(os_str) {
        DisplayOsString::Clean(s) => {
            ui.label(s);
        }
        DisplayOsString::UnusualSpaces(s) => {
            boxed_frame(ui, |ui| {
                ui.label(s);
                ui.label(icons::INFO)
                    .on_hover_text("Contains unusual space characters");
            });
        }
        DisplayOsString::ControlChars(s) => {
            boxed_frame(ui, |ui| {
                ui.code(&format!("{s:?}"));
                ui.label(icons::WARNING.fill()).on_hover_text(
                    "Contains control characters which can't be rendered (show as escape sequences)",
                );
            });
        }
        DisplayOsString::NonUnicode(s) => {
            boxed_frame(ui, |ui| {
                ui.code(&format!("{s:?}"));
                ui.label(icons::WARNING.fill())
                    .on_hover_text("Non-unicode: shown with escape sequences");
            });
        }
    };
}
