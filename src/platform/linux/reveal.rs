use std::{cell::Cell, ffi::CStr, mem, ptr, sync::OnceLock};

use gdk4_sys as gdk;
use gtk4_sys as gtk;

use super::{Shell, client::ClientArea};

pub(super) const DURATION: f64 = 0.6;
const RIM: f64 = 2.0;
const CORNER: f64 = 16.0;

/// Holds the scene and, while the theme changes, the picture of the old one.
#[repr(C)]
struct Stage {
    parent: gtk::GtkWidget,
    shell: Cell<*const Shell>,
    flip: Cell<bool>,
}

pub(super) unsafe fn stage(scene: *mut gtk::GtkWidget) -> *mut gtk::GtkWidget {
    static TYPE: OnceLock<usize> = OnceLock::new();
    unsafe {
        let kind = *TYPE.get_or_init(|| {
            gobject_sys::g_type_register_static_simple(
                gtk::gtk_widget_get_type(),
                c"GriffoStage".as_ptr(),
                mem::size_of::<gtk::GtkWidgetClass>() as u32,
                Some(stage_class),
                mem::size_of::<Stage>() as u32,
                None,
                0,
            )
        });
        let stage = gobject_sys::g_object_new(kind, ptr::null()).cast();
        gtk::gtk_widget_set_parent(scene, stage);
        stage
    }
}

pub(super) unsafe fn connect(stage: *mut gtk::GtkWidget, shell: *const Shell) {
    unsafe { (*stage.cast::<Stage>()).shell.set(shell) }
}

unsafe extern "C" fn stage_class(class: *mut std::ffi::c_void, _: *mut std::ffi::c_void) {
    unsafe {
        let class = class.cast::<gtk::GtkWidgetClass>();
        (*class).snapshot = Some(snapshot);
        (*class.cast::<gobject_sys::GObjectClass>()).dispose = Some(dispose);
        gtk::gtk_widget_class_set_layout_manager_type(class, gtk::gtk_bin_layout_get_type());
    }
}

unsafe extern "C" fn dispose(object: *mut gobject_sys::GObject) {
    unsafe {
        let scene = gtk::gtk_widget_get_first_child(object.cast());
        if !scene.is_null() {
            gtk::gtk_widget_unparent(scene);
        }
        let parent = gobject_sys::g_type_class_peek(gtk::gtk_widget_get_type())
            .cast::<gobject_sys::GObjectClass>();
        if let Some(dispose) = (*parent).dispose {
            dispose(object);
        }
    }
}

unsafe extern "C" fn snapshot(stage: *mut gtk::GtkWidget, snapshot: *mut gtk::GtkSnapshot) {
    unsafe {
        let scene = gtk::gtk_widget_get_first_child(stage);
        let draw = || gtk::gtk_widget_snapshot_child(stage, scene, snapshot);
        let shell = (*stage.cast::<Stage>()).shell.get().as_ref();
        let reveal = shell.map(|shell| shell.reveal.borrow());
        match reveal.as_ref().and_then(|reveal| reveal.as_ref()) {
            Some(frame) if shell.unwrap().client_area() == Some(frame.area) => {
                draw_pieces(
                    snapshot,
                    frame.node,
                    frame.area,
                    frame.center,
                    frame.radius,
                    draw,
                );
            }
            _ => draw(),
        }
        drop(reveal);
        if let Some(shell) = shell {
            redraw_all(stage, shell, snapshot);
        }
    }
}

/// GTK's software renderer and its first OpenGL one leave a see-through line where a partial
/// redraw ends between two device pixels. An invisible node that differs each time makes them
/// redraw the window.
unsafe fn redraw_all(stage: *mut gtk::GtkWidget, shell: &Shell, snapshot: *mut gtk::GtkSnapshot) {
    unsafe {
        let Some(area) = shell.client_area().filter(|area| area.scale.fract() != 0.0) else {
            return;
        };
        let renderer = gtk::gtk_native_get_renderer(shell.window.cast());
        if renderer.is_null()
            || ![c"GskCairoRenderer", c"GskGLRenderer"].contains(&CStr::from_ptr(
                gobject_sys::g_type_name_from_instance(renderer.cast()),
            ))
        {
            return;
        }
        let flip = &(*stage.cast::<Stage>()).flip;
        flip.set(!flip.get());
        let clear = gdk::GdkRGBA {
            red: if flip.get() { 1.0 } else { 0.0 },
            green: 0.0,
            blue: 0.0,
            alpha: 0.0,
        };
        let mut bounds = mem::zeroed::<gsk4_sys::GskRoundedRect>().bounds;
        bounds.size.width = area.outer().0 as f32;
        bounds.size.height = area.outer().1 as f32;
        let node = gsk4_sys::gsk_color_node_new(&clear, &bounds).cast();
        gtk::gtk_snapshot_append_node(snapshot, node);
        gsk4_sys::gsk_render_node_unref(node);
    }
}

/// Draws the window in pieces, so that a piece the circle hasn't reached or has passed is drawn
/// as it is without a reveal. Composing the two scenes softens the window's round corners.
unsafe fn draw_pieces(
    snapshot: *mut gtk::GtkSnapshot,
    old: *mut gsk4_sys::GskRenderNode,
    area: ClientArea,
    (x, y): (f64, f64),
    radius: f64,
    draw_new: impl Fn(),
) {
    for [left, top, right, bottom] in pieces(area) {
        let near = (left - x).max(x - right).max(0.0);
        let near = near.hypot((top - y).max(y - bottom).max(0.0));
        let far = (x - left).max(right - x).hypot((y - top).max(bottom - y));
        let pixel = 1.0 / area.scale;
        unsafe {
            let mut piece = mem::zeroed::<gsk4_sys::GskRoundedRect>().bounds;
            piece.origin.x = left as f32;
            piece.origin.y = top as f32;
            piece.size.width = (right - left) as f32;
            piece.size.height = (bottom - top) as f32;
            gtk::gtk_snapshot_push_clip(snapshot, &piece);
            if near > radius + pixel {
                gtk::gtk_snapshot_append_node(snapshot, old);
            } else if far < radius - pixel {
                draw_new();
            } else {
                compose(snapshot, old, (x, y), radius, &draw_new);
            }
            gtk::gtk_snapshot_pop(snapshot);
        }
    }
}

/// The four corners and what lies between them, as left, top, right and bottom. They meet on
/// whole device pixels.
fn pieces(area: ClientArea) -> [[f64; 4]; 7] {
    let corner = (CORNER * area.scale).ceil();
    let (width, height) = (f64::from(area.pixel_width), f64::from(area.pixel_height));
    let (right, bottom) = (width - corner, height - corner);
    [
        [0.0, 0.0, corner, corner],
        [corner, 0.0, right, corner],
        [right, 0.0, width, corner],
        [0.0, corner, width, bottom],
        [0.0, bottom, corner, height],
        [corner, bottom, right, height],
        [right, bottom, width, height],
    ]
    .map(|piece| piece.map(|edge| edge / area.scale))
}

/// Clips the new scene to the circle and cuts the old one out just inside its rim. No soft
/// edge of the window then mixes the two, and the rim itself keeps an opaque backing.
unsafe fn compose(
    snapshot: *mut gtk::GtkSnapshot,
    old: *mut gsk4_sys::GskRenderNode,
    (x, y): (f64, f64),
    radius: f64,
    draw_new: impl FnOnce(),
) {
    unsafe {
        let circle = |radius: f64| {
            let mut circle: gsk4_sys::GskRoundedRect = mem::zeroed();
            circle.bounds.origin.x = (x - radius) as f32;
            circle.bounds.origin.y = (y - radius) as f32;
            circle.bounds.size.width = (radius * 2.0) as f32;
            circle.bounds.size.height = (radius * 2.0) as f32;
            for corner in &mut circle.corner {
                corner.width = radius as f32;
                corner.height = radius as f32;
            }
            circle
        };
        let hole = circle((radius - RIM).max(0.0));
        if radius > RIM {
            gtk::gtk_snapshot_push_mask(snapshot, gsk4_sys::GSK_MASK_MODE_INVERTED_ALPHA);
            gtk::gtk_snapshot_push_rounded_clip(snapshot, &hole);
            let black = gdk::GdkRGBA {
                red: 0.0,
                green: 0.0,
                blue: 0.0,
                alpha: 1.0,
            };
            gtk::gtk_snapshot_append_color(snapshot, &black, &hole.bounds);
            gtk::gtk_snapshot_pop(snapshot);
            gtk::gtk_snapshot_pop(snapshot);
        }
        gtk::gtk_snapshot_append_node(snapshot, old);
        if radius > RIM {
            gtk::gtk_snapshot_pop(snapshot);
        }
        if radius <= 0.0 {
            return;
        }
        gtk::gtk_snapshot_push_rounded_clip(snapshot, &circle(radius));
        draw_new();
        // GTK's first OpenGL renderer keeps the picture of an unchanged scene, cut to an older
        // circle, and leaves a gap. An invisible node makes the scene new in each frame.
        let clear: gdk::GdkRGBA = mem::zeroed();
        let node = gsk4_sys::gsk_color_node_new(&clear, &circle(1.0).bounds).cast();
        gtk::gtk_snapshot_append_node(snapshot, node);
        gsk4_sys::gsk_render_node_unref(node);
        gtk::gtk_snapshot_pop(snapshot);
    }
}

pub(super) fn progress(elapsed: f64) -> f64 {
    let t = (elapsed / DURATION).clamp(0.0, 1.0);
    let mut lower = 0.0;
    let mut upper = 1.0;
    for _ in 0..18 {
        let m = (lower + upper) * 0.5;
        let u = 1.0 - m;
        if 3.0 * u * u * m * 0.76 + 3.0 * u * m * m * 0.24 + m * m * m < t {
            lower = m;
        } else {
            upper = m;
        }
    }
    let m = (lower + upper) * 0.5;
    m * m * (3.0 - 2.0 * m)
}

#[cfg(test)]
mod tests {
    use cairo_sys as cairo;

    use super::*;

    #[test]
    fn the_pieces_cover_every_pixel_once() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let area = ClientArea::new(681, 927, scale).unwrap();
            let size = (area.pixel_width as usize, area.pixel_height as usize);
            let mut drawn = vec![0; size.0 * size.1];
            for piece in pieces(area) {
                let [left, top, right, bottom] = piece.map(|edge| {
                    let pixel = edge * scale;
                    assert!((pixel - pixel.round()).abs() < 1e-6, "{scale}x {piece:?}");
                    pixel.round() as usize
                });
                for y in top..bottom {
                    for x in left..right {
                        drawn[y * size.0 + x] += 1;
                    }
                }
            }
            assert!(drawn.iter().all(|&times| times == 1), "{scale}x");
        }
    }

    #[test]
    fn does_not_reveal_outside_the_circle_at_any_backing_scale() {
        // Without a display this still registers the render node types.
        unsafe { gtk::gtk_init_check() };
        let (width, height, cx, cy, r) = (681, 927, 28.0, 23.0, 205.0);
        for scale in [1.0_f64, 1.25, 2.0] {
            let area = ClientArea::new(width, height, scale).unwrap();
            let (w, h) = (area.pixel_width, area.pixel_height);
            for (old, new) in [(0.0, 1.0), (1.0, 0.0)] {
                unsafe {
                    let mut bounds = mem::zeroed::<gsk4_sys::GskRoundedRect>().bounds;
                    bounds.size.width = area.outer().0 as f32;
                    bounds.size.height = area.outer().1 as f32;
                    let fill = |v| {
                        let color = gdk::GdkRGBA {
                            red: v,
                            green: v,
                            blue: v,
                            alpha: 1.0,
                        };
                        gsk4_sys::gsk_color_node_new(&color, &bounds).cast()
                    };
                    let (old_node, new_node) = (fill(old as f32), fill(new as f32));
                    let snapshot = gtk::gtk_snapshot_new();
                    compose(snapshot, old_node, (cx, cy), r, || {
                        gtk::gtk_snapshot_append_node(snapshot, new_node)
                    });
                    let node = gtk::gtk_snapshot_free_to_node(snapshot);
                    let surface = cairo::cairo_image_surface_create(cairo::FORMAT_RGB24, w, h);
                    let cr = cairo::cairo_create(surface);
                    cairo::cairo_scale(cr, scale, scale);
                    gsk4_sys::gsk_render_node_draw(node, cr);
                    for node in [node, old_node, new_node] {
                        gsk4_sys::gsk_render_node_unref(node);
                    }
                    cairo::cairo_destroy(cr);
                    cairo::cairo_surface_flush(surface);
                    let stride = cairo::cairo_image_surface_get_stride(surface) as usize;
                    let data = std::slice::from_raw_parts(
                        cairo::cairo_image_surface_get_data(surface),
                        stride * h as usize,
                    );
                    let pixel = |x: i32, y: i32| {
                        let start = y as usize * stride + x as usize * 4;
                        u32::from_ne_bytes(data[start..start + 4].try_into().unwrap()) & 0xffffff
                    };
                    let expected = |v| if v == 0.0 { 0 } else { 0xffffff };
                    let check = |x, y| {
                        let dx = (f64::from(x) + 0.5 - cx * scale).abs();
                        let dy = (f64::from(y) + 0.5 - cy * scale).abs();
                        if (dx - 0.5).max(0.0).hypot((dy - 0.5).max(0.0)) > r * scale {
                            assert_eq!(pixel(x, y), expected(old), "{scale}x ({x}, {y})");
                        }
                    };
                    for x in 0..w {
                        check(x, 0);
                        check(x, h - 1);
                    }
                    for y in 0..h {
                        check(0, y);
                        check(w - 1, y);
                    }
                    assert_eq!(
                        pixel((cx * scale) as i32, (cy * scale) as i32),
                        expected(new)
                    );
                    cairo::cairo_surface_destroy(surface);
                }
            }
        }
    }

    #[test]
    fn soft_pixels_inside_the_circle_show_only_the_new_theme() {
        unsafe { gtk::gtk_init_check() };
        unsafe {
            let mut bounds = mem::zeroed::<gsk4_sys::GskRoundedRect>().bounds;
            bounds.size.width = 100.0;
            bounds.size.height = 100.0;
            let fill = |red, blue| {
                let color = gdk::GdkRGBA {
                    red,
                    green: 0.0,
                    blue,
                    alpha: 0.5,
                };
                gsk4_sys::gsk_color_node_new(&color, &bounds).cast()
            };
            let (old, new) = (fill(1.0, 0.0), fill(0.0, 1.0));
            let snapshot = gtk::gtk_snapshot_new();
            compose(snapshot, old, (50.0, 50.0), 40.0, || {
                gtk::gtk_snapshot_append_node(snapshot, new)
            });
            let node = gtk::gtk_snapshot_free_to_node(snapshot);
            let surface = cairo::cairo_image_surface_create(cairo::FORMAT_A_RGB32, 100, 100);
            let cr = cairo::cairo_create(surface);
            gsk4_sys::gsk_render_node_draw(node, cr);
            for node in [node, old, new] {
                gsk4_sys::gsk_render_node_unref(node);
            }
            cairo::cairo_destroy(cr);
            cairo::cairo_surface_flush(surface);
            let stride = cairo::cairo_image_surface_get_stride(surface) as usize;
            let data = std::slice::from_raw_parts(
                cairo::cairo_image_surface_get_data(surface),
                stride * 100,
            );
            let pixel = |x: usize, y: usize| {
                let start = y * stride + x * 4;
                let [_, red, _, blue] =
                    u32::from_ne_bytes(data[start..start + 4].try_into().unwrap()).to_be_bytes();
                (red > 0, blue > 0)
            };
            assert_eq!(pixel(50, 50), (false, true));
            assert_eq!(pixel(20, 50), (false, true));
            assert_eq!(pixel(2, 2), (true, false));
            cairo::cairo_surface_destroy(surface);
        }
    }
}
