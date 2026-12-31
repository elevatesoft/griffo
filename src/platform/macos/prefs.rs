use std::cell::Cell;

use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication, NSWorkspace,
};
use objc2_foundation::{NSString, NSUserDefaults};

use crate::{
    colors::{Appearance, Marks, Prefs},
    document::Theme,
    reader::{margins::Mode, prefs as codec},
};

thread_local! {
    static PREFS: Cell<Prefs> = Cell::new(codec::load(read));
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
    codec::store(prefs, write);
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

pub(super) fn margin_mode() -> Mode {
    codec::margin_mode(read("PageMargins").as_deref())
}

pub(super) fn set_margin_mode(mode: Mode) {
    write("PageMargins", codec::margin_value(mode));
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
