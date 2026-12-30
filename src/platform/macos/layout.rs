use objc2_app_kit::NSView;
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::document::{Page, PageRect};

use super::margins;

pub(super) fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}

pub(super) fn pixel_bounds(view: &NSView) -> NSRect {
    view.convertRectFromBacking(enclosing_pixels(view.convertRectToBacking(view.bounds())))
}

fn enclosing_pixels(backing: NSRect) -> NSRect {
    let x = backing.origin.x.floor();
    let y = backing.origin.y.floor();
    rect(
        x,
        y,
        (backing.origin.x + backing.size.width).ceil() - x,
        (backing.origin.y + backing.size.height).ceil() - y,
    )
}

#[test]
fn reveal_and_reader_bounds_cover_every_backing_pixel() {
    let whole = rect(0.0, 0.0, 160.0, 130.0);
    assert_eq!(enclosing_pixels(whole), whole);
    assert_eq!(
        enclosing_pixels(rect(0.0, 0.0, 80.25, 65.75)),
        rect(0.0, 0.0, 81.0, 66.0),
    );
    assert_eq!(
        enclosing_pixels(rect(0.0, 0.0, 160.5, 131.5)),
        rect(0.0, 0.0, 161.0, 132.0),
    );
    assert_eq!(
        enclosing_pixels(rect(-0.5, -0.25, 161.0, 131.5)),
        rect(-1.0, -1.0, 162.0, 133.0),
    );
}

pub(super) fn fit(page: Page, available: NSSize) -> NSSize {
    let minimum_width = available.width.min(220.0);
    let factor = (available.width / page.width).min(available.height / page.height);
    let width = (page.width * factor).max(minimum_width);
    let height =
        (width * page.height / page.width).clamp(64.0_f64.min(available.height), available.height);
    NSSize::new(width, height)
}

pub(super) struct Layout {
    pub width: f64,
    pub height: f64,
    slots: Vec<Slot>,
    raster_width: f64,
}

struct Slot {
    pub page: Page,
    pub top: f64,
    pub height: f64,
    crop: PageRect,
    scale: f64,
}

impl Layout {
    pub fn new(pages: &[Page], width: f64) -> Self {
        Self::with_crops(pages, width, 1.0, margins::full)
    }

    pub fn with_crops(
        pages: &[Page],
        width: f64,
        fraction: f64,
        crop: impl Fn(Page) -> PageRect,
    ) -> Self {
        let mut top = 0.0;
        let slots = pages
            .iter()
            .map(|&page| {
                let crop = crop(page);
                let scale = if crop.width == page.width {
                    width / page.width
                } else {
                    width / (page.width * fraction)
                };
                let height = scale * crop.height;
                let slot = Slot {
                    page,
                    top,
                    height,
                    crop,
                    scale,
                };
                top += height + 1.0;
                slot
            })
            .collect::<Vec<_>>();
        Self {
            width,
            height: (top - 1.0).max(0.0),
            slots,
            raster_width: width / fraction,
        }
    }

    pub fn visible(&self, bounds: NSRect) -> std::ops::Range<usize> {
        let first = self
            .slots
            .partition_point(|slot| slot.top + slot.height <= bounds.origin.y);
        let end = self
            .slots
            .partition_point(|slot| slot.top < bounds.origin.y + bounds.size.height);
        first..end.max(first)
    }

    pub fn page_at(&self, y: f64) -> Option<usize> {
        self.visible(rect(0.0, y, self.width, 0.001)).next()
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn page(&self, slot: usize) -> Page {
        self.slots[slot].page
    }

    pub fn frame(&self, slot: usize) -> NSRect {
        let slot = &self.slots[slot];
        rect(0.0, slot.top, self.width, slot.height)
    }

    pub fn page_point(&self, slot: usize, at: NSPoint) -> NSPoint {
        let slot = &self.slots[slot];
        NSPoint::new(
            slot.crop.x + at.x / slot.scale,
            slot.crop.y + (at.y - slot.top) / slot.scale,
        )
    }

    pub fn crop(&self, slot: usize) -> PageRect {
        self.slots[slot].crop
    }

    pub fn image_frame(&self, slot: usize, safe: bool) -> NSRect {
        let s = &self.slots[slot];
        if !safe {
            let scale = (self.width / s.page.width).min(s.height / s.page.height);
            let wide = s.page.width * scale;
            return rect(
                (self.width - wide) / 2.0,
                s.top,
                wide,
                s.page.height * scale,
            );
        }
        rect(
            -s.crop.x * s.scale,
            s.top - s.crop.y * s.scale,
            s.page.width * s.scale,
            s.page.height * s.scale,
        )
    }

    pub fn source_y(&self, slot: usize, y: f64) -> f64 {
        let s = &self.slots[slot];
        s.top + ((y - s.crop.y) * s.scale).clamp(0.0, s.height)
    }

    pub fn scale_width(&self) -> f64 {
        self.raster_width
    }

    pub fn anchor(&self, y: f64) -> Option<(usize, f64)> {
        let index = self
            .slots
            .partition_point(|slot| slot.top <= y)
            .saturating_sub(1);
        let slot = self.slots.get(index)?;
        Some((index, ((y - slot.top) / slot.height).clamp(0.0, 1.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_either_axis_without_distorting_page() {
        let page = Page {
            index: 2,
            width: 300.0,
            height: 600.0,
        };
        assert_eq!(fit(page, NSSize::new(900., 600.)), NSSize::new(300., 600.));
        assert_eq!(fit(page, NSSize::new(150., 900.)), NSSize::new(150., 300.));
    }

    #[test]
    fn trimmed_slots_keep_source_points_and_fit_wide_pages() {
        let pages = [
            Page {
                index: 0,
                width: 600.0,
                height: 800.0,
            },
            Page {
                index: 1,
                width: 600.0,
                height: 800.0,
            },
        ];
        let crop = PageRect {
            x: 50.0,
            y: 100.0,
            width: 480.0,
            height: 600.0,
        };
        let layout = Layout::with_crops(&pages, 480.0, 0.8, |page| {
            if page.index == 0 {
                crop
            } else {
                margins::full(page)
            }
        });
        assert_eq!(layout.scale_width(), 600.0);
        assert_eq!(
            layout.page_point(0, NSPoint::new(0.0, 0.0)),
            NSPoint::new(50.0, 100.0)
        );
        assert_eq!(layout.source_y(0, 200.0), 100.0);
        assert_eq!(
            layout.image_frame(0, true),
            rect(-50.0, -100.0, 600.0, 800.0)
        );
        assert_eq!(layout.image_frame(0, false), rect(15.0, 0.0, 450.0, 600.0));
        assert_eq!(layout.frame(1), rect(0.0, 601.0, 480.0, 640.0));
        assert_eq!(layout.image_frame(1, true), layout.frame(1));
    }

    #[test]
    fn visible_slots_use_view_order_and_hit_test_gaps() {
        let layout = Layout::new(
            &[
                Page {
                    index: 2,
                    width: 200.,
                    height: 400.,
                },
                Page {
                    index: 0,
                    width: 200.,
                    height: 200.,
                },
            ],
            100.,
        );
        assert_eq!(layout.frame(1), rect(0., 201., 100., 100.));
        assert_eq!(layout.page(0).index, 2);
        assert_eq!(layout.visible(rect(0., 180., 100., 50.)), 0..2);
        assert_eq!(layout.page_at(200.5), None);
        assert_eq!(layout.page_at(201.0), Some(1));
    }

    #[test]
    fn anchor_keeps_the_same_page_fraction_after_resize() {
        let pages = [
            Page {
                index: 2,
                width: 200.,
                height: 400.,
            },
            Page {
                index: 0,
                width: 100.,
                height: 100.,
            },
        ];
        let before = Layout::new(&pages, 200.);
        let after = Layout::new(&pages, 400.);
        let (slot, fraction) = before.anchor(501.).unwrap();
        let frame = after.frame(slot);
        assert_eq!((slot, fraction), (1, 0.5));
        assert_eq!(frame.origin.y + fraction * frame.size.height, 1001.);
        assert_eq!(
            fit(pages[0], NSSize::new(900., 300.)),
            NSSize::new(220., 300.)
        );
    }
}
