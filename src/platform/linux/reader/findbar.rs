use std::{
    ffi::{CStr, CString, c_void},
    ptr,
};

use gtk4_sys as gtk;

use super::{Shell, connect, css};

pub(crate) struct FindBar {
    pub entry: *mut gtk::GtkWidget,
    pub status: *mut gtk::GtkWidget,
}

impl FindBar {
    pub unsafe fn new() -> Self {
        unsafe {
            let entry = gtk::gtk_entry_new();
            css(entry, c"find");
            super::super::label(entry, c"Find in document");
            gtk::gtk_entry_set_has_frame(entry.cast(), 0);
            gtk::gtk_entry_set_alignment(entry.cast(), 0.5);
            gtk::gtk_widget_set_visible(entry, 0);
            let status = gtk::gtk_label_new(ptr::null());
            css(status, c"position");
            gtk::gtk_widget_set_visible(status, 0);
            Self { entry, status }
        }
    }

    pub unsafe fn connect(&self, shell: *mut Shell) {
        unsafe {
            connect!(self.entry, c"changed", changed, shell);
            connect!(self.entry, c"activate", activated, shell);
            let keys = gtk::gtk_event_controller_key_new();
            connect!(keys, c"key-pressed", key, shell);
            gtk::gtk_widget_add_controller(self.entry, keys);
        }
    }

    pub unsafe fn show(&self, shell: &Shell) {
        unsafe {
            gtk::gtk_widget_set_visible(shell.menu, 0);
            gtk::gtk_widget_set_visible(shell.reader.position, 0);
            gtk::gtk_widget_set_visible(self.entry, 1);
            gtk::gtk_widget_set_visible(self.status, 1);
            gtk::gtk_widget_grab_focus(self.entry);
            gtk::gtk_editable_select_region(self.entry.cast(), 0, -1);
            shell.show_title();
        }
    }

    pub unsafe fn hide(&self, shell: &Shell) {
        unsafe {
            if self.close(shell) {
                shell.reader.focus();
            }
        }
    }

    pub unsafe fn focus_changed(&self, shell: &Shell, focus: *mut gtk::GtkWidget) {
        unsafe {
            if gtk::gtk_widget_get_visible(self.entry) != 0
                && gtk::gtk_window_is_active(shell.window) != 0
                && !focus.is_null()
                && focus != self.entry
                && gtk::gtk_widget_is_ancestor(focus, self.entry) == 0
                && CStr::from_ptr(gtk::gtk_editable_get_text(self.entry.cast()))
                    .to_bytes()
                    .is_empty()
                && self.close(shell)
            {
                shell.show_title();
            }
        }
    }

    unsafe fn close(&self, shell: &Shell) -> bool {
        unsafe {
            if gtk::gtk_widget_get_visible(self.entry) == 0 {
                return false;
            }
            gtk::gtk_widget_set_visible(self.entry, 0);
            gtk::gtk_editable_set_text(self.entry.cast(), c"".as_ptr());
            gtk::gtk_widget_set_visible(self.status, 0);
            gtk::gtk_widget_set_visible(shell.reader.position, 1);
            gtk::gtk_widget_set_visible(shell.menu, 1);
            true
        }
    }

    pub unsafe fn status(&self, text: &str) {
        let value = CString::new(text).unwrap_or_default();
        unsafe { gtk::gtk_label_set_text(self.status.cast(), value.as_ptr()) }
    }
}

unsafe extern "C" fn changed(entry: *mut gtk::GtkEditable, data: *mut c_void) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let text = CStr::from_ptr(gtk::gtk_editable_get_text(entry)).to_string_lossy();
        shell.reader.find_changed(shell, &text);
    }
}

/// The field keeps Return for itself, so the key handler only sees it with Shift.
unsafe extern "C" fn activated(_: *mut gtk::GtkEntry, data: *mut c_void) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        shell.reader.step_find(shell, true);
    }
}

unsafe extern "C" fn key(
    _: *mut gtk::GtkEventControllerKey,
    key: u32,
    _: u32,
    state: gdk4_sys::GdkModifierType,
    data: *mut c_void,
) -> i32 {
    unsafe {
        let shell = &*data.cast::<Shell>();
        match key as i32 {
            gdk4_sys::GDK_KEY_Escape => shell.reader.findbar.hide(shell),
            gdk4_sys::GDK_KEY_Return | gdk4_sys::GDK_KEY_KP_Enter => shell
                .reader
                .step_find(shell, state & gdk4_sys::GDK_SHIFT_MASK == 0),
            _ => return 0,
        }
        1
    }
}
