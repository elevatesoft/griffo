use std::{
    cell::Cell,
    ffi::{CStr, CString, c_void},
    ptr,
};

use gio_sys as gio;
use gtk4_sys as gtk;

use super::{Appearance, Prefs, Shell, connect, css};

pub(super) unsafe fn open(shell: &Shell) {
    if shell.opening.replace(true) {
        return;
    }
    unsafe {
        let dialog = gtk::gtk_file_dialog_new();
        gtk::gtk_file_dialog_set_title(dialog, c"Open a document".as_ptr());
        gtk::gtk_file_dialog_set_modal(dialog, 1);
        gobject_sys::g_object_ref(shell.window.cast());
        gtk::gtk_file_dialog_open(
            dialog,
            shell.window,
            ptr::null_mut(),
            Some(opened),
            shell.window.cast(),
        );
        gobject_sys::g_object_unref(dialog.cast());
    }
}

unsafe extern "C" fn opened(
    source: *mut gobject_sys::GObject,
    result: *mut gio::GAsyncResult,
    data: *mut c_void,
) {
    unsafe {
        let window = data.cast::<gtk::GtkWindow>();
        let shell =
            gobject_sys::g_object_get_data(window.cast(), c"griffo-shell".as_ptr()).cast::<Shell>();
        let mut error = ptr::null_mut();
        let file = gtk::gtk_file_dialog_open_finish(source.cast(), result, &mut error);
        if let Some(shell) = shell.as_ref() {
            shell.opening.set(false);
            if gtk::gtk_widget_get_visible(window.cast()) != 0 {
                if file.is_null() {
                    if !error.is_null()
                        && glib_sys::g_error_matches(
                            error,
                            gtk::gtk_dialog_error_quark(),
                            gtk::GTK_DIALOG_ERROR_FAILED,
                        ) != 0
                    {
                        gtk::gtk_label_set_label(
                            shell.message,
                            c"The file chooser could not open.".as_ptr(),
                        );
                    }
                } else {
                    let old = shell
                        .picked
                        .replace(gobject_sys::g_object_ref(file.cast()).cast());
                    if !old.is_null() {
                        gobject_sys::g_object_unref(old.cast());
                    }
                    let basename = gio::g_file_get_basename(file);
                    if !basename.is_null() {
                        let display =
                            CString::new(CStr::from_ptr(basename).to_string_lossy().as_bytes())
                                .unwrap();
                        gtk::gtk_label_set_label(shell.title, display.as_ptr());
                        glib_sys::g_free(basename.cast());
                    }
                    gtk::gtk_label_set_label(
                        shell.message,
                        c"File selected. The reader is not connected yet.".as_ptr(),
                    );
                    let action =
                        gio::g_action_map_lookup_action(window.cast(), c"show-folder".as_ptr());
                    gio::g_simple_action_set_enabled(action.cast(), gio::g_file_is_native(file));
                    shell.show_title();
                }
            }
        }
        if !file.is_null() {
            gobject_sys::g_object_unref(file.cast());
        }
        glib_sys::g_clear_error(&mut error);
        gobject_sys::g_object_unref(window.cast());
    }
}

pub(super) unsafe fn show_folder(shell: &Shell) {
    unsafe {
        if !shell.picked.get().is_null() {
            let launcher = gtk::gtk_file_launcher_new(shell.picked.get());
            gobject_sys::g_object_ref(shell.window.cast());
            gtk::gtk_file_launcher_open_containing_folder(
                launcher,
                shell.window,
                ptr::null_mut(),
                Some(folder_opened),
                shell.window.cast(),
            );
            gobject_sys::g_object_unref(launcher.cast());
        }
    }
}

unsafe extern "C" fn folder_opened(
    source: *mut gobject_sys::GObject,
    result: *mut gio::GAsyncResult,
    data: *mut c_void,
) {
    unsafe {
        let window = data.cast::<gtk::GtkWindow>();
        let mut error = ptr::null_mut();
        if gtk::gtk_file_launcher_open_containing_folder_finish(source.cast(), result, &mut error)
            == 0
            && gtk::gtk_widget_get_visible(window.cast()) != 0
        {
            let shell = gobject_sys::g_object_get_data(window.cast(), c"griffo-shell".as_ptr())
                .cast::<Shell>();
            if let Some(shell) = shell.as_ref() {
                gtk::gtk_label_set_label(shell.message, c"The folder could not open.".as_ptr());
            }
        }
        glib_sys::g_clear_error(&mut error);
        gobject_sys::g_object_unref(window.cast());
    }
}

struct Controls {
    root: *mut gtk::GtkWidget,
    appearance: [*mut gtk::GtkCheckButton; 3],
    motion: [*mut gtk::GtkCheckButton; 2],
}

pub(super) unsafe fn preferences(shell: &Shell) {
    unsafe {
        let old = shell.preferences.get();
        if !old.is_null() {
            gtk::gtk_window_present(old);
            return;
        }

        let window = gtk::gtk_window_new();
        gtk::gtk_window_set_transient_for(window.cast(), shell.window);
        gtk::gtk_window_set_destroy_with_parent(window.cast(), 1);
        gtk::gtk_window_set_hide_on_close(window.cast(), 1);
        gtk::gtk_window_set_title(window.cast(), c"Preferences".as_ptr());
        gtk::gtk_window_set_default_size(window.cast(), 492, 318);
        gtk::gtk_window_set_resizable(window.cast(), 0);
        css(window, c"griffo");
        let root = gtk::gtk_box_new(gtk::GTK_ORIENTATION_VERTICAL, 0);
        css(root, c"scene");
        css(root, c"preferences");
        gtk::gtk_window_set_child(window.cast(), root);
        let appearance = settings_row(root, c"Appearance", [c"System", c"Light", c"Dark"]);
        let motion = settings_row(root, c"Reduce motion", [c"Off", c"On"]);
        let controls = Box::into_raw(Box::new(Controls {
            root,
            appearance,
            motion,
        }));
        gobject_sys::g_object_set_data_full(
            window.cast(),
            c"controls".as_ptr(),
            controls.cast(),
            Some(drop_controls),
        );
        shell.preferences.set(window.cast());
        sync_preferences(shell);
        let data = std::ptr::from_ref(shell).cast_mut();
        for widget in appearance.into_iter().chain(motion) {
            connect!(widget, c"toggled", changed, data);
        }
        let key = gtk::gtk_event_controller_key_new();
        connect!(key, c"key-pressed", preferences_key, window);
        gtk::gtk_widget_add_controller(window, key.cast());
        gtk::gtk_window_present(window.cast());
    }
}

unsafe fn settings_row<const N: usize>(
    root: *mut gtk::GtkWidget,
    title: &CStr,
    names: [&CStr; N],
) -> [*mut gtk::GtkCheckButton; N] {
    unsafe {
        let row = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 0);
        gtk::gtk_widget_set_size_request(row, -1, 40);
        let label = gtk::gtk_label_new(title.as_ptr());
        gtk::gtk_widget_set_size_request(label, 128, -1);
        gtk::gtk_label_set_xalign(label.cast(), 0.0);
        gtk::gtk_box_append(row.cast(), label);
        let choices = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 20);
        gtk::gtk_box_append(row.cast(), choices);
        let first = Cell::new(ptr::null_mut::<gtk::GtkCheckButton>());
        let knobs = names.map(|name| {
            let button = gtk::gtk_check_button_new_with_label(name.as_ptr());
            if first.get().is_null() {
                first.set(button.cast());
            } else {
                gtk::gtk_check_button_set_group(button.cast(), first.get());
            }
            gtk::gtk_widget_set_valign(button, gtk::GTK_ALIGN_CENTER);
            gtk::gtk_box_append(choices.cast(), button);
            button.cast()
        });
        gtk::gtk_box_append(root.cast(), row);
        knobs
    }
}

unsafe extern "C" fn drop_controls(data: *mut c_void) {
    unsafe { drop(Box::from_raw(data.cast::<Controls>())) }
}

pub(super) unsafe fn sync_preferences(shell: &Shell) {
    let window = shell.preferences.get();
    if window.is_null() {
        return;
    }
    unsafe {
        let controls = &*gobject_sys::g_object_get_data(window.cast(), c"controls".as_ptr())
            .cast::<Controls>();
        let prefs = shell.prefs.get();
        let appearance = match prefs.appearance {
            Appearance::System => 0,
            Appearance::Light => 1,
            Appearance::Dark => 2,
        };
        gtk::gtk_check_button_set_active(controls.appearance[appearance], 1);
        gtk::gtk_check_button_set_active(controls.motion[usize::from(prefs.reduce_motion)], 1);
        gtk::gtk_widget_set_css_classes(
            controls.root,
            [
                c"scene".as_ptr(),
                c"preferences".as_ptr(),
                if shell.dark.get() { c"dark" } else { c"light" }.as_ptr(),
                ptr::null(),
            ]
            .as_ptr()
            .cast_mut(),
        );
    }
}

unsafe extern "C" fn changed(button: *mut gtk::GtkCheckButton, data: *mut c_void) {
    unsafe {
        if gtk::gtk_check_button_get_active(button) == 0 {
            return;
        }
        let shell = &*data.cast::<Shell>();
        let controls =
            &*gobject_sys::g_object_get_data(shell.preferences.get().cast(), c"controls".as_ptr())
                .cast::<Controls>();
        let prefs = shell.prefs.get();
        let next = if let Some(index) = controls
            .appearance
            .iter()
            .position(|value| *value == button)
        {
            Prefs {
                appearance: [Appearance::System, Appearance::Light, Appearance::Dark][index],
                ..prefs
            }
        } else {
            Prefs {
                reduce_motion: controls.motion[1] == button,
                ..prefs
            }
        };
        if next != prefs {
            shell.set_prefs(next, false);
        }
    }
}

unsafe extern "C" fn preferences_key(
    _: *mut gtk::GtkEventControllerKey,
    key: u32,
    _: u32,
    state: gdk4_sys::GdkModifierType,
    data: *mut c_void,
) -> i32 {
    if key == gdk4_sys::GDK_KEY_Escape as u32
        || (key == gdk4_sys::GDK_KEY_w as u32 && state & gdk4_sys::GDK_CONTROL_MASK != 0)
    {
        unsafe { gtk::gtk_window_close(data.cast()) };
        return 1;
    }
    0
}
