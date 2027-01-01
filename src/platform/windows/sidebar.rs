use std::{
    collections::{HashSet, VecDeque},
    ops::Range,
    time::Instant,
};

use windows::{
    Win32::Graphics::DirectWrite::{
        DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_TEXT_METRICS,
        DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING_WRAP, IDWriteFactory, IDWriteTextFormat,
        IDWriteTextLayout,
    },
    core::Result,
};

use crate::{
    document::{OutlineEntry, Page, Raster, Theme},
    outline::Outline,
    reader::{motion::Spring, render::THUMB_CACHE, sidebar::PagesSelection, worker::RenderKey},
};

use super::Grid;

pub(super) const WIDTH: f32 = 240.0;
const PAGE_TOP: f32 = 72.0;
const THUMB_WIDTH: f32 = 152.0;
const THUMB_HEIGHT: f32 = 196.0;
const ROW_HEIGHT: f32 = 235.0;
pub(super) const FOOTER: f32 = 72.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    Pages,
    Contents,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Hit {
    Tab(Tab),
    Page(usize),
    Outline(usize),
    Undo,
}

pub(super) struct Row {
    pub entry: usize,
    pub slot: Option<usize>,
    pub active: bool,
    pub number: Option<String>,
    pub title: IDWriteTextLayout,
    pub label: String,
    pub x: f32,
    pub label_x: f32,
    pub y: f32,
    pub padding: f32,
    pub height: f32,
}

#[derive(Default)]
pub(super) struct Sidebar {
    pub tab: Option<Tab>,
    pub remembered: Option<Tab>,
    pub pages: PagesSelection,
    pub hover: Option<Hit>,
    pub deletable: bool,
    pub over: bool,
    pub pressed: Option<(Option<usize>, bool)>,
    pub pointer: Option<(f32, f32)>,
    pub quiet: Option<Instant>,
    pub footer: Spring,
    pub deleted: usize,
    hover_amount: f64,
    leaving: Option<(Hit, f64)>,
    pub moving_width: Option<f32>,
    pub focused: bool,
    pub page_scroll: f32,
    pub outline_scroll: f32,
    pub rows: Vec<Row>,
    outline: Option<Outline>,
    outline_current: Option<Option<usize>>,
    outline_width: f32,
    thumbs: VecDeque<(RenderKey, Raster)>,
    failed: HashSet<(usize, u32, bool)>,
}

impl Sidebar {
    pub fn width(&self, grid: Grid) -> f32 {
        self.tab.map_or(0.0, |_| {
            self.moving_width
                .unwrap_or(WIDTH)
                .min(self.content_width(grid))
        })
    }

    pub fn content_width(&self, grid: Grid) -> f32 {
        WIDTH.min((grid.dip(grid.width) - 120.0).max(0.0))
    }

    pub fn body_grid(&self, grid: Grid) -> Grid {
        Grid {
            width: grid.width - grid.px(self.width(grid)),
            ..grid
        }
    }

    pub fn set_tab(&mut self, tab: Option<Tab>) {
        self.tab = tab;
        self.hover = None;
        self.hover_amount = 0.0;
        self.leaving = None;
        if let Some(tab) = tab {
            self.remembered = Some(tab);
        } else {
            self.focused = false;
        }
    }

    pub fn set_hover(&mut self, hit: Option<Hit>) {
        if self.hover == hit {
            return;
        }
        let amount = self
            .leaving
            .filter(|(old, _)| Some(*old) == hit)
            .map_or(0.0, |(_, amount)| amount);
        self.leaving = self
            .hover
            .zip(Some(self.hover_amount))
            .filter(|(_, amount)| *amount > 0.0);
        self.hover = hit;
        self.hover_amount = amount;
    }

    pub fn reopened(self, slot_of: impl Fn(usize) -> Option<usize>) -> Self {
        let thumbs = self
            .thumbs
            .into_iter()
            .filter_map(|(key, raster)| {
                let page = slot_of(key.page)?;
                Some((RenderKey { page, ..key }, raster))
            })
            .collect();
        Self {
            thumbs,
            tab: self.tab,
            remembered: self.remembered,
            moving_width: self.moving_width,
            focused: self.focused,
            page_scroll: self.page_scroll,
            footer: self.footer,
            deleted: self.deleted,
            pointer: self.pointer,
            quiet: Some(Instant::now()),
            ..Self::default()
        }
    }

    pub fn quiet(&mut self) {
        self.quiet = Some(Instant::now());
        self.hover = None;
        self.leaving = None;
        self.over = false;
    }

    pub fn moved(&mut self, at: (f32, f32)) -> bool {
        if self.quiet.is_some() && self.pointer == Some(at) {
            return false;
        }
        self.quiet = None;
        self.pointer = Some(at);
        true
    }

    pub fn delete_label(&self, slot: usize, count: usize) -> Option<String> {
        let targets = self.pages.targets(slot).len();
        (self.deletable && slot < count && targets < count).then(|| {
            if targets == 1 {
                "Delete page".into()
            } else {
                format!("Delete {targets} pages")
            }
        })
    }

    pub fn icon_alpha(&self, slot: usize, count: usize) -> f64 {
        if self.delete_label(slot, count).is_some() {
            self.hover_alpha(Hit::Page(slot))
        } else {
            0.0
        }
    }

    pub fn icon_center(&self, grid: Grid, slot: usize, page: Page, number: f32) -> (f32, f32) {
        let (.., bottom) = self.thumb_bounds(grid, slot, page);
        (
            grid.snap((self.content_width(grid) + number + 26.0) / 2.0 - 10.0),
            grid.snap(bottom + 13.0),
        )
    }

    pub fn footer_height(&self) -> f32 {
        (self.footer.at as f32).round()
    }

    pub fn inside(&self, grid: Grid, (x, y): (f32, f32)) -> (f32, f32) {
        (x + self.content_width(grid) - self.width(grid), y)
    }

    pub fn page_area(&self, grid: Grid, (x, y): (f32, f32), count: usize) -> Option<usize> {
        if self.tab != Some(Tab::Pages)
            || !(0.0..self.width(grid)).contains(&x)
            || !(PAGE_TOP - 8.0..grid.dip(grid.height) - self.footer_height()).contains(&y)
        {
            return None;
        }
        let slot = ((y + self.page_scroll - PAGE_TOP + 8.0) / ROW_HEIGHT) as usize;
        (slot < count).then_some(slot)
    }

    pub fn advance_hover(&mut self, seconds: f64) -> bool {
        let delta = seconds / 0.1;
        use crate::reader::motion::toward;
        self.hover_amount = toward(
            self.hover_amount,
            if self.hover.is_some() { 1.0 } else { 0.0 },
            delta,
        );
        self.leaving = self
            .leaving
            .map(|(hit, amount)| (hit, toward(amount, 0.0, delta)))
            .filter(|(_, amount)| *amount > 0.0);
        self.hover_moving()
    }

    pub fn hover_moving(&self) -> bool {
        self.leaving.is_some() || self.hover.is_some() && self.hover_amount < 1.0
    }

    pub fn hover_alpha(&self, hit: Hit) -> f64 {
        if self.hover == Some(hit) {
            self.hover_amount
        } else {
            self.leaving
                .filter(|(old, _)| *old == hit)
                .map_or(0.0, |(_, amount)| amount)
        }
    }

    pub fn set_outline(&mut self, entries: Vec<OutlineEntry>) {
        self.outline = Some(Outline::new(entries));
        self.outline_current = None;
        self.rows.clear();
        self.outline_scroll = 0.0;
    }

    pub fn forget_outline(&mut self) {
        self.outline = None;
    }

    pub fn has_outline(&self) -> bool {
        self.outline
            .as_ref()
            .is_some_and(|outline| !outline.is_empty())
    }

    pub fn outline_known(&self) -> bool {
        self.outline.is_some()
    }

    pub fn invalidate_outline_layout(&mut self) {
        self.outline_current = None;
    }

    pub fn contents_top(pdf: bool) -> f32 {
        if pdf { 72.0 } else { 48.0 }
    }

    pub fn prepare_outline(
        &mut self,
        factory: &IDWriteFactory,
        format: &IDWriteTextFormat,
        grid: Grid,
        current: usize,
        pdf: bool,
        slot_of: impl Fn(usize) -> Option<usize>,
    ) -> Result<()> {
        if self.tab != Some(Tab::Contents) {
            return Ok(());
        }
        let Some(outline) = &self.outline else {
            return Ok(());
        };
        let current = outline.at_page(current, &slot_of);
        let size = (self.content_width(grid) - 40.0).max(1.0);
        if self.outline_current != Some(current) || self.outline_width != size {
            let mut top = 0.0;
            let mut rows = Vec::new();
            for row in outline.rows(current, &slot_of) {
                let active = Some(row.entry) == current;
                let x = 20.0 + (row.level.min(5) as f32) * 24.0;
                let label_x = x + if row.number.is_none() {
                    0.0
                } else if row.level == 0 {
                    24.0
                } else {
                    36.0
                };
                let padding = if rows.is_empty() { 0.0 } else { 3.0 };
                if row.part && !rows.is_empty() {
                    top += 11.0;
                }
                let title_text = if row.part && !row.title.starts_with("Part ") {
                    format!("Part {}", row.title)
                } else {
                    row.title
                };
                let encoded: Vec<_> = title_text.encode_utf16().collect();
                let title = unsafe {
                    let title = factory.CreateTextLayout(
                        &encoded,
                        format,
                        (20.0 + size - label_x).max(1.0),
                        2_000.0,
                    )?;
                    title.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
                    title.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, 20.0, 15.0)?;
                    if active {
                        title.SetFontWeight(
                            DWRITE_FONT_WEIGHT_SEMI_BOLD,
                            DWRITE_TEXT_RANGE {
                                startPosition: 0,
                                length: encoded.len() as u32,
                            },
                        )?;
                    }
                    title
                };
                let mut metrics = DWRITE_TEXT_METRICS::default();
                unsafe { title.GetMetrics(&mut metrics)? };
                let height = padding + 3.0 + metrics.height.max(20.0);
                rows.push(Row {
                    entry: row.entry,
                    slot: row.slot,
                    active,
                    number: row.number,
                    title,
                    label: title_text,
                    x,
                    label_x,
                    y: top,
                    padding,
                    height,
                });
                top += height;
            }
            self.rows = rows;
            self.outline_current = Some(current);
            self.outline_width = size;
        }
        let available = grid.dip(grid.height) - Self::contents_top(pdf) - self.footer_height();
        self.outline_scroll = self
            .outline_scroll
            .clamp(0.0, self.outline_limit(available));
        Ok(())
    }

    fn outline_limit(&self, available: f32) -> f32 {
        (self.rows.last().map_or(0.0, |r| r.y + r.height) - available).max(0.0)
    }

    pub fn follow_page(&mut self, page: usize, grid: Grid, count: usize) {
        let previous = self.pages.current;
        self.pages.current = page;
        if previous != page && !self.visible(grid, count).contains(&page) {
            self.show_page(grid, count);
        }
    }

    pub fn show_page(&mut self, grid: Grid, count: usize) {
        if !self.visible(grid, count).contains(&self.pages.current) {
            self.page_scroll = (self.pages.current.saturating_sub(2) as f32 * ROW_HEIGHT)
                .min(self.page_limit(grid, count));
        }
    }

    fn page_limit(&self, grid: Grid, count: usize) -> f32 {
        (PAGE_TOP + count as f32 * ROW_HEIGHT + self.footer_height() - grid.dip(grid.height))
            .max(0.0)
    }

    pub fn scroll_pages(&mut self, delta: f32, grid: Grid, count: usize) {
        self.page_scroll = (self.page_scroll + delta).clamp(0.0, self.page_limit(grid, count));
    }

    pub fn scroll(&mut self, delta: f32, grid: Grid, count: usize, pdf: bool) {
        match self.tab {
            Some(Tab::Pages) => self.scroll_pages(delta, grid, count),
            Some(Tab::Contents) => {
                let available =
                    grid.dip(grid.height) - Self::contents_top(pdf) - self.footer_height();
                self.outline_scroll =
                    (self.outline_scroll + delta).clamp(0.0, self.outline_limit(available));
            }
            None => {}
        }
    }

    pub fn visible(&self, grid: Grid, count: usize) -> Range<usize> {
        let first = (self.page_scroll / ROW_HEIGHT).floor() as usize;
        let end =
            ((self.page_scroll + grid.dip(grid.height) - PAGE_TOP) / ROW_HEIGHT).ceil() as usize;
        first.min(count)..end.max(first).min(count)
    }

    pub fn thumb_bounds(&self, grid: Grid, slot: usize, page: Page) -> (f32, f32, f32, f32) {
        let wide = THUMB_WIDTH.min((self.content_width(grid) - 24.0).max(1.0));
        let factor = (f64::from(wide) / page.width).min(f64::from(THUMB_HEIGHT) / page.height);
        let width = (page.width * factor) as f32;
        let height = (page.height * factor) as f32;
        let left = (self.content_width(grid) - width) / 2.0;
        let top = PAGE_TOP + slot as f32 * ROW_HEIGHT - self.page_scroll;
        (left, top, left + width, top + height)
    }

    fn key(&self, grid: Grid, slot: usize, page: Page, theme: Theme) -> RenderKey {
        let (left, _, right, _) = self.thumb_bounds(grid, slot, page);
        RenderKey {
            page: page.index,
            theme,
            width: grid.px(right - left).max(1) as u32,
        }
    }

    pub fn next_thumbnail(
        &self,
        grid: Grid,
        count: usize,
        page: impl Fn(usize) -> Page,
        theme: Theme,
    ) -> Option<RenderKey> {
        if self.tab != Some(Tab::Pages) {
            return None;
        }
        let visible = self.visible(grid, count);
        [theme, super::opposite(theme)]
            .into_iter()
            .flat_map(|theme| visible.clone().map(move |slot| (theme, slot)))
            .map(|(theme, slot)| self.key(grid, slot, page(slot), theme))
            .find(|key| {
                !self
                    .failed
                    .contains(&(key.page, key.width, key.theme == Theme::Dark))
                    && !self.thumbs.iter().any(|(existing, _)| existing == key)
            })
    }

    pub fn complete_thumbnail(&mut self, key: RenderKey, raster: Option<Raster>) {
        if let Some(raster) = raster {
            if self.thumbs.len() == THUMB_CACHE {
                self.thumbs.pop_front();
            }
            self.thumbs.push_back((key, raster));
        } else {
            self.failed
                .insert((key.page, key.width, key.theme == Theme::Dark));
        }
    }

    pub fn thumbnails(
        &self,
        grid: Grid,
        count: usize,
        page: impl Fn(usize) -> Page,
    ) -> Vec<(RenderKey, &Raster)> {
        if self.tab != Some(Tab::Pages) {
            return Vec::new();
        }
        self.visible(grid, count)
            .flat_map(|slot| {
                let page = page(slot);
                [Theme::Light, Theme::Dark]
                    .into_iter()
                    .filter_map(move |theme| {
                        let key = self.key(grid, slot, page, theme);
                        let index = crate::reader::render::cache_index(
                            key,
                            self.thumbs.iter().map(|(key, _)| *key),
                        )?;
                        let (key, raster) = &self.thumbs[index];
                        Some((*key, raster))
                    })
            })
            .collect()
    }

    pub fn hit(&self, grid: Grid, (x, y): (f32, f32), count: usize, pdf: bool) -> Option<Hit> {
        if x >= self.width(grid) || y < 32.0 {
            return None;
        }
        let area = self.page_area(grid, (x, y), count);
        let (x, _) = self.inside(grid, (x, y));
        let tab = self.tab?;
        let foot = y - (grid.dip(grid.height) - self.footer_height());
        if foot >= 0.0 {
            return ((30.0..58.0).contains(&foot) && (12.0..64.0).contains(&x))
                .then_some(Hit::Undo);
        }
        if pdf && (36.0..60.0).contains(&y) {
            return if (14.0..68.0).contains(&x) {
                Some(Hit::Tab(Tab::Pages))
            } else if self.has_outline() && (68.0..145.0).contains(&x) {
                Some(Hit::Tab(Tab::Contents))
            } else {
                None
            };
        }
        match tab {
            Tab::Pages => {
                let within = (y + self.page_scroll - PAGE_TOP + 8.0) % ROW_HEIGHT;
                area.filter(|_| {
                    within <= 229.0 && (36.0..self.content_width(grid) - 36.0).contains(&x)
                })
                .map(Hit::Page)
            }
            Tab::Contents if y >= Self::contents_top(pdf) => {
                let y = y + self.outline_scroll - Self::contents_top(pdf);
                let index = self.rows.partition_point(|row| row.y + row.height <= y);
                self.rows
                    .get(index)
                    .filter(|row| row.y <= y && row.slot.is_some())
                    .map(|_| Hit::Outline(index))
            }
            _ => None,
        }
    }
}
