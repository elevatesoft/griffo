use std::{cell::Cell, mem, ptr, sync::OnceLock};

use gtk4_sys as gtk;

use super::Shell;

pub(super) const DURATION: f64 = 0.6;

/// Holds the scene and, while the theme changes, the picture of the old one.
#[repr(C)]
struct Stage {
    parent: gtk::GtkWidget,
    shell: Cell<*const Shell>,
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
                compose(snapshot, frame.node, frame.center, frame.radius, draw);
            }
            _ => draw(),
        }
    }
}

/// Draws the old scene whole and the new one only inside the circle, so that no
/// antialiased edge of the window can show the new theme early.
unsafe fn compose(
    snapshot: *mut gtk::GtkSnapshot,
    old: *mut gsk4_sys::GskRenderNode,
    (x, y): (f64, f64),
    radius: f64,
    draw_new: impl FnOnce(),
) {
    unsafe {
        gtk::gtk_snapshot_append_node(snapshot, old);
        if radius <= 0.0 {
            return;
        }
        let mut circle: gsk4_sys::GskRoundedRect = mem::zeroed();
        circle.bounds.origin.x = (x - radius) as f32;
        circle.bounds.origin.y = (y - radius) as f32;
        circle.bounds.size.width = (radius * 2.0) as f32;
        circle.bounds.size.height = (radius * 2.0) as f32;
        for corner in &mut circle.corner {
            corner.width = radius as f32;
            corner.height = radius as f32;
        }
        gtk::gtk_snapshot_push_rounded_clip(snapshot, &circle);
        draw_new();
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

    use super::super::client::ClientArea;
    use super::*;
    use gdk4_sys as gdk;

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
}
