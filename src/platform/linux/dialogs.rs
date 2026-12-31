use std::{ffi::c_void, ptr};

use gio_sys as gio;
use gtk4_sys as gtk;

use super::Shell;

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
                    super::reader::open_file(shell, file);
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
