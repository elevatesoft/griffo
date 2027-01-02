use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

use crate::{
    document::{Glyph, PageRect},
    reader::selection::{line_rects, range, text},
};

use super::flow::FlowLayout;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Point {
    Pdf(usize, (f64, f64)),
    Flow(usize, usize),
}

pub(super) struct Selection {
    start: Point,
    end: Point,
    glyphs: BTreeMap<usize, Vec<Glyph>>,
    pub deleted: BTreeSet<usize>,
}

impl Selection {
    pub fn new(point: Point) -> Self {
        Self {
            start: point,
            end: point,
            glyphs: BTreeMap::new(),
            deleted: BTreeSet::new(),
        }
    }

    pub fn extend(&mut self, point: Point) {
        self.end = point;
        if let Some((first, last)) = self.pdf_ends() {
            self.glyphs
                .retain(|&page, _| (first.0..=last.0).contains(&page));
        }
    }

    pub fn next_page(&self) -> Option<usize> {
        let (first, last) = self.pdf_ends()?;
        (first.0..=last.0)
            .find(|page| !self.glyphs.contains_key(page) && !self.deleted.contains(page))
    }

    pub fn receive(&mut self, page: usize, glyphs: Vec<Glyph>) {
        if let Some((first, last)) = self.pdf_ends()
            && (first.0..=last.0).contains(&page)
        {
            self.glyphs.insert(page, glyphs);
        }
    }

    fn pdf_ends(&self) -> Option<((usize, (f64, f64)), (usize, (f64, f64)))> {
        let (Point::Pdf(a, start), Point::Pdf(b, end)) = (self.start, self.end) else {
            return None;
        };
        if self.start == self.end {
            return None;
        }
        Some(if a <= b {
            ((a, start), (b, end))
        } else {
            ((b, end), (a, start))
        })
    }

    fn pdf_range(&self, page: usize) -> Option<&[Glyph]> {
        let (first, last) = self.pdf_ends()?;
        let glyphs = self.glyphs.get(&page)?;
        let center = |glyph: &Glyph| (glyph.x + glyph.width / 2.0, glyph.y + glyph.height / 2.0);
        let from = if page == first.0 {
            first.1
        } else {
            center(glyphs.first()?)
        };
        let to = if page == last.0 {
            last.1
        } else {
            center(glyphs.last()?)
        };
        glyphs.get(range(glyphs, from, to)?)
    }

    pub fn pdf_rects(&self, page: usize) -> Vec<PageRect> {
        self.pdf_range(page).map_or_else(Vec::new, |glyphs| {
            line_rects(glyphs.iter().map(|glyph| PageRect {
                x: glyph.x,
                y: glyph.y,
                width: glyph.width,
                height: glyph.height,
            }))
        })
    }

    pub fn flow_range(&self, paragraph: usize, length: usize) -> Option<Range<usize>> {
        let (Point::Flow(a, start), Point::Flow(b, end)) = (self.start, self.end) else {
            return None;
        };
        let (first, last) = ((a, start).min((b, end)), (a, start).max((b, end)));
        if !(first.0..=last.0).contains(&paragraph) || first == last {
            return None;
        }
        let low = if paragraph == first.0 {
            first.1.min(length)
        } else {
            0
        };
        let high = if paragraph == last.0 {
            last.1.min(length)
        } else {
            length
        };
        Some(low..high)
    }

    pub fn payload(&self, flow: Option<&FlowLayout>) -> Option<Vec<u16>> {
        let value = if let Some((first, last)) = self.pdf_ends() {
            if self.next_page().is_some() {
                return None;
            }
            (first.0..=last.0)
                .filter_map(|page| self.pdf_range(page).map(text))
                .collect::<Vec<_>>()
                .join("\n")
                .encode_utf16()
                .collect::<Vec<_>>()
        } else {
            let mut value = Vec::new();
            let flow = flow?;
            let mut previous = None;
            for (index, paragraph) in flow.paragraphs.iter().enumerate() {
                if let Some(range) = self.flow_range(index, paragraph.text.len()) {
                    if !flow.code && !value.is_empty() || flow.code && previous == Some(false) {
                        value.push(u16::from(b'\n'));
                    }
                    value.extend_from_slice(&paragraph.text[range]);
                    previous = Some(paragraph.continues);
                }
            }
            value
        };
        (!value.is_empty()).then_some(value)
    }
}
