use std::{
    ffi::{CStr, c_char, c_void},
    ptr,
};

use gio_sys as gio;
use glib_sys as glib;
use gtk4_sys as gtk;

use super::{Shell, connect, dialogs};

const NAMESPACE: &CStr = c"org.freedesktop.appearance";
const KEY: &CStr = c"color-scheme";

pub(super) unsafe fn watch(shell: &Shell) {
    unsafe {
        gobject_sys::g_object_ref(shell.window.cast());
        gio::g_dbus_proxy_new_for_bus(
            gio::G_BUS_TYPE_SESSION,
            gio::G_DBUS_PROXY_FLAGS_DO_NOT_LOAD_PROPERTIES
                | gio::G_DBUS_PROXY_FLAGS_DO_NOT_AUTO_START,
            ptr::null_mut(),
            c"org.freedesktop.portal.Desktop".as_ptr(),
            c"/org/freedesktop/portal/desktop".as_ptr(),
            c"org.freedesktop.portal.Settings".as_ptr(),
            ptr::null_mut(),
            Some(connected),
            shell.window.cast(),
        );
    }
}

unsafe fn visible_shell(window: *mut gtk::GtkWindow) -> Option<*mut Shell> {
    unsafe {
        let shell =
            gobject_sys::g_object_get_data(window.cast(), c"griffo-shell".as_ptr()).cast::<Shell>();
        (gtk::gtk_widget_get_visible(window.cast()) != 0 && !shell.is_null()).then_some(shell)
    }
}

unsafe extern "C" fn connected(
    _: *mut gobject_sys::GObject,
    result: *mut gio::GAsyncResult,
    data: *mut c_void,
) {
    unsafe {
        let window = data.cast::<gtk::GtkWindow>();
        let proxy = gio::g_dbus_proxy_new_for_bus_finish(result, ptr::null_mut());
        if !proxy.is_null() {
            if let Some(shell) = visible_shell(window) {
                (*shell).portal.set(proxy);
                (*shell)
                    .portal_signal
                    .set(connect!(proxy, c"g-signal", setting_changed, shell));
                gio::g_dbus_proxy_call(
                    proxy,
                    c"Read".as_ptr(),
                    glib::g_variant_new(c"(ss)".as_ptr(), NAMESPACE.as_ptr(), KEY.as_ptr()),
                    gio::G_DBUS_CALL_FLAGS_NONE,
                    2000,
                    ptr::null_mut(),
                    Some(read),
                    data,
                );
                return;
            }
            gobject_sys::g_object_unref(proxy.cast());
        }
        gobject_sys::g_object_unref(window.cast());
    }
}

pub(super) unsafe fn disconnect(shell: &Shell) {
    unsafe {
        let signal = shell.portal_signal.replace(0);
        if signal != 0 {
            gobject_sys::g_signal_handler_disconnect(shell.portal.get().cast(), signal);
        }
        gobject_sys::g_clear_object(shell.portal.as_ptr().cast());
    }
}

unsafe fn apply_value(shell: &Shell, variant: *mut glib::GVariant) {
    unsafe {
        let mut value = glib::g_variant_ref(variant);
        while CStr::from_ptr(glib::g_variant_get_type_string(value)) == c"v" {
            let child = glib::g_variant_get_variant(value);
            glib::g_variant_unref(value);
            value = child;
        }
        if CStr::from_ptr(glib::g_variant_get_type_string(value)) == c"u" {
            shell
                .system_dark
                .set(match glib::g_variant_get_uint32(value) {
                    1 => Some(true),
                    2 => Some(false),
                    _ => None,
                });
            shell.apply_theme(shell.want_dark(), false);
            dialogs::sync_preferences(shell);
        }
        glib::g_variant_unref(value);
    }
}

unsafe extern "C" fn read(
    proxy: *mut gobject_sys::GObject,
    result: *mut gio::GAsyncResult,
    data: *mut c_void,
) {
    unsafe {
        let window = data.cast::<gtk::GtkWindow>();
        let reply = gio::g_dbus_proxy_call_finish(proxy.cast(), result, ptr::null_mut());
        if !reply.is_null() {
            if let Some(shell) = visible_shell(window)
                && !(*shell).portal_scheme_seen.get()
                && CStr::from_ptr(glib::g_variant_get_type_string(reply)) == c"(v)"
            {
                let child = glib::g_variant_get_child_value(reply, 0);
                apply_value(&*shell, child);
                glib::g_variant_unref(child);
            }
            glib::g_variant_unref(reply);
        }
        gobject_sys::g_object_unref(window.cast());
    }
}

unsafe extern "C" fn setting_changed(
    _: *mut gio::GDBusProxy,
    _: *const c_char,
    name: *const c_char,
    parameters: *mut glib::GVariant,
    data: *mut c_void,
) {
    unsafe {
        if CStr::from_ptr(name) != c"SettingChanged"
            || CStr::from_ptr(glib::g_variant_get_type_string(parameters)) != c"(ssv)"
        {
            return;
        }
        let ns = glib::g_variant_get_child_value(parameters, 0);
        let key = glib::g_variant_get_child_value(parameters, 1);
        let matches = CStr::from_ptr(glib::g_variant_get_string(ns, ptr::null_mut())) == NAMESPACE
            && CStr::from_ptr(glib::g_variant_get_string(key, ptr::null_mut())) == KEY;
        glib::g_variant_unref(ns);
        glib::g_variant_unref(key);
        if matches {
            let shell = &*data.cast::<Shell>();
            if gtk::gtk_widget_get_visible(shell.window.cast()) == 0 {
                return;
            }
            shell.portal_scheme_seen.set(true);
            let value = glib::g_variant_get_child_value(parameters, 2);
            apply_value(shell, value);
            glib::g_variant_unref(value);
        }
    }
}
