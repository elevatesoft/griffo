use std::{f64::consts::TAU, ffi::c_void, ptr};

use cairo_sys as cairo;
use gdk4_sys as gdk;
use gtk4_sys as gtk;

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Sidebar,
    Moon,
    Sun,
    Close,
    Minimize,
    Maximize,
    PlasmaClose,
    PlasmaMinimize,
    PlasmaMaximize,
    Chevron,
    Less,
    More,
    Trash,
}

const ICONS: [Icon; 13] = [
    Icon::Sidebar,
    Icon::Moon,
    Icon::Sun,
    Icon::Close,
    Icon::Minimize,
    Icon::Maximize,
    Icon::PlasmaClose,
    Icon::PlasmaMinimize,
    Icon::PlasmaMaximize,
    Icon::Chevron,
    Icon::Less,
    Icon::More,
    Icon::Trash,
];

pub(super) unsafe fn new(icon: Icon, width: i32, height: i32) -> *mut gtk::GtkWidget {
    unsafe {
        let area = gtk::gtk_drawing_area_new();
        gtk::gtk_drawing_area_set_content_width(area.cast(), width);
        gtk::gtk_drawing_area_set_content_height(area.cast(), height);
        gtk::gtk_widget_set_can_target(area, 0);
        super::css(area, c"glyph");
        set(area, icon);
        area
    }
}

pub(super) unsafe fn set(area: *mut gtk::GtkWidget, icon: Icon) {
    let slot = icon as usize;
    unsafe {
        gtk::gtk_drawing_area_set_draw_func(
            area.cast(),
            Some(draw),
            ptr::without_provenance_mut(slot),
            None,
        )
    }
}

unsafe extern "C" fn draw(
    area: *mut gtk::GtkDrawingArea,
    cr: *mut cairo::cairo_t,
    width: i32,
    height: i32,
    data: *mut c_void,
) {
    unsafe {
        let mut color = std::mem::zeroed::<gdk::GdkRGBA>();
        gtk::gtk_widget_get_color(area.cast(), &mut color);
        gdk::gdk_cairo_set_source_rgba(cr, &color);
        let scale = gtk::gtk_widget_get_native(area.cast());
        let scale = if scale.is_null() {
            1.0
        } else {
            gdk::gdk_surface_get_scale(gtk::gtk_native_get_surface(scale))
        };
        cairo::cairo_translate(cr, f64::from(width) / 2.0, f64::from(height) / 2.0);
        paint(cr, ICONS[data.addr()], scale >= 1.5);
    }
}

unsafe fn line(cr: *mut cairo::cairo_t, points: &[(f64, f64)]) {
    unsafe {
        for (index, &(x, y)) in points.iter().enumerate() {
            if index == 0 {
                cairo::cairo_move_to(cr, x, y);
            } else {
                cairo::cairo_line_to(cr, x, y);
            }
        }
    }
}

unsafe fn paint(cr: *mut cairo::cairo_t, icon: Icon, fine: bool) {
    unsafe {
        let round = |width| {
            cairo::cairo_set_line_width(cr, width);
            cairo::cairo_set_line_cap(cr, cairo::LINE_CAP_ROUND);
            cairo::cairo_set_line_join(cr, cairo::LINE_JOIN_ROUND);
        };
        match icon {
            Icon::Sidebar => {
                let (width, panel) = if fine { (1.4, 6.4) } else { (1.0, 6.0) };
                let (x, y) = (-7.0 + width / 2.0, -6.0 + width / 2.0);
                let (right, bottom, radius) = (-x, -y, 3.3 - width / 2.0);
                cairo::cairo_arc(cr, right - radius, y + radius, radius, -TAU / 4.0, 0.0);
                cairo::cairo_arc(cr, right - radius, bottom - radius, radius, 0.0, TAU / 4.0);
                cairo::cairo_arc(
                    cr,
                    x + radius,
                    bottom - radius,
                    radius,
                    TAU / 4.0,
                    TAU / 2.0,
                );
                cairo::cairo_arc(cr, x + radius, y + radius, radius, TAU / 2.0, TAU * 0.75);
                cairo::cairo_close_path(cr);
                cairo::cairo_set_line_width(cr, width);
                cairo::cairo_stroke_preserve(cr);
                let path = cairo::cairo_copy_path(cr);
                cairo::cairo_new_path(cr);
                cairo::cairo_rectangle(cr, -8.0, -8.0, panel, 16.0);
                cairo::cairo_clip(cr);
                cairo::cairo_append_path(cr, path);
                cairo::cairo_path_destroy(path);
                cairo::cairo_fill(cr);
            }
            Icon::Moon => {
                let (radius, bite) = if fine { (6.2, 3.8) } else { (6.0, 4.0) };
                cairo::cairo_set_fill_rule(cr, cairo::FILL_RULE_EVEN_ODD);
                cairo::cairo_rectangle(cr, -9.0, -9.0, 18.0, 18.0);
                cairo::cairo_new_sub_path(cr);
                cairo::cairo_arc(cr, 4.0, -bite, 5.0, 0.0, TAU);
                cairo::cairo_clip(cr);
                cairo::cairo_arc(cr, 0.0, 0.0, radius, 0.0, TAU);
                cairo::cairo_fill(cr);
            }
            Icon::Sun => {
                cairo::cairo_arc(cr, 0.0, 0.0, if fine { 3.844 } else { 4.0 }, 0.0, TAU);
                cairo::cairo_fill(cr);
                for step in 0..4 {
                    cairo::cairo_save(cr);
                    cairo::cairo_rotate(cr, f64::from(step) * TAU / 4.0);
                    if fine {
                        round(1.4);
                        line(cr, &[(0.0, -7.4), (0.0, -5.8)]);
                    } else {
                        cairo::cairo_set_line_width(cr, 2.0);
                        cairo::cairo_set_line_cap(cr, cairo::LINE_CAP_BUTT);
                        line(cr, &[(0.0, -8.0), (0.0, -5.0)]);
                    }
                    cairo::cairo_stroke(cr);
                    round(1.4);
                    line(cr, &[(5.2, 5.2), (4.1, 4.1)]);
                    cairo::cairo_stroke(cr);
                    cairo::cairo_restore(cr);
                }
            }
            Icon::Close => {
                round(2.0);
                line(cr, &[(-3.0, -3.0), (3.0, 3.0)]);
                line(cr, &[(3.0, -3.0), (-3.0, 3.0)]);
                cairo::cairo_stroke(cr);
            }
            Icon::Minimize => {
                round(2.0);
                line(cr, &[(-3.5, 3.0), (3.5, 3.0)]);
                cairo::cairo_stroke(cr);
            }
            Icon::Maximize => {
                round(1.8);
                cairo::cairo_rectangle(cr, -3.5, -3.5, 7.0, 7.0);
                cairo::cairo_stroke(cr);
            }
            Icon::PlasmaClose => {
                cairo::cairo_set_line_width(cr, 1.25);
                line(cr, &[(-3.9, -3.9), (3.9, 3.9)]);
                line(cr, &[(3.9, -3.9), (-3.9, 3.9)]);
                cairo::cairo_stroke(cr);
            }
            Icon::PlasmaMinimize | Icon::PlasmaMaximize => {
                let up = if matches!(icon, Icon::PlasmaMaximize) {
                    -1.0
                } else {
                    1.0
                };
                cairo::cairo_set_line_width(cr, 1.25);
                line(cr, &[(-4.3, -2.2 * up), (0.0, 2.1 * up), (4.3, -2.2 * up)]);
                cairo::cairo_stroke(cr);
            }
            Icon::Less | Icon::More => {
                cairo::cairo_set_line_width(cr, 1.5);
                line(cr, &[(-4.5, 0.0), (4.5, 0.0)]);
                if matches!(icon, Icon::More) {
                    line(cr, &[(0.0, -4.5), (0.0, 4.5)]);
                }
                cairo::cairo_stroke(cr);
            }
            Icon::Trash => {
                round(1.1);
                line(cr, &[(-4.4, -2.9), (4.4, -2.9)]);
                line(cr, &[(-1.5, -2.9), (-1.5, -4.3), (1.5, -4.3), (1.5, -2.9)]);
                line(cr, &[(-3.4, -2.9), (-2.9, 4.3), (2.9, 4.3), (3.4, -2.9)]);
                line(cr, &[(-1.1, -0.8), (-1.1, 2.3)]);
                line(cr, &[(1.1, -0.8), (1.1, 2.3)]);
                cairo::cairo_stroke(cr);
            }
            Icon::Chevron => {
                round(1.2);
                line(cr, &[(-3.0, -1.5), (0.0, 1.5), (3.0, -1.5)]);
                cairo::cairo_stroke(cr);
            }
        }
    }
}
