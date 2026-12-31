use std::{
    ffi::{CStr, CString, c_void},
    ptr,
};

use gtk4_sys as gtk;

use super::{Shell, connect, css};

pub(crate) struct FindBar {
    pub widget: *mut gtk::GtkWidget,
    entry: *mut gtk::GtkWidget,
    status: *mut gtk::GtkLabel,
}

impl FindBar {
    pub unsafe fn new() -> Self {
        unsafe {
            let widget = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 6);
            css(widget, c"find-bar");
            let entry = gtk::gtk_entry_new();
            super::super::label(entry, c"Find in document");
            gtk::gtk_entry_set_placeholder_text(entry.cast(), c"Find".as_ptr());
            gtk::gtk_entry_set_has_frame(entry.cast(), 0);
            gtk::gtk_editable_set_width_chars(entry.cast(), 16);
            gtk::gtk_widget_set_hexpand(entry, 1);
            gtk::gtk_box_append(widget.cast(), entry);
            let status = gtk::gtk_label_new(ptr::null());
            gtk::gtk_box_append(widget.cast(), status);
            for (icon, action, name) in [
                (c"go-up-symbolic", c"win.find-previous", c"Previous match"),
                (c"go-down-symbolic", c"win.find-next", c"Next match"),
                (c"window-close-symbolic", c"win.find-close", c"Close find"),
            ] {
                let button = gtk::gtk_button_new_from_icon_name(icon.as_ptr());
                gtk::gtk_actionable_set_action_name(button.cast(), action.as_ptr());
                super::super::label(button, name);
                gtk::gtk_box_append(widget.cast(), button);
            }
            gtk::gtk_widget_set_visible(widget, 0);
            Self {
                widget,
                entry,
                status: status.cast(),
            }
        }
    }

    pub unsafe fn connect(&self, shell: *mut Shell) {
        unsafe {
            connect!(self.entry, c"changed", changed, shell);
            let keys = gtk::gtk_event_controller_key_new();
            connect!(keys, c"key-pressed", key, shell);
            gtk::gtk_widget_add_controller(self.widget, keys);
        }
    }

    pub unsafe fn show(&self, shell: &Shell) {
        unsafe {
            gtk::gtk_widget_set_visible(shell.menu, 0);
            gtk::gtk_widget_set_visible(self.widget, 1);
            gtk::gtk_widget_grab_focus(self.entry);
            gtk::gtk_editable_select_region(self.entry.cast(), 0, -1);
            shell.show_title();
        }
    }

    pub unsafe fn hide(&self, shell: &Shell) {
        unsafe {
            if gtk::gtk_widget_get_visible(self.widget) == 0 {
                return;
            }
            gtk::gtk_editable_set_text(self.entry.cast(), c"".as_ptr());
            gtk::gtk_widget_set_visible(self.widget, 0);
            gtk::gtk_widget_set_visible(shell.menu, 1);
            shell.reader.focus();
        }
    }

    pub unsafe fn status(&self, text: &str) {
        let value = CString::new(text).unwrap_or_default();
        unsafe { gtk::gtk_label_set_text(self.status, value.as_ptr()) }
    }
}

unsafe extern "C" fn changed(entry: *mut gtk::GtkEditable, data: *mut c_void) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let text = CStr::from_ptr(gtk::gtk_editable_get_text(entry)).to_string_lossy();
        shell.reader.find_changed(shell, &text);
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
                .step_find(state & gdk4_sys::GDK_SHIFT_MASK == 0),
            _ => return 0,
        }
        1
    }
}
