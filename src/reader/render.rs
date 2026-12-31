use std::{collections::VecDeque, ops::Range};

use crate::document::{Theme, raster_bytes};

use super::{layout::Layout, worker::RenderKey};

pub(crate) const CACHE_BYTES: usize = 96 * 1024 * 1024;
pub(crate) const THUMB_CACHE: usize = 48;

pub(crate) fn raster_plan(
    layout: &Layout,
    visible: Range<usize>,
    mut width: u32,
) -> (u32, Range<usize>) {
    if visible.is_empty() {
        return (width, visible);
    }
    let charge = |width| {
        visible
            .clone()
            .map(|slot| raster_bytes(layout.page(slot), width))
            .sum::<usize>()
    };
    let mut bytes = charge(width);
    while width > 1 && bytes > CACHE_BYTES {
        let factor = (CACHE_BYTES as f64 / bytes as f64).sqrt().min(0.9);
        width = ((f64::from(width) * factor) as u32).max(1);
        bytes = charge(width);
    }
    let mut slots = visible;
    if slots.end < layout.len() {
        let next = raster_bytes(layout.page(slots.end), width);
        if bytes + next <= CACHE_BYTES {
            bytes += next;
            slots.end += 1;
        }
    }
    if let Some(previous) = slots.start.checked_sub(1)
        && bytes + raster_bytes(layout.page(previous), width) <= CACHE_BYTES
    {
        slots.start = previous;
    }
    (width, slots)
}

pub(crate) fn next(
    layout: &Layout,
    visible: Range<usize>,
    slots: Range<usize>,
    width: u32,
    theme: Theme,
    needs_render: impl FnMut(&RenderKey) -> bool,
) -> Option<RenderKey> {
    let before = slots.start..visible.start;
    let after = visible.end..slots.end;
    visible
        .chain(after)
        .chain(before)
        .map(|slot| RenderKey {
            page: layout.page(slot).index,
            width,
            theme,
        })
        .find(needs_render)
}

pub(crate) fn wanted(
    key: RenderKey,
    layout: &Layout,
    mut slots: Range<usize>,
    width: u32,
    theme: Theme,
) -> bool {
    key.theme == theme
        && key.width == width
        && slots.any(|slot| layout.page(slot).index == key.page)
}

pub(crate) fn cache_index(
    key: RenderKey,
    mut entries: impl DoubleEndedIterator<Item = RenderKey> + ExactSizeIterator + Clone,
) -> Option<usize> {
    entries
        .clone()
        .position(|candidate| candidate == key)
        .or_else(|| {
            entries
                .rposition(|candidate| candidate.page == key.page && candidate.theme == key.theme)
        })
}

pub(crate) fn reserve<T>(
    cache: &mut VecDeque<T>,
    used: &mut usize,
    bytes: usize,
    entry: impl Fn(&T) -> (RenderKey, usize),
    wanted: impl Fn(RenderKey) -> bool,
) -> bool {
    while *used + bytes > CACHE_BYTES {
        let Some(index) = cache.iter().position(|item| !wanted(entry(item).0)) else {
            return false;
        };
        let evicted = cache.remove(index).unwrap();
        *used -= entry(&evicted).1;
    }
    *used += bytes;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Page;

    #[test]
    fn visible_rasters_share_one_cache_budget() {
        let page = Page {
            index: 0,
            width: 600.,
            height: 600.,
        };
        let layout = Layout::new(&[page; 4], 200.);
        let (width, slots) = raster_plan(&layout, 0..3, 8192);
        assert!(width < 8192);
        assert!(slots.end >= 3);
        assert!(
            slots
                .map(|slot| raster_bytes(layout.page(slot), width))
                .sum::<usize>()
                <= CACHE_BYTES
        );
    }

    #[test]
    fn renders_visible_then_neighbors_and_keeps_compatible_fallbacks() {
        let pages = [5, 7, 9, 12].map(|index| Page {
            index,
            width: 600.0,
            height: 600.0,
        });
        let layout = Layout::new(&pages, 200.0);
        let key = |page| RenderKey {
            page,
            width: 200,
            theme: Theme::Light,
        };
        let requests = [7, 9, 12, 5].map(key);
        for (i, expected) in requests.into_iter().enumerate() {
            assert_eq!(
                next(&layout, 1..3, 0..4, 200, Theme::Light, |candidate| {
                    !requests[..i].contains(candidate)
                }),
                Some(expected),
            );
        }
        let exact = key(7);
        let fallback = RenderKey {
            width: 100,
            ..exact
        };
        let dark = RenderKey {
            theme: Theme::Dark,
            ..exact
        };
        assert_eq!(
            cache_index(exact, [fallback, exact, fallback].into_iter()),
            Some(1)
        );
        assert_eq!(
            cache_index(exact, [fallback, dark, fallback, dark].into_iter()),
            Some(2)
        );
        assert!(!wanted(fallback, &layout, 0..4, 200, Theme::Light));
        assert!(!wanted(exact, &layout, 2..4, 200, Theme::Light));
    }

    #[test]
    fn cache_evicts_old_unwanted_rasters_and_never_evicts_wanted_pages() {
        let key = |page| RenderKey {
            page,
            width: 200,
            theme: Theme::Light,
        };
        let charge = CACHE_BYTES / 3;
        let mut cache = VecDeque::from([(key(0), charge), (key(1), charge), (key(2), charge)]);
        let mut used = 3 * charge;
        assert!(reserve(
            &mut cache,
            &mut used,
            charge,
            |item| *item,
            |key| key.page == 0
        ));
        assert_eq!(cache, [(key(0), charge), (key(2), charge)]);
        assert!(!reserve(
            &mut cache,
            &mut used,
            CACHE_BYTES,
            |item| *item,
            |key| key.page == 0
        ));
        assert_eq!(cache, [(key(0), charge)]);
    }
}
