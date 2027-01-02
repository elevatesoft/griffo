use std::{
    ffi::{CString, c_char, c_void},
    fs::File,
    io::Write,
    os::fd::{AsRawFd, FromRawFd},
    sync::OnceLock,
};

use gtk4_sys as gtk;
use pango_sys as pango;

use crate::document::flow::{Inline, Run, TAB};

#[link(name = "fontconfig")]
unsafe extern "C" {
    fn FcConfigAppFontAddFile(config: *mut c_void, file: *const u8) -> i32;
}

#[link(name = "pangoft2-1.0")]
unsafe extern "C" {
    fn pango_fc_font_map_config_changed(map: *mut pango::PangoFontMap);
}

unsafe extern "C" {
    fn memfd_create(name: *const c_char, flags: u32) -> i32;
}

pub(super) unsafe fn family(view: *mut gtk::GtkTextView) -> &'static std::ffi::CStr {
    static FONT: OnceLock<Option<File>> = OnceLock::new();
    let mut added = false;
    let font = FONT.get_or_init(|| unsafe {
        let font = crate::fonts::code();
        if font.is_empty() {
            return None;
        }
        let fd = memfd_create(c"griffo-code-font".as_ptr(), 1);
        if fd < 0 {
            return None;
        }
        let mut file = File::from_raw_fd(fd);
        file.write_all(&font).ok()?;
        let path = CString::new(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()?;
        if FcConfigAppFontAddFile(std::ptr::null_mut(), path.as_ptr().cast()) == 0 {
            return None;
        }
        added = true;
        Some(file)
    });
    if font.is_some() {
        if added {
            unsafe {
                let context = gtk::gtk_widget_get_pango_context(view.cast());
                // Pango lists the fonts once, when the window first draws text. Only this
                // call makes it read the list again and find the font just added.
                pango_fc_font_map_config_changed(pango::pango_context_get_font_map(context));
            }
        }
        c"JetBrains Mono"
    } else {
        c"monospace"
    }
}

pub(super) unsafe fn metrics(view: *mut gtk::GtkTextView) -> (i32, f64) {
    unsafe {
        let family = family(view);
        let layout = gtk::gtk_widget_create_pango_layout(view.cast(), c"0000".as_ptr());
        let font = pango::pango_font_description_new();
        pango::pango_font_description_set_family(font, family.as_ptr());
        pango::pango_font_description_set_absolute_size(font, f64::from(13 * pango::PANGO_SCALE));
        pango::pango_layout_set_font_description(layout, font);
        let (mut width, mut height) = (0, 0);
        pango::pango_layout_get_size(layout, &mut width, &mut height);
        pango::pango_font_description_free(font);
        gobject_sys::g_object_unref(layout.cast());
        (
            (width / TAB as i32).max(pango::PANGO_SCALE),
            f64::from(21 * pango::PANGO_SCALE) / f64::from(height.max(1)),
        )
    }
}

pub(super) fn source(runs: &[Run]) -> String {
    runs.iter()
        .filter_map(|run| match &run.content {
            Inline::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

pub(super) fn character_offset(text: &str, byte: usize) -> usize {
    text[..text.floor_char_boundary(byte.min(text.len()))]
        .chars()
        .count()
}

#[cfg(test)]
mod tests {
    use super::character_offset;

    #[test]
    fn names_use_character_positions_instead_of_byte_positions() {
        let text = "α🙂\tfn answer()";
        assert_eq!(character_offset(text, text.find("fn").unwrap()), 3);
        assert_eq!(character_offset(text, 3), 1);
        assert_eq!(character_offset(text, usize::MAX), text.chars().count());
    }
}
