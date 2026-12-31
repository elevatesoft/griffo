use std::{
    collections::{HashSet, VecDeque},
    ops::Range,
};

use crate::{
    document::{Page, PageContentBounds, PageRect, Raster, Theme, raster_bytes},
    reader::{
        layout::Layout,
        margins::{self, Margins, Mode},
        render,
        worker::RenderKey,
    },
};

use super::{Grid, opposite};

pub(super) struct Pdf {
    pages: Vec<Page>,
    pub layout: Layout,
    zoom: f64,
    pan: f64,
    margins: Margins,
    refused_crops: HashSet<usize>,
    rasters: VecDeque<(RenderKey, Raster)>,
    bytes: usize,
    failed: Vec<RenderKey>,
}

struct Plan {
    visible: Range<usize>,
    slots: Range<usize>,
    width: u32,
}

impl Pdf {
    pub fn new(pages: Vec<Page>, grid: Grid, mode: Mode) -> Self {
        let layout = Layout::new(&pages, f64::from(grid.dip(grid.width).max(1.0)));
        let margins = Margins::new(mode, &pages);
        Self {
            pages,
            layout,
            zoom: 1.0,
            pan: 0.0,
            margins,
            refused_crops: HashSet::new(),
            rasters: VecDeque::new(),
            bytes: 0,
            failed: Vec::new(),
        }
    }

    pub fn zoom(&self) -> f64 {
        self.zoom
    }

    pub fn initial_height(&self) -> f32 {
        let first = self.pages[0];
        (680.0 * (first.height / first.width) as f32).round() + 32.0
    }

    pub fn resize(&mut self, grid: Grid, scroll: f32) -> f32 {
        let viewport = f64::from(grid.dip(grid.width).max(1.0));
        let width = viewport * self.zoom;
        if self.layout.width == width {
            return scroll;
        }
        self.pan = (self.pan * width / self.layout.width).clamp(0.0, (width - viewport).max(0.0));
        self.rebuild(width, scroll)
    }

    pub fn change_zoom(
        &mut self,
        grid: Grid,
        scroll: f32,
        factor: Option<f64>,
        x: f32,
        y: f32,
    ) -> f32 {
        let next = factor.map_or(1.0, |factor| (self.zoom * factor).clamp(0.5, 4.0));
        if !next.is_finite() || next == self.zoom {
            return scroll;
        }
        let viewport = f64::from(grid.dip(grid.width).max(1.0));
        let width = viewport * next;
        let anchor = f64::from(x - self.horizontal_offset(grid)) / self.layout.width;
        self.zoom = next;
        self.pan = (width * anchor - f64::from(x)).clamp(0.0, (width - viewport).max(0.0));
        (self.rebuild(width, scroll + y) - y).max(0.0)
    }

    pub fn horizontal_offset(&self, grid: Grid) -> f32 {
        let viewport = f64::from(grid.dip(grid.width));
        ((viewport - self.layout.width).max(0.0) * 0.5 - self.pan) as f32
    }

    pub fn pan_by(&mut self, grid: Grid, amount: f64) {
        let viewport = f64::from(grid.dip(grid.width));
        self.pan = (self.pan + amount).clamp(0.0, (self.layout.width - viewport).max(0.0));
    }

    pub fn change_margins(&mut self, mode: Mode, grid: Grid, scroll: f32) -> f32 {
        let visible = self.visible(grid, scroll);
        self.margins.change(mode, &self.pages, visible);
        self.refused_crops.clear();
        self.rebuild(self.layout.width, scroll)
    }

    pub fn next_margin(&self, grid: Grid, scroll: f32, required: bool) -> Option<usize> {
        let visible = self.visible(grid, scroll);
        if !required || !self.margins.ready(&self.pages, visible.clone()) {
            return self.margins.next(&self.pages, visible);
        }
        None
    }

    pub fn record_margin(
        &mut self,
        page: usize,
        bounds: Option<PageContentBounds>,
        scroll: f32,
        defer: bool,
    ) -> f32 {
        if self.margins.record(page, bounds, &self.pages, defer) {
            self.rebuild(self.layout.width, scroll)
        } else {
            scroll
        }
    }

    pub fn finish_scroll(&mut self, scroll: f32) -> f32 {
        if self.margins.finish_scroll(&self.pages) {
            self.rebuild(self.layout.width, scroll)
        } else {
            scroll
        }
    }

    fn check_crop(page: Page, crop: PageRect, theme: Theme, raster: &Raster) -> bool {
        crop == margins::full(page)
            || page.crop_is_clear(crop, (raster.width, raster.height), &raster.rgba, theme)
    }

    fn rebuild(&mut self, width: f64, scroll: f32) -> f32 {
        let at = f64::from(scroll);
        let anchor = self
            .layout
            .anchor(at)
            .map(|(slot, _)| (slot, self.layout.page_point(slot, (0.0, at)).1));
        for (key, raster) in &self.rasters {
            let page = self.pages[key.page];
            if !self.refused_crops.contains(&key.page)
                && !Self::check_crop(page, self.margins.crop(page), key.theme, raster)
            {
                self.refused_crops.insert(key.page);
            }
        }
        self.layout =
            Layout::with_crops(&self.pages, width, self.margins.width_fraction(), |page| {
                if self.refused_crops.contains(&page.index) {
                    margins::full(page)
                } else {
                    self.margins.crop(page)
                }
            });
        anchor.map_or(0.0, |(slot, source)| {
            self.layout.source_y(slot, source) as f32
        })
    }

    pub fn visible(&self, grid: Grid, scroll: f32) -> Range<usize> {
        self.layout.visible(
            f64::from(scroll),
            f64::from(grid.dip(grid.height - grid.px(32.0)).max(0.0)),
        )
    }

    fn plan(&self, grid: Grid, scroll: f32) -> Plan {
        let visible = self.visible(grid, scroll);
        let mut width = grid.px(self.layout.scale_width() as f32).max(1) as u32;
        loop {
            let (planned_width, slots) = render::raster_plan(&self.layout, visible.clone(), width);
            width = planned_width;
            let estimate = |range: Range<usize>| {
                range
                    .map(|slot| raster_bytes(self.layout.page(slot), width))
                    .sum::<usize>()
                    .saturating_mul(4)
            };
            let bytes = estimate(visible.clone());
            if width > 1 && bytes > render::CACHE_BYTES {
                let factor = (render::CACHE_BYTES as f64 / bytes as f64).sqrt().min(0.9);
                width = ((f64::from(width) * factor) as u32).max(1);
                continue;
            }
            let mut wanted = visible.clone();
            if wanted.end < slots.end
                && estimate(wanted.start..wanted.end + 1) <= render::CACHE_BYTES
            {
                wanted.end += 1;
            }
            if wanted.start > slots.start
                && estimate(wanted.start - 1..wanted.end) <= render::CACHE_BYTES
            {
                wanted.start -= 1;
            }
            return Plan {
                visible,
                slots: wanted,
                width,
            };
        }
    }

    pub fn next(&self, grid: Grid, scroll: f32, theme: Theme) -> Option<RenderKey> {
        let plan = self.plan(grid, scroll);
        let missing = |key: &RenderKey| {
            !self.failed.contains(key) && !self.rasters.iter().any(|(cached, _)| cached == key)
        };
        let next = |slots, theme| {
            render::next(
                &self.layout,
                plan.visible.clone(),
                slots,
                plan.width,
                theme,
                missing,
            )
        };
        next(plan.visible.clone(), theme)
            .or_else(|| next(plan.visible.clone(), opposite(theme)))
            .or_else(|| next(plan.slots.clone(), theme))
            .or_else(|| next(plan.slots.clone(), opposite(theme)))
    }

    pub fn complete(
        &mut self,
        grid: Grid,
        scroll: f32,
        key: RenderKey,
        raster: Option<Raster>,
    ) -> f32 {
        let plan = self.plan(grid, scroll);
        let layout = &self.layout;
        let wanted = |check: RenderKey| {
            render::wanted(check, layout, plan.slots.clone(), plan.width, check.theme)
        };
        self.failed.retain(|key| wanted(*key));
        if !wanted(key) {
            return scroll;
        }
        if let Some(raster) = raster
            && render::reserve(
                &mut self.rasters,
                &mut self.bytes,
                raster.rgba.len() * 2,
                |(key, raster)| (*key, raster.rgba.len() * 2),
                wanted,
            )
        {
            let page = self.pages[key.page];
            let refused = !self.refused_crops.contains(&key.page)
                && !Self::check_crop(page, self.layout.crop(key.page), key.theme, &raster);
            self.rasters.push_back((key, raster));
            if refused {
                self.refused_crops.insert(key.page);
                return self.rebuild(self.layout.width, scroll);
            }
        } else {
            self.failed.push(key);
        }
        scroll
    }

    pub fn theme_ready(&self, grid: Grid, scroll: f32, theme: Theme) -> bool {
        let plan = self.plan(grid, scroll);
        plan.visible.into_iter().all(|slot| {
            let page = self.layout.page(slot).index;
            let key = RenderKey {
                page,
                width: plan.width,
                theme,
            };
            self.failed.contains(&key)
                || render::cache_index(key, self.rasters.iter().map(|(key, _)| *key)).is_some()
        })
    }

    pub fn sources(&self, grid: Grid, scroll: f32) -> Vec<(RenderKey, &Raster)> {
        let plan = self.plan(grid, scroll);
        plan.visible
            .flat_map(|slot| {
                let page = self.layout.page(slot).index;
                [Theme::Light, Theme::Dark]
                    .into_iter()
                    .filter_map(move |theme| {
                        let key = RenderKey {
                            page,
                            width: plan.width,
                            theme,
                        };
                        let index =
                            render::cache_index(key, self.rasters.iter().map(|(key, _)| *key))?;
                        let (key, raster) = &self.rasters[index];
                        Some((*key, raster))
                    })
            })
            .collect()
    }

    pub fn raster(&self, key: RenderKey) -> Option<&Raster> {
        self.rasters
            .iter()
            .find(|(candidate, _)| *candidate == key)
            .map(|(_, raster)| raster)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_preserves_the_source_point_under_the_focal_pixel() {
        let grid = Grid {
            width: 680,
            height: 912,
            dpi: 96,
        };
        let pages = vec![Page {
            index: 0,
            width: 500.0,
            height: 700.0,
        }];
        let mut pdf = Pdf::new(pages, grid, Mode::Original);
        let (x, y, scroll) = (170.0, 244.0, 200.0);
        let point = |pdf: &Pdf, scroll| {
            pdf.layout.page_point(
                0,
                (
                    f64::from(x - pdf.horizontal_offset(grid)),
                    f64::from(scroll + y),
                ),
            )
        };
        let before = point(&pdf, scroll);
        let zoomed = pdf.change_zoom(grid, scroll, Some(1.25), x, y);
        assert_eq!(pdf.layout.width, 850.0);
        let after = point(&pdf, zoomed);
        assert!((before.0 - after.0).abs() < 0.001 && (before.1 - after.1).abs() < 0.001);

        let restored = pdf.change_zoom(grid, zoomed, None, x, y);
        assert_eq!(pdf.layout.width, 680.0);
        assert_eq!(pdf.horizontal_offset(grid), 0.0);
        assert!((restored - scroll).abs() < 0.001);

        let _ = pdf.change_zoom(grid, restored, Some(0.01), x, y);
        assert_eq!(pdf.layout.width, 340.0);
        assert_eq!(pdf.horizontal_offset(grid), 170.0);
        let _ = pdf.change_zoom(grid, 0.0, Some(100.0), x, y);
        assert_eq!(pdf.layout.width, 2720.0);
        pdf.pan_by(grid, f64::MAX);
        assert_eq!(pdf.horizontal_offset(grid), -2040.0);
    }
}
