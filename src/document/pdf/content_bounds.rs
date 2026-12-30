use super::{FixedPdf, Theme, readable_contents};
#[cfg(test)]
use crate::document::Raster;
use crate::document::{Page as DisplayPage, PageContentBounds, PageRect};
use hayro::{
    hayro_interpret::{
        BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
        InterpreterCache, InterpreterSettings, InterpreterWarning, Paint, SoftMask, StrokeProps,
        font::{Glyph, GlyphRun},
        interpret_page,
        util::{RectExt, TransformExt},
    },
    hayro_syntax::{
        object::{Array, Dict, Rect as PdfRect},
        page::Page,
    },
    kurbo::{Affine, BezPath, Cap, Join, PathEl, Point, Rect, Shape},
};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const EDGE_ARTWORK_INSET: f64 = 4.0;

impl FixedPdf {
    pub fn content_bounds(&self, index: usize) -> Option<PageContentBounds> {
        let page = self.pages.get(index)?;
        let full = Rect::new(0.0, 0.0, page.width, page.height);
        let source = &self.pdf.pages()[index];
        let (all_sides, visible, blank) =
            if self.failed_geometry.binary_search(&index).is_ok() || !readable_contents(source) {
                (full, full, false)
            } else {
                measure(source, full)
            };
        Some(PageContentBounds {
            top_bottom: page_rect(Rect::new(full.x0, all_sides.y0, full.x1, all_sides.y1)),
            all_sides: page_rect(all_sides),
            visible: page_rect(visible),
            blank,
        })
    }

    #[cfg(test)]
    pub fn checked_content_bounds(
        &self,
        index: usize,
        proposed: PageRect,
        raster: &Raster,
        theme: Theme,
    ) -> Option<PageRect> {
        let page = self.pages.get(index)?;
        let full = PageRect {
            x: 0.0,
            y: 0.0,
            width: page.width,
            height: page.height,
        };
        Some(
            if page.crop_is_clear(proposed, (raster.width, raster.height), &raster.rgba, theme) {
                proposed
            } else {
                full
            },
        )
    }
}

impl DisplayPage {
    pub fn crop_is_clear(
        self,
        proposed: PageRect,
        (wide, high): (usize, usize),
        rgba: &[u8],
        theme: Theme,
    ) -> bool {
        let [x0, y0, x1, y1] = [
            proposed.x,
            proposed.y,
            proposed.x + proposed.width,
            proposed.y + proposed.height,
        ];
        if ![x0, y0, x1, y1].into_iter().all(f64::is_finite)
            || x0 < 0.0
            || y0 < 0.0
            || x1 > self.width + 1e-8
            || y1 > self.height + 1e-8
            || x1 <= x0
            || y1 <= y0
            || wide == 0
            || high == 0
            || wide.checked_mul(high).and_then(|n| n.checked_mul(4)) != Some(rgba.len())
        {
            return false;
        }
        let left = (x0 / self.width * wide as f64).ceil() as usize;
        let right = ((x1 / self.width * wide as f64).floor() as usize).min(wide);
        let top = (y0 / self.height * high as f64).ceil() as usize;
        let bottom = ((y1 / self.height * high as f64).floor() as usize).min(high);
        if left >= right || top >= bottom {
            return false;
        }
        let paper = match theme {
            Theme::Light => [255, 255, 255, 255],
            Theme::Dark => [26, 26, 26, 255],
        };
        let differs = |bytes: &[u8]| bytes.as_chunks::<4>().0.iter().any(|px| *px != paper);
        !rgba.chunks_exact(wide * 4).enumerate().any(|(y, row)| {
            if y < top || y >= bottom {
                differs(row)
            } else {
                differs(&row[..left * 4]) || differs(&row[right * 4..])
            }
        })
    }
}

fn measure(source: &Page<'_>, full: Rect) -> (Rect, Rect, bool) {
    let transform = source.initial_transform(true).to_kurbo();
    let mut device = Bounds {
        page: full,
        painted: None,
        visible: None,
        clips: Vec::new(),
        groups: 0,
        type3: 0,
        padding: 3.0_f64.max(full.width().max(full.height()) / 128.0),
        uncertain: false,
        outlines: HashMap::new(),
    };
    if !device.add_annotations(source, transform) {
        return (full, full, false);
    }
    let uncertainty = Arc::new(AtomicBool::new(false));
    let found = uncertainty.clone();
    let cache = InterpreterCache::new();
    let settings = InterpreterSettings {
        warning_sink: Arc::new(move |warning| {
            if !matches!(warning, InterpreterWarning::UnresolvedAnnotationAppearance) {
                found.store(true, Ordering::Relaxed);
            }
        }),
        ..Default::default()
    };
    let mut context = Context::new(transform, full, &cache, source.xref(), settings);
    interpret_page(source, &mut context, &mut device);
    if device.uncertain
        || uncertainty.load(Ordering::Relaxed)
        || !device.clips.is_empty()
        || device.groups != 0
    {
        return (full, full, false);
    }
    let padded = device.painted.unwrap_or(full);
    (
        padded,
        device.visible.unwrap_or(padded),
        device.painted.is_none(),
    )
}

fn page_rect(b: Rect) -> PageRect {
    PageRect {
        x: b.x0,
        y: b.y0,
        width: b.width(),
        height: b.height(),
    }
}

#[derive(Clone, Copy)]
struct Clip {
    bounds: Rect,
    covers_page: bool,
}

struct Bounds {
    page: Rect,
    painted: Option<Rect>,
    visible: Option<Rect>,
    clips: Vec<Clip>,
    groups: usize,
    type3: usize,
    padding: f64,
    uncertain: bool,
    outlines: HashMap<u128, Option<Rect>>,
}

#[derive(Clone, Copy)]
enum Mark {
    Path,
    Segment(Point, Point),
    Glyph,
}

impl Bounds {
    fn add_annotations(&mut self, source: &Page<'_>, transform: Affine) -> bool {
        let page = source.raw();
        let Some(entries) = page.get::<Array<'_>>(b"Annots") else {
            return !page.contains_key(b"Annots");
        };
        let mut count = 0;
        for annotation in entries.filter_iter::<Dict<'_>>() {
            count += 1;
            let flags = annotation.get::<u32>(b"F").unwrap_or_default();
            if flags & (2 | 32) != 0 {
                continue;
            }
            if flags & (8 | 16) != 0 {
                return false;
            }
            let Some(rect) = annotation.get::<PdfRect>(b"Rect") else {
                return false;
            };
            self.add(transform.transform_rect_bbox(rect.to_kurbo()), false);
        }
        count == entries.raw_iter().count()
    }

    fn add(&mut self, extent: Rect, edge_artwork: bool) {
        self.add_extents(extent, extent, edge_artwork);
    }

    fn add_extents(&mut self, nominal: Rect, conservative: Rect, edge_artwork: bool) {
        if !nominal.is_finite() || !conservative.is_finite() {
            self.uncertain = true;
            return;
        }
        let clip = self.clips.last().map_or(self.page, |clip| clip.bounds);
        let visible = nominal.intersect(clip);
        if edge_artwork && visible.area() > 0.0 {
            let inset = self.page.inset(-EDGE_ARTWORK_INSET);
            if visible.x0 <= inset.x0
                || visible.y0 <= inset.y0
                || visible.x1 >= inset.x1
                || visible.y1 >= inset.y1
            {
                self.painted = Some(self.page);
                self.visible = Some(self.page);
                return;
            }
        }
        let pad = self.padding;
        if visible.area() > 0.0 {
            self.visible = Some(self.visible.map_or(visible, |b| b.union(visible)));
        }
        let padded = conservative
            .inflate(pad, pad)
            .intersect(clip.inflate(pad, pad))
            .intersect(self.page);
        if padded.area() > 0.0 {
            self.painted = Some(self.painted.map_or(padded, |b| b.union(padded)));
        }
    }

    fn stroke(&mut self, extent: Rect, transform: Affine, stroke: &StrokeProps, mark: Mark) {
        let [a, b, c, d, _, _] = transform.as_coeffs();
        let magnification = a.hypot(b).max(c.hypot(d));
        let minimum = if matches!(mark, Mark::Glyph) {
            0.25
        } else {
            1.0
        };
        let width = f64::from(stroke.line_width).max(minimum / magnification);
        let guarded_width =
            f64::from(stroke.line_width).max(minimum * self.padding / magnification);
        let miter = if !matches!(mark, Mark::Segment(..)) && stroke.line_join == Join::Miter {
            f64::from(stroke.miter_limit)
        } else {
            1.0
        };
        let stroke_box = |width: f64| {
            let distance = width * miter.max(std::f64::consts::SQRT_2) / 2.0;
            transform.transform_rect_bbox(extent.inflate(distance, distance))
        };
        let nominal = match mark {
            Mark::Segment(start, end) if start != end && stroke.line_cap == Cap::Butt => {
                let tangent = (end - start).normalize();
                let normal_x = -tangent.y * width / 2.0;
                let normal_y = tangent.x * width / 2.0;
                Rect::from_points(transform * start, transform * end).inflate(
                    (a * normal_x + c * normal_y).abs(),
                    (b * normal_x + d * normal_y).abs(),
                )
            }
            _ => stroke_box(width),
        };
        self.add_extents(nominal, stroke_box(guarded_width), false);
    }

    fn mark(&mut self, extent: Rect, props: &DrawProps<'_>, mode: &DrawMode, mark: Mark) {
        match mode {
            DrawMode::Fill(_) => self.add(
                props.transform.transform_rect_bbox(extent),
                !matches!(mark, Mark::Glyph),
            ),
            DrawMode::Stroke(stroke) => self.stroke(extent, props.transform, stroke, mark),
            DrawMode::FillAndStroke(_, stroke) => {
                self.add(
                    props.transform.transform_rect_bbox(extent),
                    !matches!(mark, Mark::Glyph),
                );
                self.stroke(extent, props.transform, stroke, mark);
            }
            DrawMode::Invisible => {}
        }
    }

    fn clip(&mut self, rect: Rect, rectangular: bool) {
        if !rect.is_finite() {
            self.uncertain = true;
        }
        let current = self.clips.last().copied().unwrap_or(Clip {
            bounds: self.page,
            covers_page: true,
        });
        self.clips.push(Clip {
            bounds: current.bounds.intersect(rect),
            covers_page: rectangular && current.covers_page && rect.contains_rect(self.page),
        });
    }
}

impl<'a> Device<'a> for Bounds {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, mode: &DrawMode) {
        if !path.is_empty() {
            let shape = match path.elements() {
                [PathEl::MoveTo(start), PathEl::LineTo(end)] => Mark::Segment(*start, *end),
                _ => Mark::Path,
            };
            self.mark(path.control_box(), &props, mode, shape);
        }
    }

    fn draw_rect(&mut self, rect: &Rect, props: DrawProps<'a>, mode: &DrawMode) {
        let [a, b, c, d, _, _] = props.transform.as_coeffs();
        let axis_aligned = (b == 0.0 && c == 0.0) || (a == 0.0 && d == 0.0);
        if matches!(mode, DrawMode::Fill(_))
            && self.groups == 0
            && self.type3 == 0
            && self.clips.last().is_none_or(|clip| clip.covers_page)
            && props.soft_mask.is_none()
            && props.blend_mode == BlendMode::Normal
            && axis_aligned
            && props
                .transform
                .transform_rect_bbox(*rect)
                .contains_rect(self.page)
            && matches!(&props.paint, Paint::Color(color) if color.to_rgba().components() == [1.0; 4])
        {
            return;
        }
        self.mark(*rect, &props, mode, Mark::Path);
    }

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        let extent = Rect::new(
            0.0,
            0.0,
            f64::from(image.width()),
            f64::from(image.height()),
        );
        self.add(props.transform.transform_rect_bbox(extent), true);
    }

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, mode: &DrawMode) {
        if matches!(mode, DrawMode::Invisible) {
            return;
        }
        for glyph in run.glyphs() {
            match &**glyph {
                Glyph::Outline(outline) => {
                    let key = outline.identifier().glyph_key();
                    let local = *self.outlines.entry(key).or_insert_with(|| {
                        let path = outline.outline();
                        (!path.is_empty()).then(|| path.bounding_box())
                    });
                    if let Some(local) = local {
                        self.mark(
                            glyph.transform().transform_rect_bbox(local),
                            &props,
                            mode,
                            Mark::Glyph,
                        );
                    }
                }
                Glyph::Type3(outline) => {
                    self.type3 += 1;
                    outline.interpret(self, props.transform, glyph.transform(), &props.paint);
                    self.type3 -= 1;
                }
            }
        }
    }

    fn push_clip_path(&mut self, clip: &ClipPath) {
        self.clip(clip.path.control_box(), false);
    }

    fn push_clip_rect(&mut self, rect: &Rect) {
        self.clip(*rect, true);
    }

    fn pop_clip(&mut self) {
        self.uncertain |= self.clips.pop().is_none();
    }

    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
        self.groups += 1;
    }

    fn pop_transparency_group(&mut self) {
        if let Some(depth) = self.groups.checked_sub(1) {
            self.groups = depth;
        } else {
            self.uncertain = true;
        }
    }
}
