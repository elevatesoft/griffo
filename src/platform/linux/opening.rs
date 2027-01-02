use std::{
    collections::HashSet,
    ffi::{CStr, CString, OsStr, OsString, c_char, c_void},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    ptr,
};

use gio_sys as gio;
use gtk4_sys as gtk;

use super::{Shell, active_shell, create_window, reader::editing::Leave, shell_for};

/// GLib keeps "--" as one more file when a name after it starts with a dash, so those names
/// get the "./" that makes them plain paths.
pub(super) fn arguments(arguments: impl IntoIterator<Item = OsString>) -> Vec<CString> {
    let mut only_files = false;
    arguments
        .into_iter()
        .map(|argument| {
            let mut bytes = argument.into_vec();
            if !only_files {
                only_files = bytes == b"--";
            } else if bytes.starts_with(b"-") {
                bytes.splice(..0, *b"./");
            }
            CString::new(bytes).unwrap()
        })
        .collect()
}

pub(super) unsafe extern "C" fn files_opened(
    app: *mut gtk::GtkApplication,
    files: *mut *mut gio::GFile,
    count: i32,
    _: *const c_char,
    _: *mut c_void,
) {
    if count <= 0 || files.is_null() {
        return;
    }
    unsafe {
        let mut shell = active_shell(app);
        if shell.is_null() {
            shell = create_window(app);
        }
        gtk::gtk_window_present((*shell).window);
        open_files(
            &*shell,
            std::slice::from_raw_parts(files, count as usize)
                .iter()
                .copied(),
        );
    }
}

pub(super) unsafe fn open_files(shell: &Shell, files: impl IntoIterator<Item = *mut gio::GFile>) {
    let mut paths = Vec::new();
    let mut nonlocal = false;
    unsafe {
        for file in files {
            let path = gio::g_file_get_path(file);
            if path.is_null() {
                nonlocal = true;
                continue;
            }
            paths.push(PathBuf::from(OsStr::from_bytes(
                CStr::from_ptr(path).to_bytes(),
            )));
            glib_sys::g_free(path.cast());
        }
        if nonlocal {
            let alert = gtk::gtk_alert_dialog_new(c"Open a local copy of this document.".as_ptr());
            gtk::gtk_alert_dialog_show(alert, shell.window);
            gobject_sys::g_object_unref(alert.cast());
        }
        open_paths(shell, deduplicate(paths));
    }
}

fn deduplicate(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    if paths.len() < 2 {
        return paths;
    }
    let mut seen = HashSet::new();
    paths
        .into_iter()
        .filter(|path| seen.insert(path.canonicalize().unwrap_or_else(|_| path.clone())))
        .collect()
}

pub(super) unsafe fn open_path(shell: &Shell, path: PathBuf) {
    unsafe {
        if shell.reader.may_leave(shell, Leave::Open(path.clone())) {
            shell.reader.open(shell, path, None);
        }
    }
}

const BATCH_LIMIT: usize = 10;

struct Batch {
    window: *mut gtk::GtkWindow,
    paths: Vec<PathBuf>,
}

unsafe fn open_paths(shell: &Shell, paths: Vec<PathBuf>) {
    if paths.len() <= BATCH_LIMIT {
        unsafe { open_now(shell, paths) };
        return;
    }
    unsafe {
        let title = CString::new(format!("Open {} files?", paths.len())).unwrap();
        let alert = gtk::gtk_alert_dialog_new(c"%s".as_ptr(), title.as_ptr());
        gtk::gtk_alert_dialog_set_detail(alert, c"Each file opens in its own window.".as_ptr());
        gtk::gtk_alert_dialog_set_buttons(
            alert,
            [c"Open".as_ptr(), c"Cancel".as_ptr(), ptr::null()].as_ptr(),
        );
        gtk::gtk_alert_dialog_set_default_button(alert, 0);
        gtk::gtk_alert_dialog_set_cancel_button(alert, 1);
        gtk::gtk_alert_dialog_set_modal(alert, 1);
        gobject_sys::g_object_ref(shell.window.cast());
        let batch = Box::into_raw(Box::new(Batch {
            window: shell.window,
            paths,
        }));
        gtk::gtk_alert_dialog_choose(
            alert,
            shell.window,
            ptr::null_mut(),
            Some(confirm),
            batch.cast(),
        );
        gobject_sys::g_object_unref(alert.cast());
    }
}

unsafe extern "C" fn confirm(
    alert: *mut gobject_sys::GObject,
    result: *mut gio::GAsyncResult,
    data: *mut c_void,
) {
    unsafe {
        let Batch { window, paths } = *Box::from_raw(data.cast::<Batch>());
        if gtk::gtk_alert_dialog_choose_finish(alert.cast(), result, ptr::null_mut()) == 0
            && gtk::gtk_widget_get_visible(window.cast()) != 0
            && let Some(shell) = shell_for(window).as_ref()
        {
            open_now(shell, paths);
        }
        gobject_sys::g_object_unref(window.cast());
    }
}

unsafe fn open_now(shell: &Shell, paths: Vec<PathBuf>) {
    let mut paths = paths.into_iter();
    let Some(first) = paths.next() else { return };
    unsafe {
        open_path(shell, first);
        let app = gtk::gtk_window_get_application(shell.window);
        for path in paths {
            let window = &*create_window(app);
            window.reader.open(window, path, None);
        }
        let question = shell.asking.get();
        if !question.is_null() {
            gtk::gtk_window_present(question);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_after_the_separator_are_files_even_with_a_dash() {
        let read = |given: &[&str]| arguments(given.iter().map(OsString::from));
        assert_eq!(
            read(&["griffo", "-x", "a.pdf", "--", "-draft.pdf", "b.pdf", "--"]),
            [
                c"griffo",
                c"-x",
                c"a.pdf",
                c"--",
                c"./-draft.pdf",
                c"b.pdf",
                c"./--"
            ]
            .map(CString::from)
        );
    }

    #[test]
    fn duplicate_paths_keep_first_occurrence_and_unknown_paths() {
        let first = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let alias = first.parent().unwrap().join("src/../Cargo.toml");
        let missing = first.with_file_name("not-a-real-griffo-test-path");
        assert_eq!(
            deduplicate(vec![first.clone(), missing.clone(), alias, missing.clone()]),
            vec![first, missing]
        );
    }
}
