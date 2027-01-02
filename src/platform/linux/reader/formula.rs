use std::{
    cell::{Cell, RefCell},
    ffi::{CString, c_void},
    rc::Rc,
};

use cairo_sys as cairo;
use gtk4_sys as gtk;

use crate::{
    colors::{self, Rgb},
    document::{Theme, flow::Math},
    math::{Drawing, Shape, Step, outline},
};

pub(super) struct Item {
    pub widget: *mut gtk::GtkWidget,
    pub from: usize,
    pub to: usize,
    pub rise: *mut gtk::GtkTextTag,
    state: Rc<State>,
    last_rise: Cell<i32>,
}

struct State {
    math: Math,
    drawing: RefCell<Drawing>,
    inset: i32,
    theme: Cell<Theme>,
    highlight: Cell<Option<(Rgb, Rgb)>>,
}

impl Item {
    pub unsafe fn new(
        math: Math,
        from: usize,
        width: i32,
        inset: i32,
        theme: Theme,
    ) -> Result<Self, Math> {
        unsafe {
            let Some(drawing) = layout(&math, width, inset) else {
                return Err(math);
            };
            let widget = gtk::gtk_drawing_area_new();
            gtk::gtk_widget_set_can_target(widget, 0);
            if let Ok(label) = CString::new(math.source.as_str()) {
                super::super::label(widget, &label);
            }
            let to = from + 1 + math.source.chars().count();
            let state = Rc::new(State {
                math,
                drawing: RefCell::new(drawing),
                inset,
                theme: Cell::new(theme),
                highlight: Cell::new(None),
            });
            gtk::gtk_drawing_area_set_draw_func(
                widget.cast(),
                Some(draw),
                Rc::into_raw(state.clone()).cast_mut().cast(),
                Some(release),
            );
            let item = Self {
                widget,
                from,
                to,
                rise: std::ptr::null_mut(),
                state,
                last_rise: Cell::new(0),
            };
            item.measure();
            Ok(item)
        }
    }

    pub fn source(&self) -> &str {
        &self.state.math.source
    }

    pub unsafe fn set_rise(&mut self, tag: *mut gtk::GtkTextTag) {
        self.rise = tag;
        unsafe { self.update_rise(&self.state.drawing.borrow()) };
    }

    pub unsafe fn resize(&self, column: i32) {
        if let Some(drawing) = layout(&self.state.math, column, self.state.inset) {
            self.state.drawing.replace(drawing);
            unsafe { self.measure() };
        }
    }

    unsafe fn measure(&self) {
        unsafe {
            let drawing = self.state.drawing.borrow();
            gtk::gtk_drawing_area_set_content_width(
                self.widget.cast(),
                (drawing.width + 2.).ceil() as i32,
            );
            gtk::gtk_drawing_area_set_content_height(
                self.widget.cast(),
                (baseline(&drawing) + drawing.descent.max(0.) + 1.).ceil() as i32,
            );
            self.update_rise(&drawing);
            gtk::gtk_widget_queue_draw(self.widget);
        }
    }

    unsafe fn update_rise(&self, drawing: &Drawing) {
        let rise = -((drawing.descent.max(0.) + 1.).ceil() as i32) * pango_sys::PANGO_SCALE;
        if !self.rise.is_null() && self.last_rise.replace(rise) != rise {
            unsafe {
                gobject_sys::g_object_set(
                    self.rise.cast(),
                    c"rise".as_ptr(),
                    rise,
                    std::ptr::null::<std::ffi::c_char>(),
                );
            }
        }
    }

    pub unsafe fn colors(&self, theme: Theme, highlight: Option<(Rgb, Rgb)>) {
        let old_theme = self.state.theme.replace(theme);
        let old_highlight = self.state.highlight.replace(highlight);
        if old_theme != theme || old_highlight != highlight {
            unsafe { gtk::gtk_widget_queue_draw(self.widget) };
        }
    }
}

fn layout(math: &Math, column: i32, inset: i32) -> Option<Drawing> {
    let size = if math.display { 22. } else { 18. };
    math.formula
        .draw(size, f64::from((column - inset - 2).max(24)))
}

fn baseline(drawing: &Drawing) -> f64 {
    drawing.ascent.max(0.).ceil() + 1.
}

unsafe extern "C" fn release(data: *mut c_void) {
    unsafe { drop(Rc::from_raw(data.cast::<State>())) }
}

unsafe extern "C" fn draw(
    _: *mut gtk::GtkDrawingArea,
    cr: *mut cairo::cairo_t,
    width: i32,
    height: i32,
    data: *mut c_void,
) {
    unsafe {
        let state = &*data.cast::<State>();
        let drawing = state.drawing.borrow();
        let theme = state.theme.get();
        let highlight = state.highlight.get();
        if let Some((bg, _)) = highlight {
            color(cr, bg);
            cairo::cairo_rectangle(cr, 0., 0., f64::from(width), f64::from(height));
            cairo::cairo_fill(cr);
        }
        cairo::cairo_translate(cr, 1., baseline(&drawing));
        let mut backgrounds = Vec::new();
        for &(shape, requested) in &drawing.shapes {
            let sample = match shape {
                Shape::Glyph { x, y, size, .. } => (x + 0.2 * size, y - 0.25 * size),
                Shape::Rule {
                    x,
                    y,
                    width,
                    height,
                } => (x + width / 2., y + height / 2.),
                Shape::Line { from, to } => ((from.0 + to.0) / 2., (from.1 + to.1) / 2.),
                Shape::Fill {
                    x,
                    y,
                    width,
                    height,
                } => {
                    if highlight.is_none()
                        && let Some(value) = requested
                    {
                        let [_, r, g, b] = value.to_be_bytes();
                        let shade = Rgb(r, g, b);
                        backgrounds.push((x, y, x + width, y + height, shade));
                        color(cr, shade);
                        rect(cr, x, y, width, height);
                    }
                    continue;
                }
            };
            let ink = highlight.map_or_else(
                || {
                    let (x, y) = sample;
                    let background = backgrounds
                        .iter()
                        .rev()
                        .find(|&&(l, t, r, b, _)| x > l && y > t && x < r && y < b)
                        .map_or_else(|| colors::paper(theme), |&(_, _, _, _, color)| color);
                    colors::formula(requested, background, theme)
                },
                |(_, ink)| ink,
            );
            color(cr, ink);
            match shape {
                Shape::Glyph { glyph, x, y, size } => {
                    let scale = size / 1000.;
                    outline(glyph, |step| match step {
                        Step::Move(a, b) => cairo::cairo_move_to(cr, x + a * scale, y - b * scale),
                        Step::Line(a, b) => cairo::cairo_line_to(cr, x + a * scale, y - b * scale),
                        Step::Curve([a, b, c, d, e, f]) => cairo::cairo_curve_to(
                            cr,
                            x + a * scale,
                            y - b * scale,
                            x + c * scale,
                            y - d * scale,
                            x + e * scale,
                            y - f * scale,
                        ),
                    });
                    cairo::cairo_fill(cr);
                }
                Shape::Rule {
                    x,
                    y,
                    width,
                    height,
                } => rect(cr, x, y, width, height),
                Shape::Line { from, to } => {
                    cairo::cairo_set_line_width(cr, 1.);
                    cairo::cairo_move_to(cr, from.0, from.1);
                    cairo::cairo_line_to(cr, to.0, to.1);
                    cairo::cairo_stroke(cr);
                }
                Shape::Fill { .. } => {}
            }
        }
    }
}

unsafe fn color(cr: *mut cairo::cairo_t, Rgb(r, g, b): Rgb) {
    unsafe {
        cairo::cairo_set_source_rgb(
            cr,
            f64::from(r) / 255.,
            f64::from(g) / 255.,
            f64::from(b) / 255.,
        )
    }
}

unsafe fn rect(cr: *mut cairo::cairo_t, x: f64, y: f64, width: f64, height: f64) {
    unsafe {
        cairo::cairo_rectangle(cr, x, y, width, height);
        cairo::cairo_fill(cr);
    }
}
