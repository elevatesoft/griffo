mod ask;
mod chrome;
mod client;
mod dialogs;
mod icons;
mod opening;
mod portal;
mod prefs;
mod reader;
mod reveal;
mod settings;
mod x11;

use std::{
    cell::{Cell, RefCell},
    ffi::{CStr, c_ulong, c_void},
    process::ExitCode,
    ptr,
};

use gdk4_sys as gdk;
use gio_sys as gio;
use gtk4_sys as gtk;

use chrome::{Button, Desktop};
use client::ClientArea;
use icons::Icon;
use prefs::{Appearance, Prefs};

const APP_ID: &CStr = c"com.elevatesoft.Griffo";

macro_rules! connect {
    ($object:expr, $signal:expr, $callback:path, $data:expr) => {{
        gobject_sys::g_signal_connect_data(
            $object.cast(),
            $signal.as_ptr(),
            Some(std::mem::transmute::<*const (), unsafe extern "C" fn()>(
                $callback as *const (),
            )),
            $data.cast(),
            None,
            0,
        )
    }};
}
use connect;

struct Frame {
    node: *mut gsk4_sys::GskRenderNode,
    area: ClientArea,
    center: (f64, f64),
    start: i64,
    radius: f64,
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe { gsk4_sys::gsk_render_node_unref(self.node) }
    }
}

struct Shell {
    window: *mut gtk::GtkWindow,
    scene: *mut gtk::GtkWidget,
    stage: *mut gtk::GtkWidget,
    snapshot: *mut gdk::GdkPaintable,
    desktop: Desktop,
    settings: *mut gtk::GtkSettings,
    settings_signals: Cell<[c_ulong; 3]>,
    scale_signal: Cell<(*mut gdk::GdkSurface, c_ulong)>,
    portal: Cell<*mut gio::GDBusProxy>,
    portal_signal: Cell<c_ulong>,
    portal_scheme_seen: Cell<bool>,
    system_dark: Cell<Option<bool>>,
    strip: *mut gtk::GtkWidget,
    captions: RefCell<[Vec<*mut gtk::GtkWidget>; 2]>,
    theme: *mut gtk::GtkWidget,
    theme_icon: *mut gtk::GtkWidget,
    menu: *mut gtk::GtkWidget,
    title: *mut gtk::GtkLabel,
    /// "— Edited" after the title, and the dot that shows it at rest.
    note: *mut gtk::GtkWidget,
    dot: *mut gtk::GtkWidget,
    zoom_row: *mut gtk::GtkWidget,
    zoom_value: *mut gtk::GtkLabel,
    asking: Cell<*mut gtk::GtkWindow>,
    /// Asks the session not to end while changes are unsaved.
    inhibit: Cell<u32>,
    message: *mut gtk::GtkLabel,
    reader: reader::Reader,
    picked: Cell<*mut gio::GFile>,
    preferences: Cell<*mut gtk::GtkWindow>,
    font_provider: *mut gtk::GtkCssProvider,
    opening: Cell<bool>,
    prefs: RefCell<Prefs>,
    dark: Cell<bool>,
    reveal: RefCell<Option<Frame>>,
    tick: Cell<u32>,
    hide_title: Cell<u32>,
}

impl Drop for Shell {
    fn drop(&mut self) {
        unsafe {
            for signal in self.settings_signals.get() {
                if signal != 0 {
                    gobject_sys::g_signal_handler_disconnect(self.settings.cast(), signal);
                }
            }
            if self.hide_title.get() != 0 {
                glib_sys::g_source_remove(self.hide_title.get());
            }
            self.disconnect_scale();
            gobject_sys::g_object_unref(self.snapshot.cast());
            gobject_sys::g_clear_object(self.picked.as_ptr().cast());
            portal::disconnect(self);
        }
    }
}

pub(crate) fn run() -> ExitCode {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    unsafe {
        let app = gtk::gtk_application_new(APP_ID.as_ptr(), gio::G_APPLICATION_HANDLES_OPEN);
        connect!(app, c"activate", activate, ptr::null_mut::<c_void>());
        connect!(
            app,
            c"open",
            opening::files_opened,
            ptr::null_mut::<c_void>()
        );
        let args: Vec<_> = std::env::args_os()
            .map(|s| CString::new(s.as_bytes()).unwrap())
            .collect();
        let mut argv: Vec<_> = args
            .iter()
            .map(|s| s.as_ptr().cast_mut())
            .chain([ptr::null_mut()])
            .collect();
        let status = gio::g_application_run(app.cast(), args.len() as i32, argv.as_mut_ptr());
        gobject_sys::g_object_unref(app.cast());
        if status == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }
}

unsafe extern "C" fn drop_shell(data: *mut c_void) {
    unsafe { drop(Box::from_raw(data.cast::<Shell>())) }
}

unsafe extern "C" fn activate(app: *mut gtk::GtkApplication, _: *mut c_void) {
    unsafe {
        if let Some(shell) = active_shell(app).as_ref() {
            gtk::gtk_window_present(shell.window);
        } else {
            create_window(app);
        }
    }
}

unsafe fn shell_for(window: *mut gtk::GtkWindow) -> *mut Shell {
    if window.is_null() {
        return ptr::null_mut();
    }
    unsafe { gobject_sys::g_object_get_data(window.cast(), c"griffo-shell".as_ptr()).cast() }
}

unsafe fn active_shell(app: *mut gtk::GtkApplication) -> *mut Shell {
    unsafe {
        let active = shell_for(gtk::gtk_application_get_active_window(app));
        if active
            .as_ref()
            .is_some_and(|shell| !shell.reader.close_hidden.get())
        {
            return active;
        }
        let mut windows = gtk::gtk_application_get_windows(app);
        while let Some(window) = windows.as_ref() {
            let shell = shell_for(window.data.cast());
            if shell
                .as_ref()
                .is_some_and(|shell| !shell.reader.close_hidden.get())
            {
                return shell;
            }
            windows = window.next;
        }
        ptr::null_mut()
    }
}

struct AppUi {
    font: *mut gtk::GtkCssProvider,
    prefs: RefCell<Prefs>,
}

unsafe extern "C" fn drop_ui(data: *mut c_void) {
    unsafe {
        let ui = Box::from_raw(data.cast::<AppUi>());
        gobject_sys::g_object_unref(ui.font.cast());
    }
}

const ACTIONS: &[(&CStr, Option<&CStr>)] = &[
    (c"open", Some(c"<Control>o")),
    (c"show-folder", None),
    (c"retry", None),
    (c"open-associated", None),
    (c"commands", Some(c"F10")),
    (c"preferences", Some(c"<Control>comma")),
    (c"close", Some(c"<Control>w")),
    (c"minimize", None),
    (c"maximize", None),
    (c"theme", None),
    (c"sidebar", Some(c"<Control>1")),
    (c"save", Some(c"<Control>s")),
    (c"save-as", Some(c"<Control><Shift>s")),
    (c"undo", Some(c"<Control>z")),
    (c"delete-pages", None),
    (c"find", Some(c"<Control>f")),
    (c"find-next", Some(c"<Control>g")),
    (c"find-previous", Some(c"<Control><Shift>g")),
    (c"find-close", None),
    (c"zoom-in", None),
    (c"zoom-out", None),
    (c"zoom-reset", None),
];

unsafe fn app_ui(app: *mut gtk::GtkApplication, display: *mut gdk::GdkDisplay) -> *mut AppUi {
    unsafe {
        let key = c"griffo-ui".as_ptr();
        let installed = gobject_sys::g_object_get_data(app.cast(), key).cast::<AppUi>();
        if !installed.is_null() {
            return installed;
        }
        let css = gtk::gtk_css_provider_new();
        let style = include_str!("shell.css");
        gtk::gtk_css_provider_load_from_data(css, style.as_ptr().cast(), style.len() as isize);
        gtk::gtk_style_context_add_provider_for_display(
            display,
            css.cast(),
            gtk::GTK_STYLE_PROVIDER_PRIORITY_APPLICATION as u32,
        );
        gobject_sys::g_object_unref(css.cast());
        let font = gtk::gtk_css_provider_new();
        gtk::gtk_style_context_add_provider_for_display(
            display,
            font.cast(),
            gtk::GTK_STYLE_PROVIDER_PRIORITY_APPLICATION as u32 + 1,
        );
        for &(name, accelerator) in ACTIONS {
            if let Some(key) = accelerator {
                let name =
                    std::ffi::CString::new(format!("win.{}", name.to_string_lossy())).unwrap();
                gtk::gtk_application_set_accels_for_action(
                    app,
                    name.as_ptr(),
                    [key.as_ptr(), ptr::null()].as_ptr(),
                );
            }
        }
        for (name, keys) in [
            (
                c"win.zoom-in",
                [c"<Control>plus", c"<Control>equal", c"<Control>KP_Add"],
            ),
            (
                c"win.zoom-out",
                [
                    c"<Control>minus",
                    c"<Control>underscore",
                    c"<Control>KP_Subtract",
                ],
            ),
            (
                c"win.zoom-reset",
                [c"<Control>0", c"<Control>KP_0", c"<Control>KP_Insert"],
            ),
        ] {
            let keys = keys.map(CStr::as_ptr);
            gtk::gtk_application_set_accels_for_action(
                app,
                name.as_ptr(),
                [keys[0], keys[1], keys[2], ptr::null()].as_ptr(),
            );
        }
        let ui = Box::into_raw(Box::new(AppUi {
            font,
            prefs: RefCell::new(Prefs::load()),
        }));
        gobject_sys::g_object_set_data_full(app.cast(), key, ui.cast(), Some(drop_ui));
        ui
    }
}

unsafe fn create_window(app: *mut gtk::GtkApplication) -> *mut Shell {
    unsafe {
        let desktop = Desktop::detect();
        let window = gtk::gtk_application_window_new(app);
        let settings = gtk::gtk_widget_get_settings(window);
        let ui = &*app_ui(app, gtk::gtk_widget_get_display(window));
        gtk::gtk_window_set_title(window.cast(), c"Griffo".as_ptr());
        gtk::gtk_window_set_icon_name(window.cast(), APP_ID.as_ptr());
        gtk::gtk_window_set_default_size(window.cast(), 480, 621 + desktop.strip());
        css(window, c"griffo");
        if gdk::gdk_display_is_composited(gtk::gtk_widget_get_display(window)) == 0 {
            css(window, c"flat");
        }
        css(window, desktop.class());
        if desktop != Desktop::Server {
            let titlebar = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 0);
            gtk::gtk_widget_set_visible(titlebar, 0);
            gtk::gtk_window_set_titlebar(window.cast(), titlebar);
        }

        let scene = gtk::gtk_box_new(gtk::GTK_ORIENTATION_VERTICAL, 0);
        css(scene, c"scene");
        let stage = reveal::stage(scene);
        gtk::gtk_window_set_child(window.cast(), stage);

        let strip = gtk::gtk_overlay_new();
        css(strip, c"strip");
        let space = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 0);
        gtk::gtk_widget_set_size_request(space, -1, desktop.strip());
        gtk::gtk_overlay_set_child(strip.cast(), space);
        if desktop == Desktop::Server {
            gtk::gtk_box_append(scene.cast(), strip);
        } else {
            let handle = gtk::gtk_window_handle_new();
            gtk::gtk_window_handle_set_child(handle.cast(), strip);
            gtk::gtk_box_append(scene.cast(), handle);
        }
        let theme = gtk::gtk_button_new();
        let theme_icon = icons::new(Icon::Moon, 24, 24);
        gtk::gtk_button_set_child(theme.cast(), theme_icon);
        css(theme, c"theme");
        gtk::gtk_actionable_set_action_name(theme.cast(), c"win.theme".as_ptr());

        let menu = gtk::gtk_menu_button_new();
        css(menu, c"commands");
        let title_box = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 6);
        let title = gtk::gtk_label_new(c"Griffo".as_ptr());
        gtk::gtk_label_set_ellipsize(title.cast(), pango_sys::PANGO_ELLIPSIZE_MIDDLE);
        let named = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 0);
        let note = gtk::gtk_label_new(ptr::null());
        css(note, c"note");
        gtk::gtk_widget_set_visible(note, 0);
        gtk::gtk_box_append(named.cast(), title);
        gtk::gtk_box_append(named.cast(), note);
        gtk::gtk_box_append(title_box.cast(), named);
        gtk::gtk_box_append(title_box.cast(), icons::new(Icon::Chevron, 8, 20));
        gtk::gtk_menu_button_set_child(menu.cast(), title_box);
        gtk::gtk_menu_button_set_has_frame(menu.cast(), 0);
        gtk::gtk_widget_set_opacity(menu, 0.0);
        gtk::gtk_widget_set_can_target(menu, 0);

        let body = gtk::gtk_box_new(gtk::GTK_ORIENTATION_VERTICAL, 0);
        gtk::gtk_widget_set_vexpand(body, 1);
        gtk::gtk_widget_set_margin_start(body, 56);
        gtk::gtk_widget_set_margin_end(body, 56);
        gtk::gtk_widget_set_margin_top(body, 56);
        let open = gtk::gtk_button_new_with_label(c"Open a document".as_ptr());
        css(open, c"open");
        gtk::gtk_widget_set_focus_on_click(open, 0);
        gtk::gtk_actionable_set_action_name(open.cast(), c"win.open".as_ptr());
        let hint = gtk::gtk_label_new(c"Ctrl+O".as_ptr());
        css(hint, c"reader-message");
        let offer = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 10);
        gtk::gtk_box_append(offer.cast(), open);
        gtk::gtk_box_append(offer.cast(), hint);
        gtk::gtk_box_append(body.cast(), offer);
        let message = gtk::gtk_label_new(ptr::null());
        css(message, c"reader-message");
        gtk::gtk_label_set_xalign(message.cast(), 0.0);
        gtk::gtk_label_set_wrap(message.cast(), 1);
        gtk::gtk_box_append(body.cast(), message);
        let dot = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 0);
        css(dot, c"unsaved");
        gtk::gtk_widget_set_can_target(dot, 0);
        gtk::gtk_widget_set_visible(dot, 0);
        let (zoom_row, zoom_value) = zoom_row();
        let reader = reader::Reader::new(scene, body, message.cast(), offer);
        for child in [
            reader.sidebar.divider,
            reader.sidebar.button,
            theme,
            dot,
            menu,
            reader.findbar.entry,
            reader.position,
            reader.findbar.status,
        ] {
            gtk::gtk_overlay_add_overlay(strip.cast(), child);
        }
        let snapshot = gtk::gtk_widget_paintable_new(scene);

        let shell = Box::into_raw(Box::new(Shell {
            window: window.cast(),
            scene,
            stage,
            snapshot: snapshot.cast(),
            desktop,
            settings,
            settings_signals: Cell::default(),
            scale_signal: Cell::new((ptr::null_mut(), 0)),
            portal: Cell::new(ptr::null_mut()),
            portal_signal: Cell::new(0),
            portal_scheme_seen: Cell::new(false),
            system_dark: Cell::new(None),
            strip,
            captions: RefCell::default(),
            theme,
            theme_icon,
            menu,
            title: title.cast(),
            note,
            dot,
            zoom_row,
            zoom_value: zoom_value.cast(),
            asking: Cell::new(ptr::null_mut()),
            inhibit: Cell::new(0),
            message: message.cast(),
            reader,
            picked: Cell::new(ptr::null_mut()),
            preferences: Cell::new(ptr::null_mut()),
            opening: Cell::new(false),
            prefs: RefCell::new(ui.prefs.borrow().clone()),
            font_provider: ui.font,
            dark: Cell::new(false),
            reveal: RefCell::new(None),
            tick: Cell::new(0),
            hide_title: Cell::new(0),
        }));
        gobject_sys::g_object_set_data_full(
            window.cast(),
            c"griffo-shell".as_ptr(),
            shell.cast(),
            Some(drop_shell),
        );
        (*shell).reader.connect(shell);

        for &(name, _) in ACTIONS {
            let action = gio::g_simple_action_new(name.as_ptr(), ptr::null());
            gio::g_simple_action_set_enabled(
                action,
                i32::from(!matches!(
                    name.to_bytes(),
                    b"show-folder"
                        | b"save"
                        | b"save-as"
                        | b"undo"
                        | b"delete-pages"
                        | b"find"
                        | b"find-next"
                        | b"find-previous"
                        | b"find-close"
                        | b"zoom-in"
                        | b"zoom-out"
                        | b"zoom-reset"
                )),
            );
            connect!(action, c"activate", action_activated, shell);
            gio::g_action_map_add_action(window.cast(), action.cast());
            gobject_sys::g_object_unref(action.cast());
        }
        let commands = gio::g_menu_new();
        for items in [
            &[
                (c"Open…", c"win.open", c"<Control>o"),
                (c"Save", c"win.save", c"<Control>s"),
                (c"Save As…", c"win.save-as", c"<Control><Shift>s"),
                (c"Show in Folder", c"win.show-folder", c""),
            ][..],
            &[(c"Find…", c"win.find", c"<Control>f"), (c"Zoom", c"", c"")][..],
            &[(c"Preferences", c"win.preferences", c"<Control>comma")][..],
        ] {
            let section = gio::g_menu_new();
            for (label, action, key) in items {
                let action = if action.is_empty() {
                    ptr::null()
                } else {
                    action.as_ptr()
                };
                let item = gio::g_menu_item_new(label.as_ptr(), action);
                if !key.is_empty() {
                    let key = glib_sys::g_variant_new_string(key.as_ptr());
                    gio::g_menu_item_set_attribute_value(item, c"accel".as_ptr(), key);
                }
                if *label == c"Zoom" {
                    let id = glib_sys::g_variant_new_string(c"zoom".as_ptr());
                    gio::g_menu_item_set_attribute_value(item, c"custom".as_ptr(), id);
                }
                gio::g_menu_append_item(section, item);
                gobject_sys::g_object_unref(item.cast());
            }
            gio::g_menu_append_section(commands, ptr::null(), section.cast());
            gobject_sys::g_object_unref(section.cast());
        }
        let popup = gtk::gtk_popover_menu_new_from_model(commands.cast());
        gtk::gtk_popover_set_has_arrow(popup.cast(), 0);
        gtk::gtk_popover_set_offset(popup.cast(), 0, (desktop.strip() - 28) / 2);
        gtk::gtk_popover_menu_add_child(popup.cast(), zoom_row, c"zoom".as_ptr());
        gtk::gtk_menu_button_set_popover(menu.cast(), popup.cast());
        connect!(popup, c"show", popup_shown, shell);
        connect!(popup, c"closed", popup_closed, shell);
        reveal::connect(stage, shell);
        connect!(strip, c"get-child-position", strip_position, shell);
        connect!(window, c"notify::focus-widget", focus_changed, shell);
        connect!(window, c"unrealize", unrealized, shell);
        connect!(window, c"close-request", close_requested, shell);
        gobject_sys::g_object_unref(commands.cast());
        let motion = gtk::gtk_event_controller_motion_new();
        gtk::gtk_event_controller_set_propagation_phase(motion, gtk::GTK_PHASE_CAPTURE);
        connect!(motion, c"motion", moved, shell);
        gtk::gtk_widget_add_controller(scene, motion);
        let right_click = gtk::gtk_gesture_click_new();
        gtk::gtk_gesture_single_set_button(right_click.cast(), 3);
        connect!(right_click, c"released", context_menu, shell);
        gtk::gtk_widget_add_controller(body, right_click.cast());
        let page_context = gtk::gtk_gesture_click_new();
        gtk::gtk_gesture_single_set_button(page_context.cast(), 3);
        connect!(page_context, c"released", context_menu, shell);
        gtk::gtk_widget_add_controller((*shell).reader.canvas, page_context.cast());

        (*shell).settings_signals.set([
            connect!(
                settings,
                c"notify::gtk-decoration-layout",
                decoration_changed,
                shell
            ),
            connect!(settings, c"notify::gtk-theme-name", system_changed, shell),
            connect!(
                settings,
                c"notify::gtk-enable-animations",
                system_changed,
                shell
            ),
        ]);
        (*shell).rebuild_buttons();
        settings::sync_font(&*shell);
        (*shell).apply_theme((*shell).want_dark(), false);
        gtk::gtk_window_present(window.cast());
        let surface = gtk::gtk_native_get_surface(window.cast());
        if !surface.is_null() {
            gobject_sys::g_object_ref(surface.cast());
            (*shell).scale_signal.set((
                surface,
                connect!(surface, c"notify::scale", scale_changed, shell),
            ));
        }
        portal::watch(&*shell);
        shell
    }
}

unsafe fn css(widget: *mut gtk::GtkWidget, class: &CStr) {
    unsafe { gtk::gtk_widget_add_css_class(widget, class.as_ptr()) }
}

unsafe fn label(widget: *mut gtk::GtkWidget, name: &CStr) {
    unsafe {
        gtk::gtk_accessible_update_property(
            widget.cast(),
            gtk::GTK_ACCESSIBLE_PROPERTY_LABEL,
            name.as_ptr(),
            -1_i32,
        )
    }
}

unsafe fn string_property(object: *mut gobject_sys::GObject, name: &CStr) -> Option<String> {
    unsafe {
        let mut raw: *mut std::ffi::c_char = ptr::null_mut();
        gobject_sys::g_object_get(
            object,
            name.as_ptr(),
            &mut raw,
            ptr::null::<std::ffi::c_char>(),
        );
        let value = (!raw.is_null()).then(|| CStr::from_ptr(raw).to_string_lossy().into_owned());
        glib_sys::g_free(raw.cast());
        value
    }
}

/// GTK names Shift before Ctrl. The approved menu names Ctrl first.
unsafe fn order_shortcuts(widget: *mut gtk::GtkWidget) {
    unsafe {
        if gobject_sys::g_type_check_instance_is_a(widget.cast(), gtk::gtk_label_get_type()) != 0
            && let Some(rest) = CStr::from_ptr(gtk::gtk_label_get_text(widget.cast()))
                .to_string_lossy()
                .strip_prefix("Shift+Ctrl+")
        {
            let text = std::ffi::CString::new(format!("Ctrl+Shift+{rest}")).unwrap();
            gtk::gtk_label_set_text(widget.cast(), text.as_ptr());
        }
        let mut child = gtk::gtk_widget_get_first_child(widget);
        while !child.is_null() {
            order_shortcuts(child);
            child = gtk::gtk_widget_get_next_sibling(child);
        }
    }
}

unsafe fn zoom_row() -> (*mut gtk::GtkWidget, *mut gtk::GtkWidget) {
    unsafe {
        let row = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 0);
        css(row, c"zoom-row");
        gtk::gtk_widget_set_sensitive(row, 0);
        let name = gtk::gtk_label_new(c"Zoom".as_ptr());
        gtk::gtk_widget_set_hexpand(name, 1);
        gtk::gtk_label_set_xalign(name.cast(), 0.0);
        gtk::gtk_box_append(row.cast(), name);
        let value = gtk::gtk_label_new(c"100%".as_ptr());
        for (child, width, name, action) in [
            (
                icons::new(Icon::Less, 9, 20),
                31,
                c"Zoom out",
                c"win.zoom-out",
            ),
            (value, 61, c"Reset zoom", c"win.zoom-reset"),
            (
                icons::new(Icon::More, 9, 20),
                31,
                c"Zoom in",
                c"win.zoom-in",
            ),
        ] {
            let button = gtk::gtk_button_new();
            gtk::gtk_button_set_child(button.cast(), child);
            gtk::gtk_widget_set_size_request(button, width, -1);
            gtk::gtk_widget_set_focus_on_click(button, 0);
            gtk::gtk_actionable_set_action_name(button.cast(), action.as_ptr());
            label(button, name);
            gtk::gtk_box_append(row.cast(), button);
        }
        (row, value)
    }
}

impl Shell {
    unsafe fn show_zoom(&self, available: bool, percent: &CStr) {
        unsafe {
            gtk::gtk_widget_set_sensitive(self.zoom_row, i32::from(available));
            gtk::gtk_label_set_text(self.zoom_value, percent.as_ptr());
        }
    }

    unsafe fn show_edited(&self, note: &CStr, edited: bool) {
        unsafe {
            gtk::gtk_label_set_text(self.note.cast(), note.as_ptr());
            gtk::gtk_widget_set_visible(self.note, i32::from(!note.is_empty()));
            gtk::gtk_widget_set_visible(self.dot, i32::from(edited));
            let app = gtk::gtk_window_get_application(self.window);
            if app.is_null() {
                return;
            }
            if edited && self.inhibit.get() == 0 {
                self.inhibit.set(gtk::gtk_application_inhibit(
                    app,
                    self.window,
                    gtk::GTK_APPLICATION_INHIBIT_LOGOUT,
                    c"A document has unsaved changes.".as_ptr(),
                ));
            } else if !edited && self.inhibit.get() != 0 {
                gtk::gtk_application_uninhibit(app, self.inhibit.replace(0));
            }
        }
    }

    unsafe fn disconnect_scale(&self) {
        let (surface, id) = self.scale_signal.replace((ptr::null_mut(), 0));
        if id != 0 {
            unsafe {
                gobject_sys::g_signal_handler_disconnect(surface.cast(), id);
                gobject_sys::g_object_unref(surface.cast());
            }
        }
    }

    unsafe fn rebuild_buttons(&self) {
        unsafe {
            for widget in self.captions.take().into_iter().flatten() {
                gtk::gtk_overlay_remove_overlay(self.strip.cast(), widget);
            }
            let (left, right) = if self.desktop == Desktop::Server {
                (vec![], vec![])
            } else {
                let fallback = if self.desktop == Desktop::Gnome {
                    ":close"
                } else {
                    ":minimize,maximize,close"
                };
                let layout = string_property(self.settings.cast(), c"gtk-decoration-layout");
                chrome::button_order(layout.as_deref().unwrap_or(fallback))
            };
            let plasma = self.desktop == Desktop::Plasma;
            let size = if plasma { 18 } else { 24 };
            self.captions.replace([left, right].map(|buttons| {
                buttons
                    .into_iter()
                    .map(|button| {
                        let (icon, action, title) = match button {
                            Button::Close => (
                                if plasma {
                                    Icon::PlasmaClose
                                } else {
                                    Icon::Close
                                },
                                c"win.close",
                                c"Close",
                            ),
                            Button::Minimize => (
                                if plasma {
                                    Icon::PlasmaMinimize
                                } else {
                                    Icon::Minimize
                                },
                                c"win.minimize",
                                c"Minimize",
                            ),
                            Button::Maximize => (
                                if plasma {
                                    Icon::PlasmaMaximize
                                } else {
                                    Icon::Maximize
                                },
                                c"win.maximize",
                                c"Maximize or restore",
                            ),
                        };
                        let widget = gtk::gtk_button_new();
                        gtk::gtk_button_set_child(widget.cast(), icons::new(icon, size, size));
                        gtk::gtk_actionable_set_action_name(widget.cast(), action.as_ptr());
                        css(widget, c"caption");
                        if button == Button::Close {
                            css(widget, c"close");
                        }
                        label(widget, title);
                        gtk::gtk_overlay_add_overlay(self.strip.cast(), widget);
                        widget
                    })
                    .collect()
            }));
            gtk::gtk_widget_queue_allocate(self.strip);
        }
    }

    unsafe fn want_dark(&self) -> bool {
        match self.prefs.borrow().appearance {
            Appearance::Light => false,
            Appearance::Dark => true,
            Appearance::System => unsafe {
                self.system_dark.get().unwrap_or_else(|| {
                    string_property(self.settings.cast(), c"gtk-theme-name")
                        .is_some_and(|name| name.to_ascii_lowercase().contains("dark"))
                })
            },
        }
    }

    /// Sizes the window for a document. The strip is not part of `height`.
    unsafe fn resize(&self, width: i32, height: i32) {
        unsafe {
            let height = height + self.desktop.strip();
            if x11::is_x11(self.window.cast()) {
                x11::resize(self.window, (width, height));
            } else {
                gtk::gtk_window_set_default_size(self.window, width, height);
            }
        }
    }

    /// Whether the desktop lets the window choose its own size.
    unsafe fn floating(&self) -> bool {
        unsafe {
            let surface = gtk::gtk_native_get_surface(self.window.cast());
            !surface.is_null()
                && gdk::gdk_toplevel_get_state(surface.cast())
                    & (gdk::GDK_TOPLEVEL_STATE_MAXIMIZED
                        | gdk::GDK_TOPLEVEL_STATE_FULLSCREEN
                        | gdk::GDK_TOPLEVEL_STATE_TILED)
                    == 0
        }
    }

    unsafe fn reduced(&self) -> bool {
        let mut enabled = 1_i32;
        unsafe {
            gobject_sys::g_object_get(
                self.settings.cast(),
                c"gtk-enable-animations".as_ptr(),
                &mut enabled,
                ptr::null::<std::ffi::c_char>(),
            );
        }
        self.prefs.borrow().reduce_motion || enabled == 0
    }

    unsafe fn set_prefs(&self, value: Prefs, animate: bool) {
        if let Err(error) = value.save() {
            eprintln!("Griffo could not save Preferences: {error}");
        }
        unsafe {
            let app = gtk::gtk_window_get_application(self.window);
            let ui = &*app_ui(app, gtk::gtk_widget_get_display(self.window.cast()));
            let font_changed = ui.prefs.borrow().font != value.font;
            ui.prefs.replace(value.clone());
            self.prefs.replace(value.clone());
            if font_changed {
                settings::sync_font(self);
            }
            let mut windows = gtk::gtk_application_get_windows(app);
            while let Some(window) = windows.as_ref() {
                if let Some(shell) = shell_for(window.data.cast()).as_ref() {
                    shell.prefs.replace(value.clone());
                    shell.apply_theme(shell.want_dark(), animate && ptr::eq(shell, self));
                    shell.reader.prefs_changed(shell);
                    settings::sync_theme(shell);
                }
                windows = window.next;
            }
        }
    }

    unsafe fn apply_theme(&self, dark: bool, animate: bool) {
        unsafe {
            let reduced = self.reduced();
            if reduced {
                self.finish_reveal();
            }
            let changed = self.dark.get() != dark;
            let target = (changed && animate && !reduced && self.reveal.borrow().is_none())
                .then_some(if dark {
                    crate::document::Theme::Dark
                } else {
                    crate::document::Theme::Light
                });
            if self.reader.prepare_theme(self, target) {
                return;
            }
            if changed {
                let interrupted = self.reveal.borrow().is_some();
                self.finish_reveal();
                if animate && !interrupted && !reduced {
                    self.begin_reveal();
                }
                self.dark.set(dark);
            }
            gtk::gtk_widget_set_css_classes(
                self.scene,
                [
                    c"scene".as_ptr(),
                    if dark { c"dark" } else { c"light" }.as_ptr(),
                    if reduced {
                        c"still".as_ptr()
                    } else {
                        ptr::null()
                    },
                    ptr::null(),
                ]
                .as_ptr()
                .cast_mut(),
            );
            let (icon, name) = if dark {
                (Icon::Sun, c"Switch to light")
            } else {
                (Icon::Moon, c"Switch to dark")
            };
            ask::sync_theme(self);
            icons::set(self.theme_icon, icon);
            label(self.theme, name);
            if changed {
                self.reader.refresh(self);
            }
        }
    }

    unsafe fn scale(&self) -> f64 {
        unsafe {
            let surface = gtk::gtk_native_get_surface(self.window.cast());
            if surface.is_null() {
                1.0
            } else {
                gdk::gdk_surface_get_scale(surface)
            }
        }
    }

    unsafe fn client_area(&self) -> Option<ClientArea> {
        unsafe {
            ClientArea::new(
                gtk::gtk_widget_get_width(self.scene),
                gtk::gtk_widget_get_height(self.scene),
                self.scale(),
            )
        }
    }

    unsafe fn begin_reveal(&self) {
        unsafe {
            let Some(area) = self.client_area() else {
                return;
            };
            let clock = gtk::gtk_widget_get_frame_clock(self.scene);
            if clock.is_null() {
                return;
            }
            let snapshot = gtk::gtk_snapshot_new();
            gdk::gdk_paintable_snapshot(
                self.snapshot,
                snapshot.cast(),
                area.width.into(),
                area.height.into(),
            );
            let node = gtk::gtk_snapshot_free_to_node(snapshot);
            if node.is_null() {
                return;
            }
            let (mut x, mut y) = (0.0, 0.0);
            if gtk::gtk_widget_translate_coordinates(
                self.theme,
                self.scene,
                f64::from(gtk::gtk_widget_get_width(self.theme)) / 2.0,
                f64::from(gtk::gtk_widget_get_height(self.theme)) / 2.0,
                &mut x,
                &mut y,
            ) == 0
            {
                gsk4_sys::gsk_render_node_unref(node);
                return;
            }
            self.reveal.replace(Some(Frame {
                node,
                area,
                center: (x, y),
                start: gdk::gdk_frame_clock_get_frame_time(clock),
                radius: 0.0,
            }));
            self.tick.set(gtk::gtk_widget_add_tick_callback(
                self.scene,
                Some(tick),
                std::ptr::from_ref(self).cast_mut().cast(),
                None,
            ));
        }
    }

    unsafe fn finish_reveal(&self) {
        unsafe {
            if self.tick.get() != 0 {
                gtk::gtk_widget_remove_tick_callback(self.scene, self.tick.replace(0));
            }
            if self.reveal.replace(None).is_some() {
                gtk::gtk_widget_queue_draw(self.stage);
            }
        }
    }

    unsafe fn show_title(&self) {
        unsafe {
            gtk::gtk_widget_set_opacity(self.menu, 1.0);
            gtk::gtk_widget_set_can_target(self.menu, 1);
            gtk::gtk_widget_set_opacity(self.reader.position, 1.);
            gtk::gtk_widget_set_opacity(self.reader.bar, 1.);
            gtk::gtk_widget_set_can_target(self.reader.bar, 1);
            if self.hide_title.get() != 0 {
                glib_sys::g_source_remove(self.hide_title.replace(0));
            }
            self.hide_title.set(glib_sys::g_timeout_add(
                1500,
                Some(hide_title),
                std::ptr::from_ref(self).cast_mut().cast(),
            ));
        }
    }
}

unsafe extern "C" fn decoration_changed(
    _: *mut gtk::GtkSettings,
    _: *mut gobject_sys::GParamSpec,
    data: *mut c_void,
) {
    unsafe { (&*data.cast::<Shell>()).rebuild_buttons() }
}

unsafe extern "C" fn system_changed(
    _: *mut gtk::GtkSettings,
    _: *mut gobject_sys::GParamSpec,
    data: *mut c_void,
) {
    let shell = unsafe { &*data.cast::<Shell>() };
    unsafe {
        shell.apply_theme(shell.want_dark(), false);
        settings::sync_theme(shell);
    }
}

unsafe extern "C" fn close_requested(_: *mut gtk::GtkWindow, data: *mut c_void) -> i32 {
    unsafe {
        let shell = &*data.cast::<Shell>();
        i32::from(!shell.reader.may_leave(shell, reader::editing::Leave::Close))
    }
}

unsafe extern "C" fn unrealized(_: *mut gtk::GtkWidget, data: *mut c_void) {
    let shell = unsafe { &*data.cast::<Shell>() };
    unsafe {
        shell.finish_reveal();
        if shell.hide_title.get() != 0 {
            glib_sys::g_source_remove(shell.hide_title.replace(0));
        }
        for signal in shell.settings_signals.replace([0; 3]) {
            if signal != 0 {
                gobject_sys::g_signal_handler_disconnect(shell.settings.cast(), signal);
            }
        }
        portal::disconnect(shell);
        shell.disconnect_scale();
        shell.reader.disconnect();
        shell.reader.sidebar.close_menu();
    }
}

unsafe extern "C" fn scale_changed(
    _: *mut gdk::GdkSurface,
    _: *mut gobject_sys::GParamSpec,
    data: *mut c_void,
) {
    let shell = unsafe { &*data.cast::<Shell>() };
    unsafe {
        gtk::gtk_widget_queue_allocate(shell.scene);
        shell.reader.refresh(shell);
    }
}

unsafe extern "C" fn action_activated(
    action: *mut gio::GSimpleAction,
    _: *mut glib_sys::GVariant,
    data: *mut c_void,
) {
    let shell = unsafe { &*data.cast::<Shell>() };
    unsafe {
        match CStr::from_ptr(gio::g_action_get_name(action.cast())).to_bytes() {
            b"open" => dialogs::open(shell),
            b"save" => shell.reader.save(shell),
            b"save-as" => dialogs::save_as(shell),
            b"undo" => shell.reader.undo_deletion(shell),
            b"delete-pages" => {
                let pages = shell.reader.sidebar.targeted.take();
                shell.reader.delete_pages(shell, &pages);
            }
            b"zoom-in" => shell.reader.zoom(shell, Some(1.25), None),
            b"zoom-out" => shell.reader.zoom(shell, Some(0.8), None),
            b"zoom-reset" => shell.reader.zoom(shell, None, None),
            b"show-folder" => dialogs::show_folder(shell),
            b"retry" => shell.reader.retry(shell),
            b"open-associated" => shell.reader.open_associated(shell),
            b"preferences" => settings::open(shell),
            b"sidebar" => shell.reader.sidebar.toggle(shell),
            b"find" => shell.reader.findbar.show(shell),
            b"find-next" => shell.reader.step_find(shell, true),
            b"find-previous" => shell.reader.step_find(shell, false),
            b"find-close" => shell.reader.findbar.hide(shell),
            b"commands" => {
                shell.reader.findbar.hide(shell);
                shell.show_title();
                gtk::gtk_menu_button_popup(shell.menu.cast());
            }
            b"close" => gtk::gtk_window_close(shell.window),
            b"minimize" => gtk::gtk_window_minimize(shell.window),
            b"maximize" => {
                if gtk::gtk_window_is_maximized(shell.window) != 0 {
                    gtk::gtk_window_unmaximize(shell.window);
                } else {
                    gtk::gtk_window_maximize(shell.window);
                }
            }
            b"theme" => {
                let mut prefs = shell.prefs.borrow().clone();
                prefs.appearance = if shell.reader.requested_dark(shell) {
                    Appearance::Light
                } else {
                    Appearance::Dark
                };
                shell.set_prefs(prefs, true);
            }
            _ => {}
        }
    }
}

unsafe extern "C" fn tick(
    _: *mut gtk::GtkWidget,
    clock: *mut gdk::GdkFrameClock,
    data: *mut c_void,
) -> i32 {
    let shell = unsafe { &*data.cast::<Shell>() };
    unsafe {
        let mut reveal = shell.reveal.borrow_mut();
        let Some(frame) = reveal.as_mut() else {
            shell.tick.set(0);
            return 0;
        };
        let elapsed =
            (gdk::gdk_frame_clock_get_frame_time(clock) - frame.start) as f64 / 1_000_000.0;
        if elapsed >= reveal::DURATION || Some(frame.area) != shell.client_area() || shell.reduced()
        {
            reveal.take();
            shell.tick.set(0);
            gtk::gtk_widget_queue_draw(shell.stage);
            return 0;
        }
        frame.radius =
            reveal::progress(elapsed) * frame.area.radius(frame.center.0, frame.center.1);
        gtk::gtk_widget_queue_draw(shell.stage);
        1
    }
}

unsafe extern "C" fn strip_position(
    strip: *mut gtk::GtkOverlay,
    widget: *mut gtk::GtkWidget,
    allocation: *mut gtk::GtkAllocation,
    data: *mut c_void,
) -> i32 {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let (width, height) = (
            gtk::gtk_widget_get_width(strip.cast()),
            shell.desktop.strip(),
        );
        let natural = |widget| {
            let (mut width, mut height) = (0, 0);
            gtk::gtk_widget_measure(
                widget,
                gtk::GTK_ORIENTATION_HORIZONTAL,
                -1,
                ptr::null_mut(),
                &mut width,
                ptr::null_mut(),
                ptr::null_mut(),
            );
            gtk::gtk_widget_measure(
                widget,
                gtk::GTK_ORIENTATION_VERTICAL,
                -1,
                ptr::null_mut(),
                &mut height,
                ptr::null_mut(),
                ptr::null_mut(),
            );
            (width, height)
        };
        let (first, step, size, gap) = match shell.desktop {
            Desktop::Gnome => (12, 37, 24, 28),
            Desktop::Plasma => (5, 24, 18, 29),
            Desktop::Server => (0, 0, 0, 0),
        };
        let captions = shell.captions.borrow();
        let edge = |count: usize| match count as i32 {
            0 => 0,
            count => first + (count - 1) * step + size,
        };
        let (left, right) = (edge(captions[0].len()), edge(captions[1].len()));
        let icons = if left == 0 { 16 } else { left + 30 };
        let sidebar = gtk::gtk_widget_get_visible(shell.reader.sidebar.button) != 0;
        let theme = icons + if sidebar { 28 } else { 0 };
        let inset = match (shell.desktop, right) {
            (Desktop::Server, _) => 36,
            (_, 0) => 20,
            _ => right + gap,
        };
        if widget == shell.reader.sidebar.divider {
            *allocation = gtk::GtkAllocation {
                x: shell.reader.sidebar.divider_x(),
                y: 0,
                width: 1,
                height,
            };
            return 1;
        }
        if widget == shell.dot {
            let gap = if shell.desktop == Desktop::Plasma {
                7
            } else {
                10
            };
            let x = match (left, right) {
                (0, 0) => width - 26,
                (left, 0) => left + 12,
                (_, right) => width - right - gap - 6,
            };
            *allocation = gtk::GtkAllocation {
                x,
                y: (height - 6) / 2,
                width: 6,
                height: 6,
            };
            return 1;
        }
        // The title and the find field center over the page, beside an open sidebar.
        let start = shell.reader.sidebar.divider_x() + 1;
        let free = width - start;
        let before = theme + 24 + 12 - start;
        let caption = |side: usize| captions[side].iter().position(|&item| item == widget);
        let (x, w, h) = if let Some(index) = caption(0) {
            (first + index as i32 * step, size, size)
        } else if let Some(index) = caption(1) {
            let back = captions[1].len() - 1 - index;
            (width - first - size - back as i32 * step, size, size)
        } else if widget == shell.theme {
            (theme, 24, 24)
        } else if widget == shell.reader.sidebar.button {
            (icons, 24, 24)
        } else if widget == shell.menu {
            let (w, _) = natural(widget);
            let mut minimum = 0;
            gtk::gtk_widget_measure(
                widget,
                gtk::GTK_ORIENTATION_HORIZONTAL,
                -1,
                &mut minimum,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            let (position, _) = natural(shell.reader.position);
            let after = if position > 0 {
                inset + position + 20
            } else {
                right + 12
            };
            let w = w.min(free - 2 * after.max(before)).max(minimum);
            let w = w + (free - w).rem_euclid(2);
            (start + (free - w) / 2, w, 28)
        } else if widget == shell.reader.findbar.entry {
            let (status, _) = natural(shell.reader.findbar.status);
            let w = 360.min(free - 2 * (inset + status + 12).max(before)).max(0);
            (start + (free - w) / 2, w, 20)
        } else {
            let (w, _) = natural(widget);
            (width - inset - w, w, 20)
        };
        *allocation = gtk::GtkAllocation {
            x,
            y: (height - h) / 2,
            width: w,
            height: h,
        };
        1
    }
}

unsafe extern "C" fn moved(
    _: *mut gtk::GtkEventControllerMotion,
    _: f64,
    _: f64,
    data: *mut c_void,
) {
    unsafe { (&*data.cast::<Shell>()).show_title() }
}

unsafe extern "C" fn context_menu(
    _: *mut gtk::GtkGestureClick,
    _: i32,
    _: f64,
    _: f64,
    data: *mut c_void,
) {
    let shell = unsafe { &*data.cast::<Shell>() };
    unsafe {
        shell.reader.findbar.hide(shell);
        shell.show_title();
        gtk::gtk_menu_button_popup(shell.menu.cast());
    }
}

/// GTK fills in the shortcuts after the menu is made, so they are put in order as it opens.
unsafe extern "C" fn popup_shown(popup: *mut gtk::GtkWidget, _: *mut c_void) {
    unsafe { order_shortcuts(popup) }
}

unsafe extern "C" fn popup_closed(_: *mut gtk::GtkPopover, data: *mut c_void) {
    unsafe { (&*data.cast::<Shell>()).show_title() }
}

unsafe extern "C" fn focus_changed(
    _: *mut gtk::GtkWindow,
    _: *mut gobject_sys::GParamSpec,
    data: *mut c_void,
) {
    let shell = unsafe { &*data.cast::<Shell>() };
    unsafe {
        let focus = gtk::gtk_window_get_focus(shell.window);
        shell.reader.findbar.focus_changed(shell, focus);
        if !focus.is_null()
            && (focus == shell.menu || gtk::gtk_widget_is_ancestor(focus, shell.menu) != 0)
        {
            shell.show_title();
        }
    }
}

unsafe extern "C" fn hide_title(data: *mut c_void) -> i32 {
    let shell = unsafe { &*data.cast::<Shell>() };
    shell.hide_title.set(0);
    unsafe {
        let popup = gtk::gtk_menu_button_get_popover(shell.menu.cast());
        let focus = gtk::gtk_window_get_focus(shell.window);
        if gtk::gtk_widget_get_visible(popup.cast()) == 0
            && (focus.is_null()
                || (focus != shell.menu && gtk::gtk_widget_is_ancestor(focus, shell.menu) == 0))
        {
            gtk::gtk_widget_set_can_target(shell.menu, 0);
            gtk::gtk_widget_set_opacity(shell.menu, 0.0);
            gtk::gtk_widget_set_opacity(shell.reader.position, 0.);
            gtk::gtk_widget_set_opacity(shell.reader.bar, 0.);
            gtk::gtk_widget_set_can_target(shell.reader.bar, 0);
        }
    }
    0
}
