use crate::math::{Shape, Step, outline};

use super::*;

impl SheetPaint<'_> {
    pub(super) unsafe fn draw_formula(
        &self,
        factory: &ID2D1Factory,
        formula: &flow::Formula,
        x: f32,
        y: f32,
        theme: Theme,
        select: Option<Rgb>,
    ) {
        let (x, y) = (x + formula.x, y + formula.baseline);
        let place = |u: f64, v: f64| point(x + u as f32, y + v as f32);
        let mut glyphs = self.math_glyphs.borrow_mut();
        let mut background = Vec::new();
        let paper = self.paper(theme);
        unsafe {
            for &(shape, requested) in &formula.drawing.shapes {
                let sample = match shape {
                    Shape::Fill {
                        x,
                        y,
                        width,
                        height,
                    } => {
                        if let (None, Some(rgb)) = (select, requested) {
                            let [_, r, g, b] = rgb.to_be_bytes();
                            let shade = Rgb(r, g, b);
                            let (a, b) = (place(x, y), place(x + width, y + height));
                            self.fill(rect(a.X, a.Y, b.X, b.Y), shade);
                            background.push((x, y, x + width, y + height, shade));
                        }
                        continue;
                    }
                    Shape::Glyph { x, y, size, .. } => (x + size * 0.2, y - size * 0.25),
                    Shape::Rule {
                        x,
                        y,
                        width,
                        height,
                    } => (x + width * 0.5, y + height * 0.5),
                    Shape::Line { from, to } => ((from.0 + to.0) * 0.5, (from.1 + to.1) * 0.5),
                };
                let rgb = select.unwrap_or_else(|| {
                    if self.contrast.is_some() {
                        return self.ink(theme);
                    }
                    let ground = background
                        .iter()
                        .rev()
                        .find(|&&(l, t, r, b, _)| {
                            (l..r).contains(&sample.0) && (t..b).contains(&sample.1)
                        })
                        .map_or(paper, |&(_, _, _, _, color)| color);
                    crate::colors::formula(requested, ground, theme)
                });
                self.set(rgb);
                match shape {
                    Shape::Glyph { glyph, x, y, size } => {
                        let index = usize::from(glyph);
                        if glyphs.len() <= index {
                            glyphs.resize_with(index + 1, || None);
                        }
                        let path = &mut glyphs[index];
                        if path.is_none() {
                            *path = geometry(factory, glyph).ok();
                        }
                        if let Some(path) = path {
                            let at = place(x, y);
                            let scale = size as f32 / 1000.0;
                            let mut transform = Matrix3x2::scale(scale, -scale);
                            transform.M31 = at.X;
                            transform.M32 = at.Y;
                            self.device.SetTransform(&transform);
                            self.device
                                .FillGeometry(&*path, self.brush, None::<&ID2D1Brush>);
                            self.device.SetTransform(&Matrix3x2::identity());
                        }
                    }
                    Shape::Rule { x, y, width, .. } => {
                        let (a, b) = (place(x, y), place(x + width, y));
                        let top = self.grid.snap(a.Y);
                        self.fill(rect(a.X, top, b.X, top + 1.0), rgb);
                    }
                    Shape::Line { from, to } => {
                        self.line(place(from.0, from.1), place(to.0, to.1), 1.0)
                    }
                    Shape::Fill { .. } => {}
                }
            }
        }
    }
}

fn geometry(factory: &ID2D1Factory, glyph: u16) -> Result<ID2D1PathGeometry> {
    unsafe {
        let path = factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        sink.SetFillMode(D2D1_FILL_MODE_WINDING);
        let place = |x: f64, y: f64| point(x as f32, y as f32);
        let mut figure = false;
        outline(glyph, |step| match step {
            Step::Move(x, y) => {
                if figure {
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                }
                sink.BeginFigure(place(x, y), D2D1_FIGURE_BEGIN_FILLED);
                figure = true;
            }
            Step::Line(x, y) if figure => sink.AddLine(place(x, y)),
            Step::Curve([a, b, c, d, e, f]) if figure => sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: place(a, b),
                point2: place(c, d),
                point3: place(e, f),
            }),
            _ => {}
        });
        if figure {
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        }
        sink.Close()?;
        Ok(path)
    }
}
