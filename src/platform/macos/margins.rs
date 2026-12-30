use std::collections::{HashMap, HashSet};

use crate::document::{Page, PageContentBounds, PageRect};

use super::prefs;

const TOP_BOTTOM: f64 = 21.6;
const SIDES: f64 = 36.0;
const MIN_SIDE: f64 = 7.2;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Original,
    Vertical,
    All,
}

impl Mode {
    pub fn get() -> Self {
        match prefs::read("PageMargins").as_deref() {
            Some("vertical") => Self::Vertical,
            Some("all") => Self::All,
            _ => Self::Original,
        }
    }

    pub fn save(self) {
        prefs::write(
            "PageMargins",
            match self {
                Self::Original => "original",
                Self::Vertical => "vertical",
                Self::All => "all",
            },
        );
    }
}

pub(super) struct Margins {
    pub mode: Mode,
    measured: HashMap<usize, Option<PageContentBounds>>,
    active: HashSet<usize>,
    columns: Option<Columns>,
    sample: Vec<usize>,
}

#[derive(Clone, Copy)]
struct Columns {
    left: [f64; 2],
    fraction: f64,
}

impl Margins {
    pub fn new(pages: &[Page]) -> Self {
        let mode = if pages.is_empty() {
            Mode::Original
        } else {
            Mode::get()
        };
        Self::with_mode(mode, pages)
    }

    fn with_mode(mode: Mode, pages: &[Page]) -> Self {
        let mut this = Self {
            mode: Mode::Original,
            measured: HashMap::new(),
            active: HashSet::new(),
            columns: None,
            sample: Vec::new(),
        };
        this.change(mode, pages, 0..pages.len().min(2));
        this
    }

    pub fn change(&mut self, mode: Mode, pages: &[Page], visible: std::ops::Range<usize>) {
        self.mode = mode;
        self.active.extend(self.measured.keys().copied());
        if mode != Mode::All
            || self.columns.is_some()
            || !self.sample.is_empty()
            || pages.is_empty()
        {
            return;
        }
        self.sample = pages[visible].iter().map(|p| p.index).collect();
        let mut parity = [Vec::new(), Vec::new()];
        for page in pages {
            parity[page.index % 2].push(page.index);
        }
        for indices in parity {
            let count = indices.len().min(12);
            for n in 0..count {
                let page = indices[(2 * n + 1) * indices.len() / (2 * count)];
                if !self.sample.contains(&page) {
                    self.sample.push(page);
                }
            }
        }
        self.set_columns(pages);
    }

    pub fn next(&self, pages: &[Page], visible: std::ops::Range<usize>) -> Option<usize> {
        if self.mode == Mode::Original {
            return None;
        }
        let start = visible.start.saturating_sub(1);
        let end = visible.end;
        pages[visible]
            .iter()
            .map(|p| p.index)
            .chain(
                self.sample
                    .iter()
                    .copied()
                    .filter(|_| self.mode == Mode::All),
            )
            .chain(pages[end..].iter().take(4).map(|p| p.index))
            .chain(pages.get(start).map(|p| p.index))
            .find(|p| !self.measured.contains_key(p))
    }

    pub fn ready(&self, pages: &[Page], visible: std::ops::Range<usize>) -> bool {
        self.mode == Mode::Original
            || (self.mode != Mode::All || self.sample.is_empty() || self.columns.is_some())
                && pages[visible]
                    .iter()
                    .all(|p| self.active.contains(&p.index))
    }

    pub fn record(
        &mut self,
        index: usize,
        bounds: Option<PageContentBounds>,
        pages: &[Page],
        defer: bool,
    ) -> bool {
        self.measured.insert(index, bounds);
        if defer || self.mode == Mode::Original {
            return false;
        }
        let added = self.active.insert(index);
        self.set_columns(pages) || added
    }

    pub fn finish_scroll(&mut self, pages: &[Page]) -> bool {
        if self.mode == Mode::Original {
            return false;
        }
        let before = self.active.len();
        self.active.extend(self.measured.keys().copied());
        self.set_columns(pages) || self.active.len() != before
    }

    pub fn width_fraction(&self) -> f64 {
        if self.mode == Mode::All {
            self.columns.map_or(1.0, |c| c.fraction)
        } else {
            1.0
        }
    }

    pub fn crop(&self, page: Page) -> PageRect {
        let whole = full(page);
        if self.mode == Mode::Original || !self.active.contains(&page.index) {
            return whole;
        }
        let Some(bounds) = self.measured.get(&page.index).copied().flatten() else {
            return whole;
        };
        if bounds.all_sides == whole && !bounds.blank {
            return whole;
        }
        let (y, height) = if bounds.blank {
            (0.0, page.height.min(TOP_BOTTOM * 2.0))
        } else {
            let y = (bounds.visible.y - TOP_BOTTOM).max(0.0);
            let end = (bounds.visible.y + bounds.visible.height + TOP_BOTTOM).min(page.height);
            (y, end - y)
        };
        let vertical = PageRect { y, height, ..whole };
        let Some(columns) = self.columns.filter(|_| self.mode == Mode::All) else {
            return vertical;
        };
        let width = page.width * columns.fraction;
        let x = (columns.left[page.index % 2] * page.width)
            .min(page.width - width)
            .max(0.0);
        if !bounds.blank
            && (bounds.visible.x < x + MIN_SIDE.min(bounds.visible.x)
                || bounds.visible.x + bounds.visible.width
                    > x + width
                        - MIN_SIDE.min(page.width - bounds.visible.x - bounds.visible.width))
        {
            whole
        } else {
            PageRect {
                x,
                width,
                ..vertical
            }
        }
    }

    fn set_columns(&mut self, pages: &[Page]) -> bool {
        if self.mode != Mode::All
            || self.columns.is_some()
            || self.sample.is_empty()
            || !self.sample.iter().all(|p| self.measured.contains_key(p))
        {
            return false;
        }
        let mut margins = [[Vec::new(), Vec::new()], [Vec::new(), Vec::new()]];
        for page in pages
            .iter()
            .copied()
            .filter(|p| self.sample.contains(&p.index))
        {
            if let Some(b) =
                self.measured[&page.index].filter(|b| !b.blank && b.all_sides != full(page))
            {
                let b = b.visible;
                let parity = &mut margins[page.index % 2];
                parity[0].push((b.x - SIDES).max(0.0) / page.width);
                parity[1].push((page.width - b.x - b.width - SIDES).max(0.0) / page.width);
            }
        }
        let mut cut = [None; 2];
        for (index, pair) in margins.iter_mut().enumerate() {
            if !pair[0].is_empty() {
                cut[index] = Some(pair.each_mut().map(|side| {
                    side.sort_by(f64::total_cmp);
                    side[side.len() / 10]
                }));
            }
        }
        let [odd, even] = cut;
        let odd = odd.or(even).unwrap_or_default();
        let even = even.unwrap_or(odd);
        self.columns = Some(Columns {
            left: [odd[0], even[0]],
            fraction: 1.0 - (odd[0] + odd[1]).min(even[0] + even[1]),
        });
        true
    }
}

pub(super) fn full(page: Page) -> PageRect {
    PageRect {
        x: 0.0,
        y: 0.0,
        width: page.width,
        height: page.height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(index: usize) -> Page {
        Page {
            index,
            width: 612.0,
            height: 792.0,
        }
    }

    fn ink(page: Page, left: f64, right: f64) -> PageContentBounds {
        let top_bottom = PageRect {
            y: 100.0,
            height: 600.0,
            ..full(page)
        };
        let all_sides = PageRect {
            x: left,
            width: page.width - left - right,
            ..top_bottom
        };
        PageContentBounds {
            all_sides,
            top_bottom,
            visible: all_sides,
            blank: false,
        }
    }

    #[test]
    fn original_does_not_schedule_bounds_and_vertical_keeps_width() {
        let pages = [page(0), page(1)];
        let mut trim = Margins::with_mode(Mode::Original, &pages);
        assert!(trim.ready(&pages, 0..1));
        assert_eq!(trim.next(&pages, 0..1), None);
        assert!(trim.sample.is_empty());
        assert_eq!(trim.crop(pages[0]), full(pages[0]));

        trim.change(Mode::Vertical, &pages, 0..1);
        assert_eq!(trim.next(&pages, 0..1), Some(0));
        assert!(!trim.record(0, Some(ink(pages[0], 80.0, 72.0)), &pages, true));
        assert_eq!(trim.crop(pages[0]), full(pages[0]));
        assert!(trim.finish_scroll(&pages));
        let crop = trim.crop(pages[0]);
        assert_eq!(crop.width, 612.0);
        assert_eq!(crop.x, 0.0);
        assert!((crop.y - 78.4).abs() < 1e-8);
        assert!((crop.height - 643.2).abs() < 1e-8);
        assert_eq!(trim.width_fraction(), 1.0);
    }

    #[test]
    fn all_sides_samples_each_group_interior_in_addition_to_visible_pages() {
        let pages: Vec<_> = (0..480).map(page).collect();
        let trim = Margins::with_mode(Mode::All, &pages);
        let expected = [0, 1]
            .into_iter()
            .chain((0..2).flat_map(|parity| (0..12).map(move |n| 20 + 40 * n + parity)))
            .collect::<Vec<_>>();
        assert_eq!(trim.sample, expected);
    }

    #[test]
    fn all_sides_fixes_width_by_original_parity_and_keeps_exceptions_whole() {
        let pages: Vec<_> = (0..48).map(page).collect();
        let mut trim = Margins::with_mode(Mode::All, &pages);
        assert!(trim.sample.len() <= 26);
        assert!(trim.sample.iter().filter(|&&idx| idx % 2 == 1).count() >= 12);
        for idx in trim.sample.clone() {
            let (left, right) = if idx % 2 == 0 {
                (80.0, 72.0)
            } else {
                (72.0, 80.0)
            };
            trim.record(idx, Some(ink(pages[idx], left, right)), &pages, false);
        }
        assert!(trim.ready(&pages, 0..2));
        assert!((trim.width_fraction() * 612.0 - 532.0).abs() < 1e-8);
        assert!((trim.crop(pages[0]).x - 44.0).abs() < 1e-8);
        assert!((trim.crop(pages[1]).x - 36.0).abs() < 1e-8);

        let wide = pages[2];
        trim.record(wide.index, Some(ink(wide, 5.0, 5.0)), &pages, false);
        assert_eq!(trim.crop(wide), full(wide));
        let edge = pages[3];
        let full_bounds = PageContentBounds {
            all_sides: full(edge),
            top_bottom: full(edge),
            visible: full(edge),
            blank: false,
        };
        trim.record(edge.index, Some(full_bounds), &pages, false);
        assert_eq!(trim.crop(edge), full(edge));
        let blank = pages[4];
        trim.record(
            blank.index,
            Some(PageContentBounds {
                blank: true,
                ..full_bounds
            }),
            &pages,
            false,
        );
        assert!((trim.crop(blank).height - 43.2).abs() < 1e-8);
        assert!((trim.width_fraction() * 612.0 - 532.0).abs() < 1e-8);
    }
}
