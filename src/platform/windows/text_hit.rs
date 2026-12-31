use std::ops::Range;

use windows::{
    Win32::Graphics::DirectWrite::{DWRITE_HIT_TEST_METRICS, IDWriteTextLayout},
    core::BOOL,
};

pub(super) fn position(layout: &IDWriteTextLayout, x: f32, y: f32) -> Option<usize> {
    let mut metric = DWRITE_HIT_TEST_METRICS::default();
    let mut trailing = BOOL(0);
    let mut inside = BOOL(0);
    unsafe {
        layout
            .HitTestPoint(x, y, &mut trailing, &mut inside, &mut metric)
            .ok()?
    };
    Some((metric.textPosition + if trailing.as_bool() { metric.length } else { 0 }) as usize)
}

pub(super) fn rects(
    layout: &IDWriteTextLayout,
    range: Range<usize>,
    x: f32,
    y: f32,
) -> Vec<DWRITE_HIT_TEST_METRICS> {
    if range.is_empty() {
        return Vec::new();
    }
    unsafe {
        let start = range.start as u32;
        let length = range.len() as u32;
        let mut count = 0;
        let _ = layout.HitTestTextRange(start, length, x, y, None, &mut count);
        let mut metrics = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
        if count > 0
            && layout
                .HitTestTextRange(start, length, x, y, Some(&mut metrics), &mut count)
                .is_err()
        {
            return Vec::new();
        }
        metrics.truncate(count as usize);
        metrics
    }
}
