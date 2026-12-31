use std::{
    cell::Cell,
    collections::{HashSet, VecDeque},
    ops::Range,
};

use cairo_sys as cairo;

use crate::{
    colors::{self, Rgb},
    document::{Glyph, OpenError, Page, PageContentBounds, PageRect, Raster, Theme, raster_bytes},
    find::Find,
    reader::{
        layout::Layout,
        margins::{self, Margins, Mode},
        render, selection,
        worker::RenderKey,
    },
};

pub(super) struct Pdf {
    pub pages: Vec<Page>,
    pub layout: Layout,
    cache: VecDeque<(RenderKey, Image)>,
    bytes: usize,
    failed: Vec<RenderKey>,
    pub find: Option<Find>,
    pub indices: Vec<usize>,
    pub glyphs: Option<(usize, Vec<Glyph>)>,
    selection: Option<Selection>,
    pub margins: Margins,
    refused: HashSet<usize>,
    needs_layout: bool,
}

struct Selection {
    slot: usize,
    start: (f64, f64),
    end: Option<(f64, f64)>,
}

pub(super) struct Image {
    surface: *mut cairo::cairo_surface_t,
    width: usize,
    height: usize,
    bytes: usize,
    checked: Cell<Option<(PageRect, bool)>>,
}

impl Drop for Image {
    fn drop(&mut self) {
        unsafe { cairo::cairo_surface_destroy(self.surface) }
    }
}

impl Image {
    pub fn thumbnail(&self, x: f64, y: f64, width: f64, height: f64) -> PageRect {
        let factor = (width / self.width as f64).min(height / self.height as f64);
        let (w, h) = (self.width as f64 * factor, self.height as f64 * factor);
        PageRect {
            x: x + (width - w) / 2.,
            y: y + (height - h) / 2.,
            width: w,
            height: h,
        }
    }

    pub fn new(raster: Raster) -> Option<Self> {
        let width = i32::try_from(raster.width).ok()?;
        let height = i32::try_from(raster.height).ok()?;
        if width <= 0
            || height <= 0
            || raster.width.checked_mul(raster.height)?.checked_mul(4)? != raster.rgba.len()
        {
            return None;
        }
        unsafe {
            let surface = cairo::cairo_image_surface_create(cairo::FORMAT_A_RGB32, width, height);
            let mut image = Self {
                surface,
                width: raster.width,
                height: raster.height,
                bytes: 0,
                checked: Cell::default(),
            };
            if cairo::cairo_surface_status(surface) != cairo::STATUS_SUCCESS {
                return None;
            }
            cairo::cairo_surface_flush(surface);
            let stride = cairo::cairo_image_surface_get_stride(surface) as usize;
            image.bytes = stride * raster.height;
            let data = cairo::cairo_image_surface_get_data(surface);
            if data.is_null() {
                return None;
            }
            let output = std::slice::from_raw_parts_mut(data, image.bytes);
            for (source, row) in raster
                .rgba
                .chunks_exact(raster.width * 4)
                .zip(output.chunks_exact_mut(stride))
            {
                for (&[r, g, b, a], pixel) in source
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(row.as_chunks_mut::<4>().0)
                {
                    *pixel = u32::from_be_bytes([a, r, g, b]).to_ne_bytes();
                }
            }
            cairo::cairo_surface_mark_dirty(surface);
            Some(image)
        }
    }

    fn safe_crop(&self, page: Page, crop: PageRect, theme: Theme) -> bool {
        if crop == margins::full(page) {
            return true;
        }
        if let Some((previous, result)) = self.checked.get() {
            if previous == crop {
                return result;
            }
        }
        let safe = unsafe {
            cairo::cairo_surface_flush(self.surface);
            let data = cairo::cairo_image_surface_get_data(self.surface);
            cfg!(target_endian = "little")
                && !data.is_null()
                && page.crop_is_clear(
                    crop,
                    (self.width, self.height),
                    std::slice::from_raw_parts(data, self.bytes),
                    theme,
                )
        };
        self.checked.set(Some((crop, safe)));
        safe
    }

    /// Draws `at` again with `back` as its paper and `fore` as its ink.
    unsafe fn repaint(
        &self,
        cr: *mut cairo::cairo_t,
        frame: PageRect,
        at: PageRect,
        theme: Theme,
        back: Rgb,
        fore: Rgb,
    ) {
        let (sx, sy) = (
            self.width as f64 / frame.width,
            self.height as f64 / frame.height,
        );
        let edge = |value: f64, limit: usize| (value.round().max(0.) as usize).min(limit);
        let left = edge((at.x - frame.x) * sx, self.width);
        let right = edge((at.x + at.width - frame.x) * sx, self.width);
        let top = edge((at.y - frame.y) * sy, self.height);
        let bottom = edge((at.y + at.height - frame.y) * sy, self.height);
        let data = unsafe {
            cairo::cairo_surface_flush(self.surface);
            cairo::cairo_image_surface_get_data(self.surface)
        };
        if left >= right || top >= bottom || data.is_null() {
            return;
        }
        let data = unsafe { std::slice::from_raw_parts(data, self.bytes) };
        let light = |Rgb(r, g, b): Rgb| {
            (54 * usize::from(r) + 183 * usize::from(g) + 19 * usize::from(b)) / 256
        };
        let lights: Vec<usize> = data
            .chunks_exact(self.bytes / self.height)
            .take(bottom)
            .skip(top)
            .flat_map(|row| &row.as_chunks::<4>().0[left..right])
            .map(|&pixel| {
                let [_, r, g, b] = u32::from_ne_bytes(pixel).to_be_bytes();
                light(Rgb(r, g, b))
            })
            .collect();
        let mut counts = [0_usize; 256];
        for &value in &lights {
            counts[value] += 1;
        }
        let blank = (0..256).max_by_key(|&value| counts[value]).unwrap_or(0) as f64;
        let reach = (0..256)
            .filter(|&value| counts[value] > 0)
            .map(|value| value as f64 - blank)
            .max_by(|a, b| a.abs().total_cmp(&b.abs()))
            .unwrap_or(0.);
        let reach = if reach.abs() < 48. {
            light(colors::ink(theme)) as f64 - light(colors::paper(theme)) as f64
        } else {
            reach
        };
        let rgba = lights
            .into_iter()
            .flat_map(|value| {
                let Rgb(r, g, b) = back.mix(fore, (value as f64 - blank) / reach);
                [r, g, b, 255]
            })
            .collect();
        if let Some(image) = Image::new(Raster {
            width: right - left,
            height: bottom - top,
            rgba,
        }) {
            let at = PageRect {
                x: frame.x + left as f64 / sx,
                y: frame.y + top as f64 / sy,
                width: (right - left) as f64 / sx,
                height: (bottom - top) as f64 / sy,
            };
            unsafe {
                cairo::cairo_save(cr);
                cairo::cairo_rectangle(cr, at.x, at.y, at.width, at.height);
                cairo::cairo_clip(cr);
                image.draw(cr, at);
                cairo::cairo_restore(cr);
            }
        }
    }

    pub unsafe fn draw(&self, cr: *mut cairo::cairo_t, frame: PageRect) {
        unsafe {
            cairo::cairo_save(cr);
            cairo::cairo_translate(cr, frame.x, frame.y);
            cairo::cairo_scale(
                cr,
                frame.width / self.width as f64,
                frame.height / self.height as f64,
            );
            cairo::cairo_set_source_surface(cr, self.surface, 0., 0.);
            cairo::cairo_pattern_set_extend(cairo::cairo_get_source(cr), cairo::EXTEND_PAD);
            cairo::cairo_paint(cr);
            cairo::cairo_restore(cr);
        }
    }
}

impl Pdf {
    pub fn new(pages: Vec<Page>, mode: Mode) -> Self {
        let layout = Layout::new(&pages, 1.);
        let indices = pages.iter().map(|page| page.index).collect();
        let margins = Margins::new(mode, &pages);
        Self {
            pages,
            layout,
            cache: VecDeque::new(),
            bytes: 0,
            failed: Vec::new(),
            find: None,
            indices,
            glyphs: None,
            selection: None,
            margins,
            refused: HashSet::new(),
            needs_layout: false,
        }
    }

    pub fn change_margins(&mut self, mode: Mode, top: f64, height: f64) -> bool {
        if mode == self.margins.mode {
            return false;
        }
        self.margins
            .change(mode, &self.pages, self.layout.visible(top, height));
        self.refused.clear();
        self.needs_layout = true;
        true
    }

    pub fn measure(&self, top: f64, height: f64, required: bool) -> Option<usize> {
        let visible = self.layout.visible(top, height);
        if required && self.margins.ready(&self.pages, visible.clone()) {
            return None;
        }
        self.margins.next(&self.pages, visible)
    }

    pub fn measured(
        &mut self,
        page: usize,
        bounds: Option<PageContentBounds>,
        scrolling: bool,
    ) -> bool {
        let changed = self.margins.record(page, bounds, &self.pages, scrolling);
        self.needs_layout |= changed;
        changed
    }

    pub fn finish_scroll(&mut self) -> bool {
        let changed = self.margins.finish_scroll(&self.pages);
        self.needs_layout |= changed;
        changed
    }

    pub fn select_start(&mut self, x: f64, y: f64) {
        self.selection = self.layout.page_at(y).map(|slot| Selection {
            slot,
            start: self.layout.page_point(slot, (x, y)),
            end: None,
        });
    }

    pub fn select_end(&mut self, x: f64, y: f64) {
        if let Some(selection) = &mut self.selection {
            selection.end = Some(self.layout.page_point(selection.slot, (x, y)));
        }
    }

    pub fn text_needed(&self) -> Option<usize> {
        let page = self.layout.page(self.selection.as_ref()?.slot).index;
        (self
            .glyphs
            .as_ref()
            .is_none_or(|(cached, _)| *cached != page))
        .then_some(page)
    }

    fn selected(&self, slot: usize) -> Option<&[Glyph]> {
        let selected = self.selection.as_ref()?;
        let (page, glyphs) = self.glyphs.as_ref()?;
        if selected.slot != slot || *page != self.layout.page(slot).index {
            return None;
        }
        let range = selection::range(glyphs, selected.start, selected.end?)?;
        Some(&glyphs[range])
    }

    pub fn copy(&self) -> Option<String> {
        let glyphs = self.selected(self.selection.as_ref()?.slot)?;
        Some(selection::text(glyphs))
    }

    pub fn find_y(&self) -> Option<f64> {
        let find = self.find.as_ref()?;
        let (page, _) = find.current?;
        let slot = self.indices.binary_search(&page).ok()?;
        let rect = find.current_hit()?.rects.first()?;
        Some(self.layout.source_y(slot, rect.y))
    }

    /// Paints selected text and matches over the page, with the letters in their own color.
    unsafe fn marks(
        &self,
        cr: *mut cairo::cairo_t,
        slot: usize,
        image: &Image,
        frame: PageRect,
        theme: Theme,
        marks: &colors::Marks,
    ) {
        let page = self.layout.page(slot);
        let scale = frame.width / page.width;
        let recolor = |rects: &[PageRect], back, fore, outline: bool| {
            for rect in rects {
                let at = PageRect {
                    x: frame.x + rect.x * scale,
                    y: frame.y + rect.y * scale,
                    width: rect.width * scale,
                    height: rect.height * scale,
                };
                unsafe {
                    image.repaint(cr, frame, at, theme, back, fore);
                    if outline {
                        source(cr, colors::ink(theme));
                        cairo::cairo_set_line_width(cr, 2.);
                        cairo::cairo_rectangle(cr, at.x, at.y, at.width, at.height);
                        cairo::cairo_stroke(cr);
                    }
                }
            }
        };
        if let Some(glyphs) = self.selected(slot) {
            let lines = selection::line_rects(glyphs.iter().map(|glyph| PageRect {
                x: glyph.x,
                y: glyph.y,
                width: glyph.width,
                height: glyph.height,
            }));
            recolor(&lines, marks.select, marks.select_ink, false);
        }
        if let Some(find) = &self.find {
            for (index, hit) in find.on_page(page.index).iter().enumerate() {
                if find.current != Some((page.index, index)) {
                    let lines = selection::line_rects(hit.rects.iter().copied());
                    recolor(&lines, marks.select, marks.select_ink, false);
                }
            }
            if let Some((current, _)) = find.current
                && current == page.index
                && let Some(hit) = find.current_hit()
            {
                let lines = selection::line_rects(hit.rects.iter().copied());
                let paper = colors::paper(theme);
                recolor(&lines, marks.accent, paper, marks.outline_current);
            }
        }
    }

    pub fn resize(&mut self, width: f64, mut top: f64) -> (f64, f64) {
        if width != self.layout.width || self.needs_layout {
            self.needs_layout = false;
            let anchor = self
                .layout
                .anchor(top)
                .map(|(slot, _)| (slot, self.layout.page_point(slot, (0., top)).1));
            self.layout =
                Layout::with_crops(&self.pages, width, self.margins.width_fraction(), |page| {
                    if self.refused.contains(&page.index) {
                        margins::full(page)
                    } else {
                        self.margins.crop(page)
                    }
                });
            if let Some((slot, source)) = anchor {
                top = self.layout.source_y(slot, source);
            }
            self.failed.clear();
        }
        (top, self.layout.height)
    }

    pub fn validate_visible(&mut self, top: f64, height: f64, scale: f64, theme: Theme) -> bool {
        let (width, _, visible) = self.plan(top, height, scale);
        let mut refused = false;
        for slot in visible {
            let page = self.layout.page(slot);
            let key = RenderKey {
                page: page.index,
                width,
                theme,
            };
            if let Some(index) = render::cache_index(key, self.cache.iter().map(|(key, _)| *key)) {
                if !self.cache[index]
                    .1
                    .safe_crop(page, self.layout.crop(slot), theme)
                {
                    refused |= self.refused.insert(page.index);
                }
            }
        }
        self.needs_layout |= refused;
        refused
    }

    fn plan(&self, top: f64, height: f64, scale: f64) -> (u32, Range<usize>, Range<usize>) {
        let visible = self.layout.visible(top, height);
        let width = (self.layout.scale_width() * scale).ceil().max(1.) as u32;
        let (width, slots) = render::raster_plan(&self.layout, visible.clone(), width);
        (width, slots, visible)
    }

    pub fn next(
        &self,
        top: f64,
        height: f64,
        scale: f64,
        theme: Theme,
        visible_only: bool,
    ) -> Option<RenderKey> {
        if height <= 0. {
            return None;
        }
        let (width, slots, visible) = self.plan(top, height, scale);
        let slots = if visible_only { visible.clone() } else { slots };
        render::next(&self.layout, visible, slots, width, theme, |key| {
            !self.failed.contains(key) && !self.cache.iter().any(|(cached, _)| cached == key)
        })
    }

    fn old_visible(&self, old: Theme, width: u32, visible: Range<usize>) -> Vec<RenderKey> {
        visible
            .filter_map(|slot| {
                let key = RenderKey {
                    page: self.layout.page(slot).index,
                    width,
                    theme: old,
                };
                render::cache_index(key, self.cache.iter().map(|(key, _)| *key))
                    .map(|index| self.cache[index].0)
            })
            .collect()
    }

    pub fn can_stage(&self, top: f64, height: f64, scale: f64, old: Theme) -> bool {
        let (width, _, visible) = self.plan(top, height, scale);
        let old_keys = self.old_visible(old, width, visible.clone());
        let old_bytes = self
            .cache
            .iter()
            .filter(|(key, _)| old_keys.contains(key))
            .map(|(_, image)| image.bytes)
            .sum::<usize>();
        let new_bytes = visible
            .map(|slot| raster_bytes(self.layout.page(slot), width))
            .sum::<usize>();
        old_bytes.saturating_add(new_bytes) <= render::CACHE_BYTES
    }

    pub fn receive(
        &mut self,
        key: RenderKey,
        result: Result<Raster, OpenError>,
        top: f64,
        height: f64,
        scale: f64,
        theme: Theme,
        previous: Option<Theme>,
    ) {
        let (width, slots, visible) = self.plan(top, height, scale);
        let old_keys = previous
            .map(|old| self.old_visible(old, width, visible))
            .unwrap_or_default();
        let keep = |key| render::wanted(key, &self.layout, slots.clone(), width, theme);
        if !keep(key) {
            return;
        }
        let Some(image) = result.ok().and_then(Image::new) else {
            self.failed.push(key);
            return;
        };
        if render::reserve(
            &mut self.cache,
            &mut self.bytes,
            image.bytes,
            |(key, entry)| (*key, entry.bytes),
            |key| old_keys.contains(&key) || keep(key),
        ) {
            self.cache.push_back((key, image));
        } else {
            self.failed.push(key);
        }
    }

    pub unsafe fn draw(
        &self,
        cr: *mut cairo::cairo_t,
        width: f64,
        height: f64,
        top: f64,
        scale: f64,
        theme: Theme,
        marks: colors::Marks,
    ) {
        unsafe {
            let (pixels, _, visible) = self.plan(top, height, scale);
            for slot in visible {
                let page = self.layout.page(slot).index;
                let key = RenderKey {
                    page,
                    width: pixels,
                    theme,
                };
                let frame = self.layout.frame(slot);
                cairo::cairo_save(cr);
                cairo::cairo_rectangle(cr, 0., frame.y - top, width, frame.height);
                cairo::cairo_clip(cr);
                if let Some(index) =
                    render::cache_index(key, self.cache.iter().map(|(key, _)| *key))
                {
                    let image = &self.cache[index].1;
                    let safe =
                        image.safe_crop(self.layout.page(slot), self.layout.crop(slot), theme);
                    let mut image_frame = self.layout.image_frame(slot, safe);
                    image_frame.y -= top;
                    image.draw(cr, image_frame);
                    self.marks(cr, slot, image, image_frame, theme, &marks);
                } else if self.failed.contains(&key) {
                    source(cr, colors::ink(theme));
                    cairo::cairo_move_to(cr, 56., frame.y - top + 56.);
                    cairo::cairo_show_text(cr, c"This page can’t be read.".as_ptr());
                }
                cairo::cairo_restore(cr);
                if slot + 1 < self.layout.len() {
                    let gray = if theme == Theme::Dark {
                        61. / 255.
                    } else {
                        218. / 255.
                    };
                    let y = ((frame.y + frame.height - top) * scale).round() / scale;
                    cairo::cairo_set_source_rgb(cr, gray, gray, gray);
                    cairo::cairo_rectangle(
                        cr,
                        0.,
                        y,
                        (width * scale).ceil() / scale,
                        scale.floor().max(1.) / scale,
                    );
                    cairo::cairo_fill(cr);
                }
            }
        }
    }
}

unsafe fn source(cr: *mut cairo::cairo_t, Rgb(r, g, b): Rgb) {
    unsafe {
        cairo::cairo_set_source_rgb(
            cr,
            f64::from(r) / 255.,
            f64::from(g) / 255.,
            f64::from(b) / 255.,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_keeps_the_visible_pdf_source_point() {
        let pages = [0, 1, 2].map(|index| Page {
            index,
            width: 612.,
            height: 792.,
        });
        let mut pdf = Pdf::new(pages.to_vec(), Mode::Original);
        pdf.resize(680., 0.);
        let before = pdf.layout.source_y(1, 320.);
        let (after, _) = pdf.resize(441., before);
        let (slot, _) = pdf.layout.anchor(after).unwrap();
        assert_eq!(slot, 1);
        assert!((pdf.layout.page_point(slot, (0., after)).1 - 320.).abs() < 1e-9);
    }
}
