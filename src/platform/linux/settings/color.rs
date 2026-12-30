use std::{
    cell::Cell,
    ffi::{CStr, c_void},
};

use cairo_sys as cairo;
use gtk4_sys as gtk;

use crate::{
    colors::{ACCENTS, Choice, Pick, Rgb, SELECTS, by_theme, ink},
    document::Theme,
};

use super::{Extra, Panel, c_string, clicked, connect, css, label, put, text};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Accent,
    Select,
}

impl Kind {
    fn presets(self) -> &'static [(Rgb, Rgb); 6] {
        match self {
            Self::Accent => &ACCENTS,
            Self::Select => &SELECTS,
        }
    }
}

fn pick(panel: &Panel, kind: Kind) -> Pick {
    let prefs = panel.shell().prefs.borrow();
    match kind {
        Kind::Accent => prefs.accent,
        Kind::Select => prefs.select,
    }
}

fn theme(panel: &Panel) -> Theme {
    if panel.shell().dark.get() {
        Theme::Dark
    } else {
        Theme::Light
    }
}

unsafe fn change(panel: &Panel, kind: Kind, value: Pick) {
    let shell = panel.shell();
    let mut prefs = shell.prefs.borrow().clone();
    match kind {
        Kind::Accent => prefs.accent = value,
        Kind::Select => prefs.select = value,
    }
    if prefs != *shell.prefs.borrow() {
        unsafe { shell.set_prefs(prefs, false) };
    }
}

pub(super) unsafe fn row(panel: &Panel, body: *mut gtk::GtkWidget, kind: Kind, y: i32, open: bool) {
    let data = std::ptr::from_ref(panel);
    unsafe {
        put(
            body,
            text(if kind == Kind::Accent {
                "Accent color"
            } else {
                "Select color"
            }),
            24,
            y,
            124,
            20,
        );
        let swatches = gtk::gtk_fixed_new();
        put(body, swatches, 148, y - 2, 228, 24);
        for index in 0..7 {
            let swatch = gtk::gtk_button_new();
            css(swatch, c"quiet-button");
            let title = match (kind, index) {
                (_, 6) => c"Custom color",
                (Kind::Accent, 0) => c"Default monochrome",
                (Kind::Select, 0) => c"Gray",
                (Kind::Accent, 1) => c"Red",
                (Kind::Select, 1) => c"Yellow",
                (_, 2) => c"Orange",
                (_, 3) => c"Green",
                (_, 4) => c"Blue",
                (Kind::Accent, _) => c"Violet",
                (Kind::Select, _) => c"Pink",
            };
            label(swatch, title);
            let surface = gtk::gtk_drawing_area_new();
            gtk::gtk_widget_set_size_request(surface, 24, 24);
            let value = Box::into_raw(Box::new(Swatch {
                panel: data,
                kind,
                index,
            }));
            gtk::gtk_drawing_area_set_draw_func(
                surface.cast(),
                Some(draw_swatch),
                value.cast(),
                Some(drop_swatch),
            );
            gtk::gtk_button_set_child(swatch.cast(), surface);
            put(swatches, swatch, index as i32 * 32, 0, 24, 24);
            clicked(swatch, move || {
                let panel = &*data;
                if index < 6 {
                    let mut value = pick(panel, kind);
                    value.choice = Choice::Preset(index);
                    change(panel, kind, value);
                    panel.extra.set(None);
                } else {
                    let mut value = pick(panel, kind);
                    if value.custom.is_some() {
                        value.choice = Choice::Custom;
                        change(panel, kind, value);
                    }
                    panel
                        .extra
                        .set(if open { None } else { Some(Extra::Color(kind)) });
                }
                panel.render();
            });
        }

        let entry = gtk::gtk_entry_new();
        css(entry, c"font-field");
        label(
            entry,
            if kind == Kind::Accent {
                c"Accent hex color"
            } else {
                c"Select hex color"
            },
        );
        gtk::gtk_editable_set_width_chars(entry.cast(), 7);
        gtk::gtk_editable_set_max_width_chars(entry.cast(), 7);
        gtk::gtk_entry_set_max_length(entry.cast(), 7);
        gtk::gtk_editable_set_text(
            entry.cast(),
            c_string(
                &pick(panel, kind)
                    .typed(kind.presets(), theme(panel))
                    .to_string(),
            )
            .as_ptr(),
        );
        put(body, entry, 392, y, 76, 22);
        let error = text("Not a hex color");
        css(error, c"secondary");
        css(error, c"hex-error");
        gtk::gtk_widget_set_visible(error, 0);
        put(body, error, 384, y + 22, 104, 15);
        let edit = Box::into_raw(Box::new(Edit {
            panel: data,
            kind,
            swatches,
            error,
            timer: Cell::new(0),
            updating: Cell::new(false),
        }));
        gobject_sys::g_object_set_data_full(
            entry.cast(),
            c"color-edit".as_ptr(),
            edit.cast(),
            Some(drop_edit),
        );
        connect!(entry, c"changed", edited, edit);
        connect!(entry, c"activate", commit, edit);
        let focus = gtk::gtk_event_controller_focus_new();
        connect!(focus, c"leave", finished, entry);
        gtk::gtk_widget_add_controller(entry, focus.cast());

        if open {
            let canvas = gtk::gtk_drawing_area_new();
            let fields = Box::into_raw(Box::new(Field {
                panel: data,
                kind,
                entry,
                swatches,
                canvas,
            }));
            gtk::gtk_drawing_area_set_draw_func(
                canvas.cast(),
                Some(draw_field),
                fields.cast(),
                Some(drop_field),
            );
            let drag = gtk::gtk_gesture_drag_new();
            connect!(drag, c"drag-begin", drag_begin, fields);
            connect!(drag, c"drag-update", drag_update, fields);
            connect!(drag, c"drag-end", drag_end, fields);
            gtk::gtk_widget_add_controller(canvas, drag.cast());
            put(body, canvas, 152, y + 34, 316, 80);
        }
    }
}

struct Swatch {
    panel: *const Panel,
    kind: Kind,
    index: usize,
}

unsafe extern "C" fn drop_swatch(data: *mut c_void) {
    unsafe { drop(Box::from_raw(data.cast::<Swatch>())) }
}

unsafe fn rgb(cr: *mut cairo::cairo_t, rgb: Rgb) {
    unsafe {
        cairo::cairo_set_source_rgb(
            cr,
            f64::from(rgb.0) / 255.0,
            f64::from(rgb.1) / 255.0,
            f64::from(rgb.2) / 255.0,
        )
    }
}

unsafe extern "C" fn draw_swatch(
    _: *mut gtk::GtkDrawingArea,
    cr: *mut cairo::cairo_t,
    _: i32,
    _: i32,
    data: *mut c_void,
) {
    unsafe {
        let swatch = &*data.cast::<Swatch>();
        let panel = &*swatch.panel;
        let theme = theme(panel);
        let pick = pick(panel, swatch.kind);
        let selected = match pick.choice {
            Choice::Preset(index) => index == swatch.index,
            Choice::Custom => swatch.index == 6,
        };
        let color = if swatch.index < 6 {
            Some(by_theme(swatch.kind.presets()[swatch.index], theme))
        } else {
            pick.custom
        };
        let circle = |radius| cairo::cairo_arc(cr, 12.0, 12.0, radius, 0.0, std::f64::consts::TAU);
        if selected {
            rgb(cr, ink(theme));
            circle(11.0);
            cairo::cairo_set_line_width(cr, 2.0);
            cairo::cairo_stroke(cr);
        }
        if let Some(color) = color {
            rgb(cr, color);
            circle(8.0);
            cairo::cairo_fill(cr);
        } else {
            rgb(cr, ink(theme));
            circle(7.5);
            cairo::cairo_set_line_width(cr, 1.0);
            cairo::cairo_stroke(cr);
        }
    }
}

struct Edit {
    panel: *const Panel,
    kind: Kind,
    swatches: *mut gtk::GtkWidget,
    error: *mut gtk::GtkWidget,
    timer: Cell<u32>,
    updating: Cell<bool>,
}

impl Edit {
    unsafe fn cancel(&self) {
        let id = self.timer.replace(0);
        if id != 0 {
            unsafe { glib_sys::g_source_remove(id) };
        }
    }

    unsafe fn apply(&self, entry: *mut gtk::GtkEditable, final_input: bool) {
        unsafe {
            let panel = &*self.panel;
            let value = CStr::from_ptr(gtk::gtk_editable_get_text(entry)).to_string_lossy();
            let typed = value.trim();
            if !final_input && typed.trim_start_matches('#').len() != 6 {
                return;
            }
            let mut current = pick(panel, self.kind);
            if typed.is_empty() {
                current.choice = Choice::Preset(0);
            } else if let Some(value) = Rgb::parse(typed) {
                set_hex(&mut current, value, self.kind, theme(panel));
            } else {
                gtk::gtk_widget_set_visible(self.error, i32::from(final_input));
                return;
            }
            gtk::gtk_widget_set_visible(self.error, 0);
            change(panel, self.kind, current);
            queue_swatches(self.swatches);
        }
    }
}

fn set_hex(pick: &mut Pick, value: Rgb, kind: Kind, theme: Theme) {
    if let Some(index) = kind
        .presets()
        .iter()
        .position(|pair| by_theme(*pair, theme) == value)
    {
        pick.choice = Choice::Preset(index);
    } else {
        pick.custom = Some(value);
        pick.choice = Choice::Custom;
    }
}

unsafe fn queue_swatches(swatches: *mut gtk::GtkWidget) {
    unsafe {
        let mut child = gtk::gtk_widget_get_first_child(swatches);
        while !child.is_null() {
            gtk::gtk_widget_queue_draw(gtk::gtk_button_get_child(child.cast()));
            child = gtk::gtk_widget_get_next_sibling(child);
        }
    }
}

unsafe extern "C" fn drop_edit(data: *mut c_void) {
    unsafe {
        let edit = Box::from_raw(data.cast::<Edit>());
        edit.cancel();
    }
}

unsafe extern "C" fn edited(entry: *mut gtk::GtkEditable, data: *mut c_void) {
    unsafe {
        let edit = &*data.cast::<Edit>();
        if edit.updating.get() {
            return;
        }
        edit.cancel();
        gtk::gtk_widget_set_visible(edit.error, 0);
        edit.apply(entry, false);
        edit.timer
            .set(glib_sys::g_timeout_add(500, Some(settled), entry.cast()));
    }
}

unsafe extern "C" fn settled(entry: *mut c_void) -> i32 {
    unsafe {
        let edit =
            &*gobject_sys::g_object_get_data(entry.cast(), c"color-edit".as_ptr()).cast::<Edit>();
        edit.timer.set(0);
        let value = CStr::from_ptr(gtk::gtk_editable_get_text(entry.cast())).to_bytes();
        if !value.is_empty() {
            edit.apply(entry.cast(), true);
        }
        0
    }
}

unsafe extern "C" fn commit(entry: *mut gtk::GtkEditable, data: *mut c_void) {
    unsafe {
        let edit = &*data.cast::<Edit>();
        edit.cancel();
        edit.apply(entry, true);
    }
}

unsafe extern "C" fn finished(_: *mut gtk::GtkEventControllerFocus, data: *mut c_void) {
    unsafe {
        let edit =
            gobject_sys::g_object_get_data(data.cast(), c"color-edit".as_ptr()).cast::<Edit>();
        let Some(edit) = edit.as_ref() else {
            return;
        };
        edit.cancel();
        let panel = &*edit.panel;
        let pick = pick(panel, edit.kind);
        gtk::gtk_editable_set_text(
            data.cast(),
            c_string(&pick.typed(edit.kind.presets(), theme(panel)).to_string()).as_ptr(),
        );
        edit.cancel();
    }
}

struct Field {
    panel: *const Panel,
    kind: Kind,
    entry: *mut gtk::GtkWidget,
    swatches: *mut gtk::GtkWidget,
    canvas: *mut gtk::GtkWidget,
}

unsafe extern "C" fn drop_field(data: *mut c_void) {
    unsafe { drop(Box::from_raw(data.cast::<Field>())) }
}

const HUES: [Rgb; 7] = [
    Rgb(255, 0, 0),
    Rgb(255, 255, 0),
    Rgb(0, 255, 0),
    Rgb(0, 255, 255),
    Rgb(0, 0, 255),
    Rgb(255, 0, 255),
    Rgb(255, 0, 0),
];

fn tone(x: f64, y: f64) -> Rgb {
    let hue = x.clamp(0.0, 1.0) * 6.0;
    let start = (hue.floor() as usize).min(5);
    let color = HUES[start].mix(HUES[start + 1], hue - start as f64);
    if y < 0.5 {
        color.mix(Rgb(255, 255, 255), 1.0 - y * 2.0)
    } else {
        color.mix(Rgb(0, 0, 0), (y - 0.5) * 2.0)
    }
}

unsafe extern "C" fn draw_field(
    _: *mut gtk::GtkDrawingArea,
    cr: *mut cairo::cairo_t,
    width: i32,
    height: i32,
    data: *mut c_void,
) {
    unsafe {
        let field = &*data.cast::<Field>();
        let w = f64::from(width);
        let h = f64::from(height);
        let hue = cairo::cairo_pattern_create_linear(0.0, 0.0, w, 0.0);
        for (index, Rgb(r, g, b)) in HUES.into_iter().enumerate() {
            cairo::cairo_pattern_add_color_stop_rgb(
                hue,
                index as f64 / 6.0,
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
            );
        }
        cairo::cairo_set_source(cr, hue);
        cairo::cairo_paint(cr);
        cairo::cairo_pattern_destroy(hue);
        let tone = cairo::cairo_pattern_create_linear(0.0, 0.0, 0.0, h);
        cairo::cairo_pattern_add_color_stop_rgba(tone, 0.0, 1.0, 1.0, 1.0, 1.0);
        cairo::cairo_pattern_add_color_stop_rgba(tone, 0.5, 1.0, 1.0, 1.0, 0.0);
        cairo::cairo_pattern_add_color_stop_rgba(tone, 0.5, 0.0, 0.0, 0.0, 0.0);
        cairo::cairo_pattern_add_color_stop_rgba(tone, 1.0, 0.0, 0.0, 0.0, 1.0);
        cairo::cairo_set_source(cr, tone);
        cairo::cairo_paint(cr);
        cairo::cairo_pattern_destroy(tone);
        let panel = &*field.panel;
        let value = pick(panel, field.kind).typed(field.kind.presets(), theme(panel));
        let (x, y) = position(value);
        cairo::cairo_arc(
            cr,
            8.0 + x * (w - 16.0),
            8.0 + y * (h - 16.0),
            7.0,
            0.0,
            std::f64::consts::TAU,
        );
        cairo::cairo_set_source_rgb(cr, 0.0, 0.0, 0.0);
        cairo::cairo_set_line_width(cr, 2.0);
        cairo::cairo_stroke_preserve(cr);
        cairo::cairo_set_source_rgb(cr, 1.0, 1.0, 1.0);
        cairo::cairo_set_line_width(cr, 1.0);
        cairo::cairo_stroke(cr);
    }
}

fn position(Rgb(r, g, b): Rgb) -> (f64, f64) {
    let (r, g, b) = (
        f64::from(r) / 255.0,
        f64::from(g) / 255.0,
        f64::from(b) / 255.0,
    );
    let high = r.max(g).max(b);
    let low = r.min(g).min(b);
    let chroma = high - low;
    let hue = if chroma == 0.0 {
        0.0
    } else if r == high {
        ((g - b) / chroma).rem_euclid(6.0)
    } else if g == high {
        (b - r) / chroma + 2.0
    } else {
        (r - g) / chroma + 4.0
    };
    (hue / 6.0, 1.0 - (high + low) / 2.0)
}

unsafe fn drag_to(field: &Field, x: f64, y: f64) {
    unsafe {
        let panel = &*field.panel;
        let width = f64::from(gtk::gtk_widget_get_width(field.canvas)).max(1.0);
        let height = f64::from(gtk::gtk_widget_get_height(field.canvas)).max(1.0);
        let rgb = tone(x / width, (y / height).clamp(0.0, 1.0));
        let mut value = pick(panel, field.kind);
        set_hex(&mut value, rgb, field.kind, theme(panel));
        let shell = panel.shell();
        match field.kind {
            Kind::Accent => shell.prefs.borrow_mut().accent = value,
            Kind::Select => shell.prefs.borrow_mut().select = value,
        }
        let edit = &*gobject_sys::g_object_get_data(field.entry.cast(), c"color-edit".as_ptr())
            .cast::<Edit>();
        edit.cancel();
        edit.updating.set(true);
        gtk::gtk_editable_set_text(field.entry.cast(), c_string(&rgb.to_string()).as_ptr());
        edit.updating.set(false);
        gtk::gtk_widget_set_visible(edit.error, 0);
        gtk::gtk_widget_queue_draw(field.canvas);
        queue_swatches(field.swatches);
    }
}

unsafe extern "C" fn drag_end(_: *mut gtk::GtkGestureDrag, _: f64, _: f64, data: *mut c_void) {
    let field = unsafe { &*data.cast::<Field>() };
    let shell = unsafe { &*field.panel }.shell();
    if let Err(error) = shell.prefs.borrow().save() {
        eprintln!("Griffo could not save Preferences: {error}");
    }
}

unsafe extern "C" fn drag_begin(_: *mut gtk::GtkGestureDrag, x: f64, y: f64, data: *mut c_void) {
    unsafe { drag_to(&*data.cast::<Field>(), x, y) }
}

unsafe extern "C" fn drag_update(
    gesture: *mut gtk::GtkGestureDrag,
    dx: f64,
    dy: f64,
    data: *mut c_void,
) {
    unsafe {
        let (mut x, mut y) = (0.0, 0.0);
        if gtk::gtk_gesture_drag_get_start_point(gesture, &mut x, &mut y) != 0 {
            drag_to(&*data.cast::<Field>(), x + dx, y + dy);
        }
    }
}
