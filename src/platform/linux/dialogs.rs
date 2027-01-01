use std::{
    ffi::{CStr, CString, OsStr, c_void},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr,
};

use gio_sys as gio;
use gtk4_sys as gtk;

use crate::{document::SaveError, reader::save::reason};

use super::{
    Shell,
    reader::editing::{NOT_SAVED, alert, named_pdf},
};

pub(super) unsafe fn open(shell: &Shell) {
    if shell.opening.replace(true) {
        return;
    }
    unsafe {
        let dialog = gtk::gtk_file_dialog_new();
        gtk::gtk_file_dialog_set_title(dialog, c"Open a document".as_ptr());
        gtk::gtk_file_dialog_set_modal(dialog, 1);
        gobject_sys::g_object_ref(shell.window.cast());
        gtk::gtk_file_dialog_open_multiple(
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
        let files = gtk::gtk_file_dialog_open_multiple_finish(source.cast(), result, &mut error);
        if let Some(shell) = shell.as_ref() {
            shell.opening.set(false);
            if gtk::gtk_widget_get_visible(window.cast()) != 0 {
                if files.is_null() {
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
                    let chosen = (0..gio::g_list_model_get_n_items(files))
                        .map(|index| gio::g_list_model_get_item(files, index).cast::<gio::GFile>())
                        .filter(|file| !file.is_null())
                        .collect::<Vec<_>>();
                    super::opening::open_files(shell, chosen.iter().copied());
                    for file in chosen {
                        gobject_sys::g_object_unref(file.cast());
                    }
                }
            }
        }
        if !files.is_null() {
            gobject_sys::g_object_unref(files.cast());
        }
        glib_sys::g_clear_error(&mut error);
        gobject_sys::g_object_unref(window.cast());
    }
}

struct Saving {
    window: *mut gtk::GtkWindow,
    document: u64,
}

pub(super) unsafe fn save_as(shell: &Shell) {
    unsafe {
        let Some((path, document)) = shell.reader.saveable() else {
            return;
        };
        if shell.opening.replace(true) {
            return;
        }
        let dialog = gtk::gtk_file_dialog_new();
        gtk::gtk_file_dialog_set_title(dialog, c"Save As".as_ptr());
        gtk::gtk_file_dialog_set_modal(dialog, 1);
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let name = CString::new(format!("{stem} copy.pdf")).unwrap_or_default();
        gtk::gtk_file_dialog_set_initial_name(dialog, name.as_ptr());
        let folder = path.parent().unwrap_or(Path::new("/")).as_os_str();
        if let Ok(folder) = CString::new(folder.as_bytes()) {
            let folder = gio::g_file_new_for_path(folder.as_ptr());
            gtk::gtk_file_dialog_set_initial_folder(dialog, folder);
            gobject_sys::g_object_unref(folder.cast());
        }
        gobject_sys::g_object_ref(shell.window.cast());
        gtk::gtk_file_dialog_save(
            dialog,
            shell.window,
            ptr::null_mut(),
            Some(named),
            Box::into_raw(Box::new(Saving {
                window: shell.window,
                document,
            }))
            .cast(),
        );
        gobject_sys::g_object_unref(dialog.cast());
    }
}

unsafe extern "C" fn named(
    source: *mut gobject_sys::GObject,
    result: *mut gio::GAsyncResult,
    data: *mut c_void,
) {
    unsafe {
        let Saving { window, document } = *Box::from_raw(data.cast::<Saving>());
        let shell =
            gobject_sys::g_object_get_data(window.cast(), c"griffo-shell".as_ptr()).cast::<Shell>();
        let mut error = ptr::null_mut();
        let file = gtk::gtk_file_dialog_save_finish(source.cast(), result, &mut error);
        if let Some(shell) = shell.as_ref() {
            shell.opening.set(false);
            if gtk::gtk_widget_get_visible(window.cast()) != 0 {
                if !file.is_null() {
                    let path = gio::g_file_get_path(file);
                    if path.is_null() {
                        alert(shell, NOT_SAVED, "Choose a folder on this computer.");
                    } else {
                        let chosen =
                            PathBuf::from(OsStr::from_bytes(CStr::from_ptr(path).to_bytes()));
                        glib_sys::g_free(path.cast());
                        let target = named_pdf(&chosen);
                        // The chooser only asked about replacing the name as typed.
                        if target != chosen && target.symlink_metadata().is_ok() {
                            alert(shell, NOT_SAVED, &reason(&SaveError::Exists));
                        } else {
                            shell.reader.save_copy(shell, target, document);
                        }
                    }
                } else if !error.is_null()
                    && glib_sys::g_error_matches(
                        error,
                        gtk::gtk_dialog_error_quark(),
                        gtk::GTK_DIALOG_ERROR_FAILED,
                    ) != 0
                {
                    alert(shell, NOT_SAVED, "The file chooser could not open.");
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
