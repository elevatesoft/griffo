use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::document::Page;

pub(super) fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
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
}

struct Slot {
    pub page: Page,
    pub top: f64,
    pub height: f64,
}

impl Layout {
    pub fn new(pages: &[Page], width: f64) -> Self {
        let mut top = 0.0;
        let slots = pages
            .iter()
            .map(|&page| {
                let height = width * page.height / page.width;
                let slot = Slot { page, top, height };
                top += height + 1.0;
                slot
            })
            .collect::<Vec<_>>();
        Self {
            width,
            height: (top - 1.0).max(0.0),
            slots,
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
        let scale = self.width / slot.page.width;
        NSPoint::new(at.x / scale, (at.y - slot.top) / scale)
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
