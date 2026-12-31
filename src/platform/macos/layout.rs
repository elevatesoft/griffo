use objc2_app_kit::NSView;
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::{
    document::{Page, PageRect},
    reader::layout,
};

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
    let (width, height) = layout::fit(page, (available.width, available.height));
    NSSize::new(width, height)
}

pub(super) fn native(frame: PageRect) -> NSRect {
    rect(frame.x, frame.y, frame.width, frame.height)
}
