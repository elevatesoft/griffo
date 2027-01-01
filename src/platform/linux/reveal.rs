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
/// as it is without a reveal. Only the soft pixels at the window's edge need the old scene cut
/// out, which blurs text at a fractional scale.
///
/// At a fractional scale a piece can end inside a device pixel and let a little of the old scene
/// through there. So the soft pieces come first, then the old scene in the opaque middle, and
/// last the circle there, a pixel wider.
unsafe fn draw_pieces(
    snapshot: *mut gtk::GtkSnapshot,
    old: *mut gsk4_sys::GskRenderNode,
    area: ClientArea,
    center: (f64, f64),
    radius: f64,
    draw_new: impl Fn(),
) {
    let pixel = 1.0 / area.scale;
    let clipped = |piece: [f64; 4], draw: &dyn Fn()| unsafe {
        gtk::gtk_snapshot_push_clip(snapshot, &rect(piece).bounds);
        draw();
        gtk::gtk_snapshot_pop(snapshot);
    };
    let draw_old = || unsafe { gtk::gtk_snapshot_append_node(snapshot, old) };
    let edges = edges(area).into_iter().enumerate();
    let edges = edges.flat_map(|(index, edge)| cut(edge, index > 1, center, radius, pixel));
    for piece in corners(area).into_iter().chain(edges) {
        clipped(piece, &|| match side(piece, center, radius, pixel) {
            Side::Inside => draw_new(),
            Side::Outside => draw_old(),
            Side::Rim => unsafe { compose(snapshot, old, center, radius, &draw_new) },
        });
    }
    let wide = opaque_pieces(area).map(|[left, top, right, bottom]| {
        [left - pixel, top - pixel, right + pixel, bottom + pixel]
    });
    for (piece, wide) in opaque_pieces(area).into_iter().zip(wide) {
        if side(wide, center, radius, pixel) != Side::Inside {
            clipped(piece, &draw_old);
        }
    }
    for wide in wide {
        match side(wide, center, radius, pixel) {
            Side::Inside => clipped(wide, &draw_new),
            Side::Outside => {}
            Side::Rim => clipped(wide, &|| unsafe {
                draw_circle(snapshot, center, radius, &draw_new);
            }),
        }
    }
}

#[derive(PartialEq)]
enum Side {
    Inside,
    Outside,
    Rim,
}

fn side([left, top, right, bottom]: [f64; 4], (x, y): (f64, f64), radius: f64, pixel: f64) -> Side {
    let near = (left - x).max(x - right).max(0.0);
    let near = near.hypot((top - y).max(y - bottom).max(0.0));
    let far = (x - left).max(right - x).hypot((y - top).max(bottom - y));
    if far < radius - pixel {
        Side::Inside
    } else if near > radius + pixel {
        Side::Outside
    } else {
        Side::Rim
    }
}

/// Device pixels in the smallest step that is whole in layout units too, such as 5 at 1.25x. GTK's
/// newer renderers blur a scene that is clipped anywhere else. Scales without a short step get 1.
fn step(scale: f64) -> f64 {
    (1..=8)
        .map(f64::from)
        .find(|step| ((step / scale).round() * scale - step).abs() < 1e-6)
        .unwrap_or(1.0)
}

/// Where the pieces meet along one side of the window, in device pixels: the end of its first soft
/// edge and of its first corner, then the start of its last corner and of its last soft edge.
fn seams(length: i32, scale: f64) -> [f64; 4] {
    let step = step(scale);
    let near = |distance: f64| (distance / step).ceil() * step;
    let far = |distance: f64| ((f64::from(length) - distance) / step).floor() * step;
    let corner = (CORNER * scale).ceil();
    [near(2.0), near(corner), far(corner), far(2.0)]
}

/// The window without its round corners and at least its last two device pixels on each side, as
/// left, top, right and bottom.
fn opaque_pieces(area: ClientArea) -> [[f64; 4]; 3] {
    let [left, first, last, right] = seams(area.pixel_width, area.scale);
    let [top, upper, lower, bottom] = seams(area.pixel_height, area.scale);
    [
        [first, top, last, upper],
        [left, upper, right, lower],
        [first, lower, last, bottom],
    ]
    .map(|piece| piece.map(|edge| edge / area.scale))
}

/// The round corners. They reach past the window, as cutting a soft edge where it ends would
/// soften it twice.
fn corners(area: ClientArea) -> [[f64; 4]; 4] {
    let [_, first, last, _] = seams(area.pixel_width, area.scale);
    let [_, upper, lower, _] = seams(area.pixel_height, area.scale);
    let (width, height) = (f64::from(area.pixel_width), f64::from(area.pixel_height));
    [
        [-2.0, -2.0, first, upper],
        [last, -2.0, width + 2.0, upper],
        [-2.0, lower, first, height + 2.0],
        [last, lower, width + 2.0, height + 2.0],
    ]
    .map(|piece| piece.map(|edge| edge / area.scale))
}

/// The window's top, bottom, left and right edges between the corners. They reach a device pixel
/// under the pieces beside them.
fn edges(area: ClientArea) -> [[f64; 4]; 4] {
    let [left, first, last, right] = seams(area.pixel_width, area.scale);
    let [top, upper, lower, bottom] = seams(area.pixel_height, area.scale);
    let (width, height) = (f64::from(area.pixel_width), f64::from(area.pixel_height));
    [
        [first - 1.0, -2.0, last + 1.0, top + 1.0],
        [first - 1.0, bottom - 1.0, last + 1.0, height + 2.0],
        [-2.0, upper - 1.0, left + 1.0, lower + 1.0],
        [right - 1.0, upper - 1.0, width + 2.0, lower + 1.0],
    ]
    .map(|piece| piece.map(|edge| edge / area.scale))
}

/// Cuts an edge of the window where the circle's rim crosses it, as a mask softens the edge a
/// second time at a fractional scale. The parts overlap by a device pixel.
fn cut(
    [left, top, right, bottom]: [f64; 4],
    upright: bool,
    (x, y): (f64, f64),
    radius: f64,
    pixel: f64,
) -> impl Iterator<Item = [f64; 4]> {
    let (across, start, end, along) = if upright {
        ((left - x, right - x), top, bottom, y)
    } else {
        ((top - y, bottom - y), left, right, x)
    };
    let near = across.0.max(-across.1).max(0.0);
    let far = across.1.max(-across.0);
    let reach =
        |radius: f64, distance: f64| (radius * radius - distance * distance).max(0.0).sqrt();
    let outer = reach(radius + 2.0 * pixel, near);
    let inner = reach((radius - 2.0 * pixel).max(0.0), far).min(outer);
    let at = |position: f64| ((position / pixel).round() * pixel).clamp(start, end);
    let cuts = [
        start,
        at(along - outer),
        at(along - inner),
        at(along + inner),
        at(along + outer),
        end,
    ];
    (0..5)
        .filter(move |&part| cuts[part] < cuts[part + 1])
        .map(move |part| {
            let (from, to) = (cuts[part], (cuts[part + 1] + pixel).min(end));
            if upright {
                [left, from, right, to]
            } else {
                [from, top, to, bottom]
            }
        })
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
        let hole = circle((x, y), (radius - RIM).max(0.0));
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
        draw_circle(snapshot, (x, y), radius, draw_new);
    }
}

unsafe fn draw_circle(
    snapshot: *mut gtk::GtkSnapshot,
    center: (f64, f64),
    radius: f64,
    draw_new: impl FnOnce(),
) {
    unsafe {
        gtk::gtk_snapshot_push_rounded_clip(snapshot, &circle(center, radius));
        draw_new();
        // GTK's first OpenGL renderer keeps the picture of an unchanged scene, cut to an older
        // circle, and leaves a gap. An invisible node makes the scene new in each frame.
        let clear: gdk::GdkRGBA = mem::zeroed();
        let node = gsk4_sys::gsk_color_node_new(&clear, &circle(center, 1.0).bounds).cast();
        gtk::gtk_snapshot_append_node(snapshot, node);
        gsk4_sys::gsk_render_node_unref(node);
        gtk::gtk_snapshot_pop(snapshot);
    }
}

fn rect([left, top, right, bottom]: [f64; 4]) -> gsk4_sys::GskRoundedRect {
    let mut rect: gsk4_sys::GskRoundedRect = unsafe { mem::zeroed() };
    rect.bounds.origin.x = left as f32;
    rect.bounds.origin.y = top as f32;
    rect.bounds.size.width = (right - left) as f32;
    rect.bounds.size.height = (bottom - top) as f32;
    rect
}

fn circle((x, y): (f64, f64), radius: f64) -> gsk4_sys::GskRoundedRect {
    let mut circle: gsk4_sys::GskRoundedRect = unsafe { mem::zeroed() };
    circle.bounds.origin.x = (x - radius) as f32;
    circle.bounds.origin.y = (y - radius) as f32;
    circle.bounds.size.width = (radius * 2.0) as f32;
    circle.bounds.size.height = (radius * 2.0) as f32;
    for corner in &mut circle.corner {
        corner.width = radius as f32;
        corner.height = radius as f32;
    }
    circle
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
    fn the_pieces_cover_the_window_and_keep_its_edge_apart() {
        for (scale, radius) in [
            (1.0, 0.0),
            (1.25, 205.0),
            (4.0 / 3.0, 400.0),
            (1.5, 681.0),
            (1.75, 900.0),
            (2.0, 1300.0),
        ] {
            let area = ClientArea::new(681, 927, scale).unwrap();
            let (width, height) = (area.pixel_width as usize, area.pixel_height as usize);
            let (center, pixel) = ((28.0, 23.0), 1.0 / scale);
            let edges = edges(area).into_iter().enumerate();
            let edges = edges.flat_map(|(at, edge)| cut(edge, at > 1, center, radius, pixel));
            let soft = corners(area).into_iter().chain(edges);
            let opaque = opaque_pieces(area).into_iter().map(|piece| (piece, true));
            let mut drawn = vec![(0, 0); width * height];
            for edge in opaque_pieces(area).into_iter().flatten() {
                assert!((edge - edge.round()).abs() < 1e-6, "{scale}x {edge}");
            }
            for (piece, opaque) in opaque.chain(soft.map(|piece| (piece, false))) {
                let [left, top, right, bottom] =
                    piece.map(|edge| (edge * scale).round().max(0.0) as usize);
                for y in top..bottom.min(height) {
                    for x in left..right.min(width) {
                        let pixel = &mut drawn[y * width + x];
                        if opaque {
                            pixel.0 += 1;
                        } else {
                            pixel.1 += 1;
                        }
                    }
                }
            }
            for (at, &(opaque, soft)) in drawn.iter().enumerate() {
                let (x, y) = (at % width, at / width);
                assert!(opaque + soft > 0, "{scale}x ({x}, {y})");
                if x.min(width - 1 - x).min(y).min(height - 1 - y) < 2 {
                    assert_eq!(opaque, 0, "{scale}x ({x}, {y})");
                }
            }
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
