//! Writing the settings into the text of the configuration file they
//! replace, so what was written by hand around them stays: comments, blank
//! lines, the order of the settings and how their values are written.

use toml_edit::{DocumentMut, Item, TableLike, Value};

use super::RSnesConfig;

/// The text of a configuration file holding `config`, written into `old`,
/// the text of the file it replaces. Settings keeping their value keep
/// their text, changed ones keep the comments around them, and what
/// `config` doesn't have is removed. Without `old`, or if `old` isn't TOML,
/// it's `config` alone.
pub fn updated_text(old: Option<&str>, config: &RSnesConfig) -> Result<String, toml::ser::Error> {
    let fresh = toml::to_string(config)?;
    let Some(mut document) = old.and_then(|old| old.parse::<DocumentMut>().ok()) else {
        return Ok(fresh);
    };
    let Ok(new) = fresh.parse::<DocumentMut>() else {
        return Ok(fresh);
    };
    update_table(document.as_table_mut(), new.as_table());
    let updated = document.to_string();

    // Should the result not read back as `config`, `config` alone is written.
    let read_back = toml::from_str::<RSnesConfig>(&updated);
    Ok(if read_back.as_ref() == Ok(config) {
        updated
    } else {
        fresh
    })
}

/// Makes `old` hold what `new` holds, changing only what differs.
fn update_table(old: &mut dyn TableLike, new: &dyn TableLike) {
    let gone: Vec<String> = old
        .iter()
        .map(|(key, _)| key.to_owned())
        .filter(|key| !new.contains_key(key))
        .collect();
    for key in gone {
        old.remove(&key);
    }
    for (key, new_item) in new.iter() {
        match old.get_mut(key) {
            Some(old_item) => update_item(old_item, new_item),
            None => {
                old.insert(key, new_item.clone());
            }
        }
    }
}

/// Makes `old` hold what `new` holds: a value that changes keeps the
/// comments and spaces around it.
fn update_item(old: &mut Item, new: &Item) {
    if let (Some(old_table), Some(new_table)) = (old.as_table_like_mut(), new.as_table_like()) {
        update_table(old_table, new_table);
        return;
    }
    if let (Some(old_value), Some(new_value)) = (old.as_value_mut(), new.as_value()) {
        if !same_value(old_value, new_value) {
            let decor = old_value.decor().clone();
            *old_value = new_value.clone();
            *old_value.decor_mut() = decor;
        }
        return;
    }
    *old = new.clone();
}

/// Whether `a` and `b` are the same value, however they're written.
fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::String(a), Value::String(b)) => a.value() == b.value(),
        (Value::Integer(a), Value::Integer(b)) => a.value() == b.value(),
        (Value::Float(a), Value::Float(b)) => a.value() == b.value(),
        (Value::Boolean(a), Value::Boolean(b)) => a.value() == b.value(),
        (Value::Datetime(a), Value::Datetime(b)) => a.value() == b.value(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| same_value(a, b))
        }
        (Value::InlineTable(a), Value::InlineTable(b)) => {
            a.len() == b.len()
                && a.iter().all(|(key, a)| b.get(key).is_some_and(|b| same_value(a, b)))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::GuiContext;
    use enumset::enum_set;

    fn read(text: &str) -> RSnesConfig {
        toml::from_str(text).unwrap()
    }

    const HAND_WRITTEN: &str = "\
# My settings
[general]
pause_when = [ \"navbar\" ]   # only the menus

[hotkeys]
# Never quit by accident
quit = [\"Ctrl+Q\"]
";

    #[test]
    fn test_comments_stay_around_a_changed_setting() {
        let mut config = read(HAND_WRITTEN);
        config.general.pause_when = enum_set![GuiContext::Navbar | GuiContext::RomInfo];

        let updated = updated_text(Some(HAND_WRITTEN), &config).unwrap();
        assert!(
            updated.starts_with("# My settings\n[general]\n"),
            "{updated}"
        );
        assert!(updated.contains("]   # only the menus\n"), "{updated}");
        assert!(
            updated.contains("# Never quit by accident\nquit = [\"Ctrl+Q\"]\n"),
            "{updated}"
        );
        assert_eq!(read(&updated), config);
    }

    #[test]
    fn test_a_setting_keeping_its_value_keeps_its_text() {
        let config = read(HAND_WRITTEN);
        let updated = updated_text(Some(HAND_WRITTEN), &config).unwrap();
        assert!(
            updated.contains("pause_when = [ \"navbar\" ]   # only the menus\n"),
            "{updated}"
        );
        assert_eq!(read(&updated), config);
    }

    #[test]
    fn test_what_the_settings_dont_have_is_removed() {
        let old = "[general]\nunknown = 1\npause_when = []\n";
        let config = RSnesConfig::default();
        let updated = updated_text(Some(old), &config).unwrap();
        assert!(!updated.contains("unknown"), "{updated}");
        assert_eq!(read(&updated), config);
    }

    #[test]
    fn test_text_that_isnt_toml_is_replaced() {
        let config = RSnesConfig::default();
        let fresh = toml::to_string(&config).unwrap();
        assert_eq!(
            updated_text(Some("this isn't [toml"), &config).unwrap(),
            fresh
        );
        assert_eq!(updated_text(None, &config).unwrap(), fresh);
    }

    #[test]
    fn test_the_default_file_keeps_its_explanations() {
        let old = crate::assets::DEFAULT_CONFIG_FILE;
        let mut config = read(old);
        config.hotkeys.quit.clear();

        let updated = updated_text(Some(old), &config).unwrap();
        assert_eq!(read(&updated), config);
        let comments = |text: &str| text.lines().filter(|line| line.contains('#')).count();
        assert_eq!(comments(&updated), comments(old), "{updated}");
    }
}
