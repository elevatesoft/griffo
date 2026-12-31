use std::ops::Range;

use crate::document::{Glyph, PageRect};

pub(crate) fn text(glyphs: &[Glyph]) -> String {
    let mut selected = String::new();
    for (i, glyph) in glyphs.iter().enumerate() {
        if i > 0 {
            selected.push_str(glyph.separator);
        }
        selected.push_str(&glyph.text);
    }
    selected
}

pub(crate) fn range(glyphs: &[Glyph], start: (f64, f64), end: (f64, f64)) -> Option<Range<usize>> {
    let start = nearest(glyphs, start)?;
    let end = nearest(glyphs, end)?;
    Some(start.min(end)..start.max(end) + 1)
}

fn nearest(glyphs: &[Glyph], (x, y): (f64, f64)) -> Option<usize> {
    glyphs
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            let distance = |g: &Glyph| {
                let dx = x - (g.x + g.width / 2.0);
                let dy = y - (g.y + g.height / 2.0);
                dx * dx + dy * dy
            };
            distance(a).total_cmp(&distance(b))
        })
        .map(|(i, _)| i)
}

pub(crate) fn line_rects(rects: impl IntoIterator<Item = PageRect>) -> Vec<PageRect> {
    let mut lines: Vec<PageRect> = Vec::new();
    for next in rects {
        if let Some(line) = lines.last_mut() {
            let top = line.y.max(next.y);
            let bottom = (line.y + line.height).min(next.y + next.height);
            let near =
                next.x + next.width >= line.x && next.x <= line.x + line.width + line.height * 2.0;
            if near && bottom - top > 0.3 * line.height.min(next.height) {
                let right = (line.x + line.width).max(next.x + next.width);
                let bottom = (line.y + line.height).max(next.y + next.height);
                line.x = line.x.min(next.x);
                line.y = line.y.min(next.y);
                line.width = right - line.x;
                line.height = bottom - line.y;
                continue;
            }
        }
        lines.push(next);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_boxes_join_into_one_box_per_line() {
        let glyph = |x, y, height| PageRect {
            x,
            y,
            width: 6.0,
            height,
        };
        let lines = line_rects([
            glyph(10.0, 20.0, 9.0),
            glyph(17.0, 23.0, 8.0),
            glyph(28.0, 22.0, 6.0),
            glyph(5.0, 36.0, 9.0),
        ]);
        assert_eq!(lines.len(), 2);
        assert_eq!((lines[0].x, lines[0].width), (10.0, 24.0));
        assert_eq!((lines[0].y, lines[0].height), (20.0, 11.0));
    }

    #[test]
    fn backward_selection_copies_in_reading_order_without_a_leading_separator() {
        let glyph = |x, text: &str, separator| Glyph {
            text: text.into(),
            x,
            y: 0.0,
            width: 10.0,
            height: 10.0,
            separator,
        };
        let glyphs = [
            glyph(0.0, "first", " "),
            glyph(20.0, "word", " "),
            glyph(40.0, "line", "\n"),
        ];
        let selected = range(&glyphs, (45.0, 5.0), (5.0, 5.0)).unwrap();
        assert_eq!(text(&glyphs[selected]), "first word\nline");
    }
}
