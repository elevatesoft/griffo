use std::{cell::Cell, ffi::c_void, path::Path, ptr};

use gtk4_sys as gtk;
use pango_sys as pango;

use super::{
    Desktop, Shell, connect, css,
    reader::editing::Leave,
    settings::{button, clicked, put, text},
};

struct Ask {
    shell: *const Shell,
    window: *mut gtk::GtkWindow,
    leave: Cell<Option<Leave>>,
}

unsafe extern "C" fn drop_ask(data: *mut c_void) {
    unsafe { drop(Box::from_raw(data.cast::<Ask>())) }
}

unsafe extern "C" fn closed(_: *mut gtk::GtkWidget, data: *mut c_void) {
    unsafe { (*data.cast::<Shell>()).asking.set(ptr::null_mut()) }
}

unsafe extern "C" fn slow_closed(_: *mut gtk::GtkWidget, data: *mut c_void) {
    unsafe { (*data.cast::<Cell<*mut gtk::GtkWindow>>()).set(ptr::null_mut()) }
}

unsafe extern "C" fn key(
    _: *mut gtk::GtkEventControllerKey,
    key: u32,
    _: u32,
    _: gdk4_sys::GdkModifierType,
    data: *mut c_void,
) -> i32 {
    unsafe {
        if key as i32 != gdk4_sys::GDK_KEY_Escape {
            return 0;
        }
        gtk::gtk_window_close(data.cast());
        1
    }
}

/// Closes the question and returns what was waiting for it.
unsafe fn answer<'a>(ask: *const Ask) -> Option<(&'a Shell, Leave)> {
    unsafe {
        let (shell, window, leave) = ((*ask).shell, (*ask).window, (*ask).leave.take());
        gtk::gtk_window_destroy(window);
        leave.map(|leave| (&*shell, leave))
    }
}

pub(super) unsafe fn sync_theme(shell: &Shell) {
    unsafe {
        let window = shell.asking.get();
        if !window.is_null() {
            let body = gtk::gtk_window_get_child(window);
            let (on, off) = if shell.dark.get() {
                (c"dark", c"light")
            } else {
                (c"light", c"dark")
            };
            gtk::gtk_widget_remove_css_class(body, off.as_ptr());
            css(body, on);
        }
    }
}

unsafe fn question(shell: &Shell, height: i32) -> (*mut gtk::GtkWindow, *mut gtk::GtkWidget) {
    unsafe {
        let window = gtk::gtk_window_new().cast::<gtk::GtkWindow>();
        gtk::gtk_window_set_title(window, c"Griffo".as_ptr());
        gtk::gtk_window_set_transient_for(window, shell.window);
        gtk::gtk_window_set_modal(window, 1);
        gtk::gtk_window_set_destroy_with_parent(window, 1);
        gtk::gtk_window_set_resizable(window, 0);
        css(window.cast(), c"griffo");
        css(window.cast(), shell.desktop.class());
        if shell.desktop != Desktop::Server {
            let titlebar = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 0);
            gtk::gtk_widget_set_visible(titlebar, 0);
            gtk::gtk_window_set_titlebar(window, titlebar);
        }
        let body = gtk::gtk_fixed_new();
        gtk::gtk_widget_set_size_request(body, 420, height);
        for class in [
            c"scene",
            c"settings-panel",
            if shell.dark.get() { c"dark" } else { c"light" },
        ] {
            css(body, class);
        }
        gtk::gtk_window_set_child(window, body);
        shell.asking.set(window);
        connect!(window, c"destroy", closed, ptr::from_ref(shell).cast_mut());
        let keys = gtk::gtk_event_controller_key_new();
        connect!(keys, c"key-pressed", key, window);
        gtk::gtk_widget_add_controller(window.cast(), keys);
        (window, body)
    }
}

/// Asks whether to keep the deletions before the window closes or opens another file.
pub(super) unsafe fn to_save(shell: &Shell, path: &Path, deleted: usize, leave: Leave) {
    unsafe {
        let open = shell.asking.get();
        if !open.is_null() {
            let ask =
                gobject_sys::g_object_get_data(open.cast(), c"griffo-ask".as_ptr()).cast::<Ask>();
            if let Some(ask) = ask.as_ref() {
                ask.leave.set(Some(leave));
            }
            gtk::gtk_window_present(open);
            return;
        }
        let (window, body) = question(shell, 140);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let question = text(&format!("Save changes to {name}?"));
        css(question, c"strong");
        gtk::gtk_label_set_ellipsize(question.cast(), pango::PANGO_ELLIPSIZE_MIDDLE);
        put(body, question, 24, 24, 372, 20);
        let pages = if deleted == 1 {
            "1 page".into()
        } else {
            format!("{deleted} pages")
        };
        let detail = text(&format!("{pages} deleted. The file has not changed yet."));
        css(detail, c"secondary");
        put(body, detail, 24, 46, 372, 20);

        let ask = Box::into_raw(Box::new(Ask {
            shell,
            window,
            leave: Cell::new(Some(leave)),
        }));
        gobject_sys::g_object_set_data_full(
            window.cast(),
            c"griffo-ask".as_ptr(),
            ask.cast(),
            Some(drop_ask),
        );
        let row = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 24);
        gtk::gtk_fixed_put(body.cast(), row, 24., 96.);
        let save = button("Save");
        css(save, c"strong");
        clicked(save, move || {
            if let Some((shell, leave)) = answer(ask) {
                shell.reader.save_then(shell, leave);
            }
        });
        let drop_changes = button("Don’t Save");
        clicked(drop_changes, move || {
            if let Some((shell, leave)) = answer(ask) {
                shell.reader.drop_edits(shell);
                shell.reader.leave(shell, leave);
            }
        });
        let cancel = button("Cancel");
        clicked(cancel, move || {
            answer(ask);
        });
        for action in [save, drop_changes, cancel] {
            css(action, c"link");
            gtk::gtk_widget_set_size_request(action, -1, 20);
            gtk::gtk_box_append(row.cast(), action);
        }
        gtk::gtk_window_set_default_widget(window, save);
        gtk::gtk_window_present(window);
        gtk::gtk_widget_grab_focus(save);
        gtk::gtk_window_set_focus_visible(window, 0);
    }
}

pub(super) unsafe fn slow_save(shell: &Shell, path: &Path, active: &Cell<*mut gtk::GtkWindow>) {
    unsafe {
        if !shell.asking.get().is_null() {
            return;
        }
        let (window, body) = question(shell, 164);
        active.set(window);
        connect!(
            window,
            c"destroy",
            slow_closed,
            ptr::from_ref(active).cast_mut()
        );
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let title = text(&format!("Griffo is still saving {name}"));
        css(title, c"strong");
        gtk::gtk_label_set_ellipsize(title.cast(), pango::PANGO_ELLIPSIZE_MIDDLE);
        put(body, title, 24, 24, 372, 20);
        let detail = text(crate::reader::save::SLOW_SAVE);
        css(detail, c"secondary");
        gtk::gtk_label_set_wrap(detail.cast(), 1);
        put(body, detail, 24, 48, 372, 48);
        let row = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 24);
        gtk::gtk_fixed_put(body.cast(), row, 24., 120.);
        let keep = button("Keep Waiting");
        let close = button("Close Anyway");
        let source = ptr::from_ref(shell);
        clicked(keep, move || gtk::gtk_window_destroy(window));
        clicked(close, move || {
            let shell = &*source;
            gtk::gtk_window_destroy(window);
            shell.reader.close_anyway(shell);
        });
        for action in [keep, close] {
            css(action, c"link");
            gtk::gtk_widget_set_size_request(action, -1, 20);
            gtk::gtk_box_append(row.cast(), action);
        }
        css(keep, c"strong");
        gtk::gtk_window_set_default_widget(window, keep);
        gtk::gtk_window_present(window);
        gtk::gtk_widget_grab_focus(keep);
        gtk::gtk_window_set_focus_visible(window, 0);
    }
}
