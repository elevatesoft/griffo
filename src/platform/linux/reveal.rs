use cairo_sys as cairo;
use std::f64::consts::TAU;

pub(super) const DURATION: f64 = 0.6;
pub(super) const OVERDRAW: i32 = 2;

pub(super) fn radius(width: i32, height: i32, x: f64, y: f64) -> f64 {
    x.max(f64::from(width) - x)
        .hypot(y.max(f64::from(height) - y))
        + 2.0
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

pub(super) unsafe fn cover(
    cr: *mut cairo::cairo_t,
    width: i32,
    height: i32,
    circle: (f64, f64, f64),
    old_paper: f64,
    draw_old_scene: impl FnOnce(),
) {
    unsafe {
        cairo::cairo_save(cr);
        cairo::cairo_new_path(cr);
        let pad = f64::from(OVERDRAW);
        cairo::cairo_rectangle(
            cr,
            -pad,
            -pad,
            f64::from(width) + pad * 2.0,
            f64::from(height) + pad * 2.0,
        );
        if circle.2 > 0.0 {
            cairo::cairo_new_sub_path(cr);
            cairo::cairo_arc(cr, circle.0, circle.1, circle.2, 0.0, TAU);
        }
        cairo::cairo_set_fill_rule(cr, cairo::FILL_RULE_EVEN_ODD);
        cairo::cairo_clip(cr);
        cairo::cairo_set_source_rgb(cr, old_paper, old_paper, old_paper);
        cairo::cairo_paint(cr);
        draw_old_scene();
        cairo::cairo_restore(cr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn does_not_reveal_outside_the_circle_at_any_backing_scale() {
        let (width, height, cx, cy, r) = (681, 927, 28.0, 23.0, 205.0);
        for scale in [1.0_f64, 1.25, 2.0] {
            let w = (f64::from(width) * scale).ceil() as i32;
            let h = (f64::from(height) * scale).ceil() as i32;
            for (old, new) in [(0.0, 1.0), (1.0, 0.0)] {
                unsafe {
                    let surface = cairo::cairo_image_surface_create(cairo::FORMAT_RGB24, w, h);
                    let cr = cairo::cairo_create(surface);
                    cairo::cairo_set_source_rgb(cr, new, new, new);
                    cairo::cairo_paint(cr);
                    cairo::cairo_scale(cr, scale, scale);
                    cover(cr, width, height, (cx, cy, r), old, || {});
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
