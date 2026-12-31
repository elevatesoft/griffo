use crate::colors::{Appearance, Choice, Pick, Prefs, Rgb};

use super::margins::Mode;

pub(crate) fn load(read: impl Fn(&str) -> Option<String>) -> Prefs {
    Prefs {
        appearance: match read("Appearance").as_deref() {
            Some("light") => Appearance::Light,
            Some("dark") => Appearance::Dark,
            _ => Appearance::System,
        },
        accent: load_pick("Accent", &read),
        select: load_pick("Select", &read),
        reduce_motion: read("ReduceMotion").as_deref() == Some("on"),
    }
}

fn load_pick(key: &str, read: impl Fn(&str) -> Option<String>) -> Pick {
    let custom = read(&format!("{key}Custom")).and_then(|value| Rgb::parse(&value));
    let choice = match read(key).as_deref() {
        Some("custom") if custom.is_some() => Choice::Custom,
        Some(value) => Choice::Preset(value.parse().ok().filter(|&index| index < 6).unwrap_or(0)),
        None => Choice::Preset(0),
    };
    Pick { choice, custom }
}

fn save_pick(key: &str, pick: Pick, write: &mut impl FnMut(&str, &str)) {
    match pick.choice {
        Choice::Preset(index) => write(key, &index.to_string()),
        Choice::Custom => write(key, "custom"),
    }
    if let Some(custom) = pick.custom {
        write(&format!("{key}Custom"), &custom.to_string());
    }
}

pub(crate) fn store(prefs: Prefs, mut write: impl FnMut(&str, &str)) {
    let appearance = match prefs.appearance {
        Appearance::System => "system",
        Appearance::Light => "light",
        Appearance::Dark => "dark",
    };
    write("Appearance", appearance);
    save_pick("Accent", prefs.accent, &mut write);
    save_pick("Select", prefs.select, &mut write);
    write(
        "ReduceMotion",
        if prefs.reduce_motion { "on" } else { "off" },
    );
}

pub(crate) fn margin_mode(value: Option<&str>) -> Mode {
    match value {
        Some("vertical") => Mode::Vertical,
        Some("all") => Mode::All,
        _ => Mode::Original,
    }
}

pub(crate) fn margin_value(mode: Mode) -> &'static str {
    match mode {
        Mode::Original => "original",
        Mode::Vertical => "vertical",
        Mode::All => "all",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn preferences_round_trip_the_existing_keys_and_reject_unknown_values() {
        let mut values = BTreeMap::from([
            ("Appearance".to_owned(), "dark".to_owned()),
            ("Accent".to_owned(), "custom".to_owned()),
            ("AccentCustom".to_owned(), "#123".to_owned()),
            ("Select".to_owned(), "99".to_owned()),
            ("ReduceMotion".to_owned(), "on".to_owned()),
        ]);
        let prefs = load(|key| values.get(key).cloned());
        assert_eq!(prefs.appearance, Appearance::Dark);
        assert_eq!(prefs.accent.choice, Choice::Custom);
        assert_eq!(prefs.accent.custom, Some(Rgb(17, 34, 51)));
        assert_eq!(prefs.select, Pick::default());
        assert!(prefs.reduce_motion);
        store(prefs, |key, value| {
            values.insert(key.into(), value.into());
        });
        assert_eq!(values["AccentCustom"], "#112233");
        assert_eq!(values["Select"], "0");
        assert!(matches!(margin_mode(None), Mode::Original));
        assert!(matches!(
            margin_mode(Some(margin_value(Mode::Vertical))),
            Mode::Vertical
        ));
        assert!(matches!(
            margin_mode(Some(margin_value(Mode::All))),
            Mode::All
        ));
    }
}
