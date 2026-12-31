mod about;
mod color;

use std::{
    cell::Cell,
    ffi::{CStr, CString, c_void},
    ptr,
};

use gdk4_sys as gdk;
use gtk4_sys as gtk;
use pango_sys as pango;

use super::{
    APP_ID, Appearance, Desktop, Shell, connect, css,
    icons::{self, Icon},
    label,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Settings,
    About,
    Licenses,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Extra {
    Font,
    Color(color::Kind),
}

struct Panel {
    shell: *const Shell,
    window: *mut gtk::GtkWindow,
    root: *mut gtk::GtkWidget,
    title: *mut gtk::GtkLabel,
    corner: *mut gtk::GtkWidget,
    body: Cell<*mut gtk::GtkWidget>,
    page: Cell<Page>,
    extra: Cell<Option<Extra>>,
}

pub(super) unsafe fn open(shell: &Shell) {
    unsafe {
        if let Some(panel) = panel(shell) {
            panel.page.set(Page::Settings);
            panel.extra.set(None);
            panel.render();
            gtk::gtk_window_present(panel.window);
            return;
        }
        let window = gtk::gtk_window_new().cast::<gtk::GtkWindow>();
        gtk::gtk_window_set_title(window, c"Preferences".as_ptr());
        gtk::gtk_window_set_icon_name(window, APP_ID.as_ptr());
        gtk::gtk_window_set_transient_for(window, shell.window);
        gtk::gtk_window_set_destroy_with_parent(window, 1);
        gtk::gtk_window_set_hide_on_close(window, 1);
        gtk::gtk_window_set_resizable(window, 0);
        css(window.cast(), c"griffo");
        css(
            window.cast(),
            match shell.desktop {
                Desktop::Gnome => c"gnome",
                Desktop::Plasma => c"plasma",
                Desktop::Server => c"server",
            },
        );
        if shell.desktop != Desktop::Server {
            let placeholder = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 0);
            gtk::gtk_widget_set_visible(placeholder, 0);
            gtk::gtk_window_set_titlebar(window, placeholder);
        }
        let root = gtk::gtk_box_new(gtk::GTK_ORIENTATION_VERTICAL, 0);
        gtk::gtk_window_set_child(window, root);
        let strip = gtk::gtk_center_box_new();
        css(strip, c"strip");
        gtk::gtk_widget_set_size_request(strip, 492, shell.desktop.strip());
        let title = text("Preferences");
        css(title, c"strong");
        gtk::gtk_widget_set_halign(title, gtk::GTK_ALIGN_CENTER);
        gtk::gtk_center_box_set_center_widget(strip.cast(), title);
        let corner = button("About");
        css(corner, c"corner");
        gtk::gtk_widget_set_valign(corner, gtk::GTK_ALIGN_CENTER);
        let end = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 12);
        gtk::gtk_widget_set_halign(end, gtk::GTK_ALIGN_END);
        gtk::gtk_widget_set_margin_end(
            end,
            match shell.desktop {
                Desktop::Gnome => 12,
                Desktop::Plasma => 5,
                Desktop::Server => 12,
            },
        );
        gtk::gtk_box_append(end.cast(), corner);
        if shell.desktop != Desktop::Server {
            let (icon, size) = if shell.desktop == Desktop::Plasma {
                (Icon::PlasmaClose, 18)
            } else {
                (Icon::Close, 24)
            };
            let close = gtk::gtk_button_new();
            gtk::gtk_button_set_child(close.cast(), icons::new(icon, size, size));
            css(close, c"caption");
            css(close, c"close");
            label(close, c"Close Preferences");
            gtk::gtk_widget_set_valign(close, gtk::GTK_ALIGN_CENTER);
            clicked(close, move || gtk::gtk_window_close(window));
            gtk::gtk_box_append(end.cast(), close);
            let handle = gtk::gtk_window_handle_new();
            gtk::gtk_window_handle_set_child(handle.cast(), strip);
            gtk::gtk_box_append(root.cast(), handle);
        } else {
            gtk::gtk_box_append(root.cast(), strip);
        }
        gtk::gtk_center_box_set_end_widget(strip.cast(), end);
        let panel = Box::into_raw(Box::new(Panel {
            shell,
            window,
            root,
            title: title.cast(),
            corner,
            body: Cell::new(ptr::null_mut()),
            page: Cell::new(Page::Settings),
            extra: Cell::new(None),
        }));
        gobject_sys::g_object_set_data_full(
            window.cast(),
            c"settings-panel".as_ptr(),
            panel.cast(),
            Some(drop_panel),
        );
        shell.preferences.set(window);
        clicked(corner, move || (*panel).turn());
        let keys = gtk::gtk_event_controller_key_new();
        connect!(keys, c"key-pressed", key_pressed, panel);
        gtk::gtk_widget_add_controller(window.cast(), keys.cast());
        sync_theme(shell);
        (*panel).render();
        gtk::gtk_window_present(window);
    }
}

unsafe fn panel(shell: &Shell) -> Option<&Panel> {
    unsafe {
        let window = shell.preferences.get();
        if window.is_null() {
            None
        } else {
            gobject_sys::g_object_get_data(window.cast(), c"settings-panel".as_ptr())
                .cast::<Panel>()
                .as_ref()
        }
    }
}

pub(super) unsafe fn sync_theme(shell: &Shell) {
    unsafe {
        if let Some(panel) = panel(shell) {
            let was_dark = gtk::gtk_widget_has_css_class(panel.root, c"dark".as_ptr()) != 0;
            if shell.dark.get() {
                css(panel.root, c"dark");
                gtk::gtk_widget_remove_css_class(panel.root, c"light".as_ptr());
            } else {
                css(panel.root, c"light");
                gtk::gtk_widget_remove_css_class(panel.root, c"dark".as_ptr());
            }
            css(panel.root, c"scene");
            css(panel.root, c"settings-panel");
            if shell.reduced() {
                css(panel.root, c"still");
            } else {
                gtk::gtk_widget_remove_css_class(panel.root, c"still".as_ptr());
            }
            if !panel.body.get().is_null() {
                if was_dark != shell.dark.get()
                    && (panel.page.get() == Page::About || panel.page.get() == Page::Settings)
                {
                    panel.render();
                } else if panel.page.get() == Page::Settings {
                    panel.mark_appearance();
                }
            }
        }
    }
}

pub(super) unsafe fn sync_font(shell: &Shell) {
    unsafe {
        let saved = shell.prefs.borrow().font.clone();
        let css = saved
            .filter(|font| {
                families(shell.scene)
                    .iter()
                    .any(|available| available == font)
            })
            .map(|name| {
                let name = name.replace('\\', "\\\\").replace('"', "\\\"");
                format!(".griffo .scene {{ font-family: \"{name}\"; }}")
            })
            .unwrap_or_default();
        gtk::gtk_css_provider_load_from_data(
            shell.font_provider,
            css.as_ptr().cast(),
            css.len() as isize,
        );
    }
}

impl Panel {
    fn shell(&self) -> &Shell {
        unsafe { &*self.shell }
    }

    unsafe fn turn(&self) {
        self.extra.set(None);
        self.page.set(match self.page.get() {
            Page::Settings | Page::Licenses => Page::About,
            Page::About => Page::Settings,
        });
        unsafe {
            self.render();
            gtk::gtk_widget_grab_focus(self.corner);
        }
    }

    unsafe fn render(&self) {
        unsafe {
            let old = self.body.replace(ptr::null_mut());
            if !old.is_null() {
                gtk::gtk_window_set_focus(self.window, ptr::null_mut());
                gtk::gtk_box_remove(self.root.cast(), old);
            }
            let title = match self.page.get() {
                Page::Settings => c"Preferences",
                Page::About => c"About",
                Page::Licenses => c"Licenses",
            };
            gtk::gtk_window_set_title(self.window, title.as_ptr());
            gtk::gtk_label_set_label(self.title, title.as_ptr());
            gtk::gtk_button_set_label(
                self.corner.cast(),
                match self.page.get() {
                    Page::Settings => c"About",
                    Page::About => c"Preferences",
                    Page::Licenses => c"About",
                }
                .as_ptr(),
            );
            let height = match (self.page.get(), self.extra.get()) {
                (Page::Licenses, _) | (Page::Settings, Some(Extra::Font)) => 488,
                (Page::Settings, Some(Extra::Color(_))) => 368,
                _ => 272,
            };
            let body = match self.page.get() {
                Page::Settings => self.preferences(),
                Page::About => about::overview(self),
                Page::Licenses => about::licenses(),
            };
            gtk::gtk_widget_set_size_request(body, 492, height);
            gtk::gtk_window_set_default_size(
                self.window,
                492,
                height + self.shell().desktop.strip(),
            );
            gtk::gtk_box_append(self.root.cast(), body);
            self.body.set(body);
            self.mark_appearance();
            if self.extra.get() == Some(Extra::Font) {
                let entry =
                    gobject_sys::g_object_get_data(body.cast(), c"font-entry".as_ptr()).cast();
                gtk::gtk_widget_grab_focus(entry);
            }
        }
    }

    unsafe fn mark_appearance(&self) {
        if self.page.get() != Page::Settings {
            return;
        }
        let chosen = match self.shell().prefs.borrow().appearance {
            Appearance::System => 0,
            Appearance::Light => 1,
            Appearance::Dark => 2,
        };
        unsafe {
            let row =
                gobject_sys::g_object_get_data(self.body.get().cast(), c"appearance-row".as_ptr())
                    .cast();
            let mut current = gtk::gtk_widget_get_first_child(row);
            for index in 0..3 {
                mark_choice(current, index == chosen);
                current = gtk::gtk_widget_get_next_sibling(current);
            }
        }
    }

    unsafe fn preferences(&self) -> *mut gtk::GtkWidget {
        let data = std::ptr::from_ref(self);
        let prefs = self.shell().prefs.borrow().clone();
        unsafe {
            let body = gtk::gtk_fixed_new();
            let appearance = choice_row(body, "Appearance", 26);
            gobject_sys::g_object_set_data(
                body.cast(),
                c"appearance-row".as_ptr(),
                appearance.cast(),
            );
            for (value, title) in [
                (Appearance::System, "System"),
                (Appearance::Light, "Light"),
                (Appearance::Dark, "Dark"),
            ] {
                let item = button(title);
                mark_choice(item, prefs.appearance == value);
                gtk::gtk_box_append(appearance.cast(), item);
                clicked(item, move || {
                    let shell = (*data).shell();
                    let mut next = shell.prefs.borrow().clone();
                    next.appearance = value;
                    shell.set_prefs(next, false);
                });
            }
            let motion = choice_row(body, "Reduce motion", 66);
            for (value, title) in [(false, "Off"), (true, "On")] {
                let item = button(title);
                mark_choice(item, prefs.reduce_motion == value);
                gtk::gtk_box_append(motion.cast(), item);
                clicked(item, move || {
                    let shell = (*data).shell();
                    let mut next = shell.prefs.borrow().clone();
                    next.reduce_motion = value;
                    shell.set_prefs(next, false);
                    set_selected(motion, usize::from(value));
                });
            }
            let margins = choice_row(body, "Page margins", 106);
            for (index, name) in ["Original", "Top and bottom", "All sides"]
                .into_iter()
                .enumerate()
            {
                let item = button(name);
                mark_choice(item, prefs.margins == index);
                gtk::gtk_box_append(margins.cast(), item);
                clicked(item, move || {
                    let shell = (*data).shell();
                    let mut next = shell.prefs.borrow().clone();
                    next.margins = index;
                    shell.set_prefs(next, false);
                    set_selected(margins, index);
                });
            }
            let show_accent = self.extra.get() == Some(Extra::Color(color::Kind::Accent));
            let show_select = self.extra.get() == Some(Extra::Color(color::Kind::Select));
            color::row(self, body, color::Kind::Accent, 146, show_accent);
            color::row(
                self,
                body,
                color::Kind::Select,
                if show_accent { 282 } else { 186 },
                show_select,
            );
            self.font_row(body, if show_accent || show_select { 322 } else { 226 });
            body
        }
    }

    unsafe fn font_row(&self, body: *mut gtk::GtkWidget, y: i32) {
        unsafe {
            let font = self.shell().prefs.borrow().font.clone();
            let available = families(self.root);
            let name = match font.as_deref() {
                Some(name) if !available.iter().any(|value| value == name) => {
                    format!("{name} — not installed")
                }
                Some(name) => name.to_owned(),
                None => "System font".to_owned(),
            };
            let data = std::ptr::from_ref(self);
            let row_label = text("Interface font");
            put(body, row_label, 24, y, 124, 20);
            if self.extra.get() != Some(Extra::Font) {
                let field = button(&name);
                css(field, c"font-field");
                gtk::gtk_label_set_xalign(gtk::gtk_button_get_child(field.cast()).cast(), 0.0);
                put(body, field, 152, y, 316, 23);
                clicked(field, move || {
                    (*data).extra.set(Some(Extra::Font));
                    (*data).render();
                });
                return;
            }
            let entry = gtk::gtk_entry_new();
            css(entry, c"font-field");
            label(entry, c"Filter interface fonts");
            gtk::gtk_entry_set_placeholder_text(entry.cast(), c"System font".as_ptr());
            put(body, entry, 152, y, 316, 23);
            gobject_sys::g_object_set_data(body.cast(), c"font-entry".as_ptr(), entry.cast());
            let list = gtk::gtk_box_new(gtk::GTK_ORIENTATION_VERTICAL, 0);
            let scroller = gtk::gtk_scrolled_window_new();
            css(scroller, c"thin-scroll");
            gtk::gtk_scrolled_window_set_policy(
                scroller.cast(),
                gtk::GTK_POLICY_NEVER,
                gtk::GTK_POLICY_AUTOMATIC,
            );
            gtk::gtk_scrolled_window_set_overlay_scrolling(scroller.cast(), 0);
            gtk::gtk_scrolled_window_set_child(scroller.cast(), list);
            put(body, scroller, 144, y + 62, 348, 200);
            let default = self.font_button("System font", None);
            put(body, default, 144, y + 28, 332, 28);
            for name in available {
                let widget = self.font_button(&name, Some(&name));
                gtk::gtk_widget_set_size_request(widget, 332, 28);
                gtk::gtk_box_append(list.cast(), widget);
            }
            gobject_sys::g_object_set_data(
                entry.cast(),
                c"system-font-row".as_ptr(),
                default.cast(),
            );
            set_font_candidate(entry, default);
            connect!(entry, c"changed", filter_font, list);
            connect!(entry, c"activate", activate_font, list);
            let keys = gtk::gtk_event_controller_key_new();
            connect!(keys, c"key-pressed", font_key, list);
            gtk::gtk_widget_add_controller(entry, keys.cast());
        }
    }

    unsafe fn font_button(&self, title: &str, family: Option<&str>) -> *mut gtk::GtkWidget {
        unsafe {
            let button = button(title);
            let title = gtk::gtk_button_get_child(button.cast()).cast::<gtk::GtkLabel>();
            gtk::gtk_label_set_xalign(title, 0.0);
            css(button, c"font-row");
            if let Some(name) = family {
                let name = c_string(name);
                let desc = pango::pango_font_description_new();
                pango::pango_font_description_set_family(desc, name.as_ptr());
                let attrs = pango::pango_attr_list_new();
                pango::pango_attr_list_insert(attrs, pango::pango_attr_font_desc_new(desc));
                gtk::gtk_label_set_attributes(title, attrs);
                pango::pango_attr_list_unref(attrs);
                pango::pango_font_description_free(desc);
            }
            let font = family.map(str::to_owned);
            let data = std::ptr::from_ref(self);
            clicked(button, move || {
                let shell = (*data).shell();
                let mut next = shell.prefs.borrow().clone();
                next.font = font.clone();
                shell.set_prefs(next, false);
                (*data).extra.set(None);
                (*data).render();
            });
            button
        }
    }
}

unsafe extern "C" fn drop_panel(data: *mut c_void) {
    unsafe { drop(Box::from_raw(data.cast::<Panel>())) }
}

unsafe extern "C" fn key_pressed(
    _: *mut gtk::GtkEventControllerKey,
    key: u32,
    _: u32,
    state: gdk::GdkModifierType,
    data: *mut c_void,
) -> i32 {
    let panel = unsafe { &*data.cast::<Panel>() };
    unsafe {
        if key == gdk::GDK_KEY_Escape as u32 {
            if panel.extra.replace(None).is_some() {
                panel.render();
            } else if panel.page.get() != Page::Settings {
                panel.turn();
            } else {
                gtk::gtk_window_close(panel.window);
            }
            1
        } else if key == gdk::GDK_KEY_w as u32 && state & gdk::GDK_CONTROL_MASK != 0 {
            gtk::gtk_window_close(panel.window);
            1
        } else {
            0
        }
    }
}

unsafe extern "C" fn filter_font(entry: *mut gtk::GtkEditable, data: *mut c_void) {
    unsafe {
        let query = CStr::from_ptr(gtk::gtk_editable_get_text(entry))
            .to_string_lossy()
            .to_lowercase();
        let list = data.cast::<gtk::GtkWidget>();
        let default =
            gobject_sys::g_object_get_data(entry.cast(), c"system-font-row".as_ptr()).cast();
        gtk::gtk_widget_set_visible(
            default,
            i32::from(
                "system font"
                    .split_whitespace()
                    .any(|part| part.starts_with(&query))
                    || "system font".starts_with(&query),
            ),
        );
        set_font_candidate(entry.cast(), ptr::null_mut());
        let mut first_exact = ptr::null_mut::<gtk::GtkWidget>();
        let mut first_word = ptr::null_mut::<gtk::GtkWidget>();
        let mut child = gtk::gtk_widget_get_first_child(list);
        while !child.is_null() {
            let name = CStr::from_ptr(gtk::gtk_button_get_label(child.cast()))
                .to_string_lossy()
                .to_lowercase();
            let first = name.starts_with(&query);
            let other = name.split_whitespace().any(|word| word.starts_with(&query));
            if first && first_exact.is_null() {
                first_exact = child;
            }
            if other && first_word.is_null() {
                first_word = child;
            }
            gtk::gtk_widget_set_visible(child, i32::from(first || other));
            child = gtk::gtk_widget_get_next_sibling(child);
        }
        let first = if gtk::gtk_widget_get_visible(default) != 0 {
            default
        } else if !first_exact.is_null() {
            first_exact
        } else {
            first_word
        };
        set_font_candidate(entry.cast(), first);
    }
}

unsafe extern "C" fn activate_font(entry: *mut gtk::GtkEntry, data: *mut c_void) {
    unsafe {
        let candidate = gobject_sys::g_object_get_data(entry.cast(), c"active-font-row".as_ptr())
            .cast::<gtk::GtkWidget>();
        if !candidate.is_null() && gtk::gtk_widget_get_visible(candidate) != 0 {
            gtk::gtk_widget_activate(candidate);
            return;
        }
        let default =
            gobject_sys::g_object_get_data(entry.cast(), c"system-font-row".as_ptr()).cast();
        if gtk::gtk_widget_get_visible(default) != 0 {
            gtk::gtk_widget_activate(default);
            return;
        }
        let mut child = gtk::gtk_widget_get_first_child(data.cast());
        while !child.is_null() {
            if gtk::gtk_widget_get_visible(child) != 0 {
                gtk::gtk_widget_activate(child);
                return;
            }
            child = gtk::gtk_widget_get_next_sibling(child);
        }
    }
}

unsafe fn set_font_candidate(entry: *mut gtk::GtkWidget, candidate: *mut gtk::GtkWidget) {
    unsafe {
        let previous = gobject_sys::g_object_get_data(entry.cast(), c"active-font-row".as_ptr())
            .cast::<gtk::GtkWidget>();
        if !previous.is_null() {
            gtk::gtk_widget_remove_css_class(previous, c"font-candidate".as_ptr());
        }
        gobject_sys::g_object_set_data(entry.cast(), c"active-font-row".as_ptr(), candidate.cast());
        if !candidate.is_null() {
            css(candidate, c"font-candidate");
        }
    }
}

unsafe extern "C" fn font_key(
    controller: *mut gtk::GtkEventControllerKey,
    key: u32,
    _: u32,
    _: gdk::GdkModifierType,
    data: *mut c_void,
) -> i32 {
    let forward = key == gdk::GDK_KEY_Down as u32;
    if !forward && key != gdk::GDK_KEY_Up as u32 {
        return 0;
    }
    unsafe {
        let entry = gtk::gtk_event_controller_get_widget(controller.cast());
        let list = data.cast::<gtk::GtkWidget>();
        let default =
            gobject_sys::g_object_get_data(entry.cast(), c"system-font-row".as_ptr()).cast();
        let previous =
            gobject_sys::g_object_get_data(entry.cast(), c"active-font-row".as_ptr()).cast();
        let mut rows = Vec::new();
        if gtk::gtk_widget_get_visible(default) != 0 {
            rows.push(default);
        }
        let mut child = gtk::gtk_widget_get_first_child(list);
        while !child.is_null() {
            if gtk::gtk_widget_get_visible(child) != 0 {
                rows.push(child);
            }
            child = gtk::gtk_widget_get_next_sibling(child);
        }
        if !rows.is_empty() {
            let index = rows.iter().position(|row| *row == previous);
            let index = match index {
                Some(index) if forward => (index + 1).min(rows.len() - 1),
                Some(index) => index.saturating_sub(1),
                None => 0,
            };
            let row = rows[index];
            set_font_candidate(entry, row);
            if row != default {
                let scroll =
                    gtk::gtk_widget_get_ancestor(list, gtk::gtk_scrolled_window_get_type());
                let adjustment = gtk::gtk_scrolled_window_get_vadjustment(scroll.cast());
                let (mut x, mut y) = (0.0, 0.0);
                if gtk::gtk_widget_translate_coordinates(row, list, 0.0, 0.0, &mut x, &mut y) != 0 {
                    gtk::gtk_adjustment_clamp_page(
                        adjustment,
                        y,
                        y + f64::from(gtk::gtk_widget_get_height(row)),
                    );
                }
            }
        }
    }
    1
}

unsafe fn families(widget: *mut gtk::GtkWidget) -> Vec<String> {
    unsafe {
        let mut count = 0;
        let mut families = ptr::null_mut();
        pango::pango_context_list_families(
            gtk::gtk_widget_get_pango_context(widget),
            &mut families,
            &mut count,
        );
        let mut names = Vec::new();
        for index in 0..count as usize {
            let family = *families.add(index);
            let name = CStr::from_ptr(pango::pango_font_family_get_name(family)).to_string_lossy();
            if !name.starts_with('.') && !name.is_empty() && !name.chars().any(char::is_control) {
                names.push(name.into_owned());
            }
        }
        glib_sys::g_free(families.cast());
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup();
        names
    }
}

unsafe fn choice_row(body: *mut gtk::GtkWidget, name: &str, y: i32) -> *mut gtk::GtkWidget {
    unsafe {
        put(body, text(name), 24, y, 124, 20);
        let row = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 12);
        put(body, row, 148, y, -1, 20);
        row
    }
}

unsafe fn set_selected(row: *mut gtk::GtkWidget, selected: usize) {
    unsafe {
        let mut child = gtk::gtk_widget_get_first_child(row);
        let mut index = 0;
        while !child.is_null() {
            mark_choice(child, index == selected);
            child = gtk::gtk_widget_get_next_sibling(child);
            index += 1;
        }
    }
}

unsafe fn mark_choice(widget: *mut gtk::GtkWidget, selected: bool) {
    unsafe {
        css(widget, c"choice");
        if selected {
            css(widget, c"selected");
        } else {
            gtk::gtk_widget_remove_css_class(widget, c"selected".as_ptr());
        }
        gtk::gtk_accessible_update_state(
            widget.cast(),
            gtk::GTK_ACCESSIBLE_STATE_PRESSED,
            i32::from(selected),
            -1_i32,
        );
    }
}

fn c_string(value: &str) -> CString {
    CString::new(value.replace('\0', "")).unwrap_or_default()
}

unsafe fn button(value: &str) -> *mut gtk::GtkWidget {
    unsafe {
        let widget = gtk::gtk_button_new_with_label(c_string(value).as_ptr());
        gtk::gtk_widget_set_focus_on_click(widget, 0);
        css(widget, c"quiet-button");
        widget
    }
}

unsafe fn text(value: &str) -> *mut gtk::GtkWidget {
    unsafe {
        let widget = gtk::gtk_label_new(c_string(value).as_ptr());
        gtk::gtk_label_set_xalign(widget.cast(), 0.0);
        widget
    }
}

unsafe fn put(
    body: *mut gtk::GtkWidget,
    child: *mut gtk::GtkWidget,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) {
    unsafe {
        gtk::gtk_widget_set_size_request(child, width, height);
        gtk::gtk_fixed_put(body.cast(), child, f64::from(x), f64::from(y));
    }
}

unsafe fn clicked(widget: *mut gtk::GtkWidget, callback: impl Fn() + 'static) {
    use std::rc::Rc;
    type Callback = Rc<dyn Fn()>;
    unsafe extern "C" fn click(_: *mut gtk::GtkButton, data: *mut c_void) {
        let callback = unsafe { (&*data.cast::<Callback>()).clone() };
        callback();
    }
    unsafe extern "C" fn drop_callback(data: *mut c_void, _: *mut gobject_sys::GClosure) {
        unsafe { drop(Box::from_raw(data.cast::<Callback>())) }
    }
    let callback: Callback = Rc::new(callback);
    unsafe {
        gobject_sys::g_signal_connect_data(
            widget.cast(),
            c"clicked".as_ptr(),
            Some(std::mem::transmute::<*const (), unsafe extern "C" fn()>(
                click as *const (),
            )),
            Box::into_raw(Box::new(callback)).cast(),
            Some(drop_callback),
            0,
        );
    }
}
