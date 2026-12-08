use std::{char, ffi::OsStr};

use egui_sdl2::egui;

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

pub fn show_os_string(ui: &mut egui::Ui, os_str: &OsStr) {
    match DisplayOsString::from(os_str) {
        DisplayOsString::Clean(s) => ui.label(s),
        DisplayOsString::UnusualSpaces(s) => ui.label(s),
        DisplayOsString::ControlChars(s) => ui.label(&format!("{s:?}")),
        DisplayOsString::NonUnicode(s) => ui.label(&format!("{s:?}")),
    };
}
