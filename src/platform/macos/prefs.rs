use std::cell::Cell;

use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication, NSWorkspace,
};
use objc2_foundation::{NSString, NSUserDefaults};

use crate::{
    colors::{Appearance, Choice, Marks, Pick, Prefs, Rgb},
    document::Theme,
};

thread_local! {
    static PREFS: Cell<Prefs> = Cell::new(load());
}

pub(super) fn get() -> Prefs {
    PREFS.get()
}

pub(super) fn marks(theme: Theme) -> Marks {
    get().marks(theme)
}

pub(super) fn update(change: impl FnOnce(&mut Prefs)) {
    let mut prefs = get();
    change(&mut prefs);
    PREFS.set(prefs);
    let appearance = match prefs.appearance {
        Appearance::System => "system",
        Appearance::Light => "light",
        Appearance::Dark => "dark",
    };
    write("Appearance", appearance);
    save_pick("Accent", prefs.accent);
    save_pick("Select", prefs.select);
    write(
        "ReduceMotion",
        if prefs.reduce_motion { "on" } else { "off" },
    );
}

pub(super) fn apply_appearance(mtm: MainThreadMarker) {
    let name = match get().appearance {
        Appearance::System => None,
        Appearance::Light => Some(unsafe { NSAppearanceNameAqua }),
        Appearance::Dark => Some(unsafe { NSAppearanceNameDarkAqua }),
    };
    let appearance = name.and_then(NSAppearance::appearanceNamed);
    NSApplication::sharedApplication(mtm).setAppearance(appearance.as_deref());
}

pub(super) fn shows_contents() -> bool {
    read("SidebarView").as_deref() == Some("contents")
}

pub(super) fn set_shows_contents(contents: bool) {
    write("SidebarView", if contents { "contents" } else { "pages" });
}

fn load() -> Prefs {
    Prefs {
        appearance: match read("Appearance").as_deref() {
            Some("light") => Appearance::Light,
            Some("dark") => Appearance::Dark,
            _ => Appearance::System,
        },
        accent: load_pick("Accent"),
        select: load_pick("Select"),
        reduce_motion: read("ReduceMotion").as_deref() == Some("on"),
    }
}

fn load_pick(key: &str) -> Pick {
    let custom = read(&format!("{key}Custom")).and_then(|value| Rgb::parse(&value));
    let choice = match read(key).as_deref() {
        Some("custom") if custom.is_some() => Choice::Custom,
        Some(value) => Choice::Preset(value.parse().ok().filter(|&index| index < 6).unwrap_or(0)),
        None => Choice::Preset(0),
    };
    Pick { choice, custom }
}

fn save_pick(key: &str, pick: Pick) {
    match pick.choice {
        Choice::Preset(index) => write(key, &index.to_string()),
        Choice::Custom => write(key, "custom"),
    }
    if let Some(custom) = pick.custom {
        write(&format!("{key}Custom"), &custom.to_string());
    }
}

pub(super) fn read(key: &str) -> Option<String> {
    NSUserDefaults::standardUserDefaults()
        .stringForKey(&NSString::from_str(key))
        .map(|value| value.to_string())
}

pub(super) fn write(key: &str, value: &str) {
    let value = NSString::from_str(value);
    unsafe {
        NSUserDefaults::standardUserDefaults()
            .setObject_forKey(Some(&value), &NSString::from_str(key));
    }
}

pub(super) fn reduce_motion() -> bool {
    let workspace = NSWorkspace::sharedWorkspace();
    get().reduce_motion
        || unsafe { objc2::msg_send![&*workspace, accessibilityDisplayShouldReduceMotion] }
}
