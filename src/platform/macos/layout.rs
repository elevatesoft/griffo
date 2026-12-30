use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::{
    document::{Page, PageRect},
    reader::layout,
};

pub(super) fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}

pub(super) fn fit(page: Page, available: NSSize) -> NSSize {
    let (width, height) = layout::fit(page, (available.width, available.height));
    NSSize::new(width, height)
}

pub(super) fn native(frame: PageRect) -> NSRect {
    rect(frame.x, frame.y, frame.width, frame.height)
}
