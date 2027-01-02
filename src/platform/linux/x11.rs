//! Moves an X11 window. GTK 4 has no call for it, and Wayland has no such request, so the
//! X11 functions GTK already loaded are looked up when the program runs.

use std::ffi::{CStr, c_char, c_int, c_ulong, c_void};
use std::ptr;

use gdk4_sys as gdk;
use gtk4_sys as gtk;

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

type Xdisplay = unsafe extern "C" fn(*mut gdk::GdkDisplay) -> *mut c_void;
type Xid = unsafe extern "C" fn(*mut gdk::GdkSurface) -> c_ulong;
type Workarea = unsafe extern "C" fn(*mut gdk::GdkMonitor, *mut gdk::GdkRectangle);
type Root = unsafe extern "C" fn(*mut c_void) -> c_ulong;
type Move = unsafe extern "C" fn(*mut c_void, c_ulong, c_int, c_int) -> c_int;
type Translate = unsafe extern "C" fn(
    *mut c_void,
    c_ulong,
    c_ulong,
    c_int,
    c_int,
    *mut c_int,
    *mut c_int,
    *mut c_ulong,
) -> c_int;

macro_rules! find {
    ($name:literal, $kind:ty) => {{
        let found = dlsym(ptr::null_mut(), $name.as_ptr());
        (!found.is_null()).then(|| std::mem::transmute::<*mut c_void, $kind>(found))
    }};
}

pub(super) unsafe fn is_x11(window: *mut gtk::GtkWidget) -> bool {
    unsafe {
        let display = gtk::gtk_widget_get_display(window);
        let name = gobject_sys::g_type_name_from_instance(display.cast());
        !name.is_null() && CStr::from_ptr(name) == c"GdkX11Display"
    }
}

struct Window {
    display: *mut c_void,
    id: c_ulong,
    x: c_int,
    y: c_int,
    scale: c_int,
}

unsafe fn window(window: *mut gtk::GtkWindow) -> Option<Window> {
    unsafe {
        let surface = gtk::gtk_native_get_surface(window.cast());
        if surface.is_null() {
            return None;
        }
        let display = find!(c"gdk_x11_display_get_xdisplay", Xdisplay)?(
            gdk::gdk_surface_get_display(surface),
        );
        let id = find!(c"gdk_x11_surface_get_xid", Xid)?(surface);
        let root = find!(c"XDefaultRootWindow", Root)?(display);
        let (mut x, mut y, mut child) = (0, 0, 0);
        find!(c"XTranslateCoordinates", Translate)?(
            display, id, root, 0, 0, &mut x, &mut y, &mut child,
        );
        let scale = gdk::gdk_surface_get_scale_factor(surface);
        Some(Window {
            display,
            id,
            x,
            y,
            scale,
        })
    }
}

/// How far the window can move left, up to `want`, before it leaves the work area.
pub(super) unsafe fn shift_left(shell: *mut gtk::GtkWindow, want: i32) -> i32 {
    unsafe {
        let room = || {
            let at = window(shell)?;
            let area = workarea(shell)?;
            let (mut shadow, mut top) = (0., 0.);
            gtk::gtk_native_get_surface_transform(shell.cast(), &mut shadow, &mut top);
            Some(at.x / at.scale + shadow as i32 - area.x)
        };
        room().unwrap_or(0).clamp(0, want)
    }
}

unsafe fn workarea(window: *mut gtk::GtkWindow) -> Option<gdk::GdkRectangle> {
    unsafe {
        if !is_x11(window.cast()) {
            return None;
        }
        let surface = gtk::gtk_native_get_surface(window.cast());
        if surface.is_null() {
            return None;
        }
        let monitor =
            gdk::gdk_display_get_monitor_at_surface(gdk::gdk_surface_get_display(surface), surface);
        if monitor.is_null() {
            return None;
        }
        let mut area = std::mem::zeroed();
        find!(c"gdk_x11_monitor_get_workarea", Workarea)?(monitor, &mut area);
        (area.width > 0 && area.height > 0).then_some(area)
    }
}

pub(super) unsafe fn shift(shell: *mut gtk::GtkWindow, by: i32) {
    unsafe {
        if by != 0
            && let Some(at) = window(shell)
            && let Some(go) = find!(c"XMoveWindow", Move)
        {
            go(at.display, at.id, at.x + by * at.scale, at.y);
        }
    }
}

struct Size {
    before: (c_int, c_int),
    wanted: (c_int, c_int),
    fitted: Option<(c_int, c_int)>,
    frames: u32,
}

unsafe fn size(window: *mut gtk::GtkWindow) -> (c_int, c_int) {
    let mut size = (0, 0);
    unsafe { gtk::gtk_window_get_default_size(window, &mut size.0, &mut size.1) }
    size
}

fn fit(wanted: (i32, i32), area: gdk::GdkRectangle) -> (i32, i32) {
    (wanted.0.min(area.width), wanted.1.min(area.height))
}

/// The X server's answer to an earlier size replaces one asked for in the meantime, so a
/// document opened as the window appears asks again. Wayland does the same when the window
/// gets the focus back, as after the Open dialog.
pub(super) unsafe fn resize(window: *mut gtk::GtkWindow, wanted: (i32, i32)) {
    unsafe extern "C" fn drop_size(data: *mut c_void) {
        unsafe { drop(Box::from_raw(data.cast::<Size>())) }
    }
    unsafe {
        let before = size(window);
        let fitted = workarea(window).map(|area| fit(wanted, area));
        let (width, height) = fitted.unwrap_or(wanted);
        gtk::gtk_window_set_default_size(window, width, height);
        gtk::gtk_widget_add_tick_callback(
            window.cast(),
            Some(check_size),
            Box::into_raw(Box::new(Size {
                before,
                wanted,
                fitted,
                frames: 30,
            }))
            .cast(),
            Some(drop_size),
        );
    }
}

unsafe extern "C" fn check_size(
    window: *mut gtk::GtkWidget,
    _: *mut gdk::GdkFrameClock,
    data: *mut c_void,
) -> i32 {
    unsafe {
        let window = window.cast::<gtk::GtkWindow>();
        let ask = &mut *data.cast::<Size>();
        let now = size(window);
        if !is_x11(window.cast()) {
            // GTK fits the size to the screen itself here, so only the old one is wrong.
            if now == ask.before {
                gtk::gtk_window_set_default_size(window, ask.wanted.0, ask.wanted.1);
            }
            ask.frames -= 1;
            return i32::from(ask.frames > 0);
        }
        if ask.fitted.is_none()
            && let Some(area) = workarea(window)
        {
            ask.fitted = Some(fit(ask.wanted, area));
        }
        let fitted = ask.fitted.unwrap_or(ask.wanted);
        if now == fitted || now == ask.wanted {
            if now != fitted {
                gtk::gtk_window_set_default_size(window, fitted.0, fitted.1);
            }
            ask.frames -= 1;
            return i32::from(ask.frames > 0);
        }
        if now == ask.before {
            gtk::gtk_window_set_default_size(window, fitted.0, fitted.1);
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_uses_the_current_monitor_workarea_not_the_start_window() {
        let area = |width, height| gdk::GdkRectangle {
            x: 1440,
            y: 24,
            width,
            height,
        };
        assert_eq!(fit((680, 926), area(1440, 876)), (680, 876));
        assert_eq!(fit((760, 926), area(700, 876)), (700, 876));
        assert_eq!(fit((760, 926), area(1920, 1176)), (760, 926));
    }
}
