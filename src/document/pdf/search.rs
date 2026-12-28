use crate::document::{Glyph, PageRect, SearchHit};

const MAX_TEXT_BYTES: usize = 1_000_000;
const MAX_MATCHES: usize = 10_000;

pub(super) fn find(glyphs: &[Glyph], query: &str) -> Vec<SearchHit> {
    if query.len() > MAX_TEXT_BYTES {
        return Vec::new();
    }
    let mut query_text = String::new();
    normalize(&mut query_text, query);
    let query = query_text.trim_end();
    if query.is_empty() {
        return Vec::new();
    }
    let mut text = String::new();
    let mut spans = Vec::with_capacity(glyphs.len());
    for (index, glyph) in glyphs.iter().enumerate() {
        normalize(&mut text, glyph.separator);
        let begin = text.len();
        normalize(&mut text, &glyph.text);
        if text.len() > MAX_TEXT_BYTES {
            break;
        }
        if text.len() != begin && !glyph.text.chars().all(char::is_whitespace) {
            spans.push((begin, text.len(), index));
        }
    }
    let mut next_glyph = 0;
    text.match_indices(query)
        .take(MAX_MATCHES)
        .filter_map(|(begin, _)| {
            let end = begin + query.len();
            while next_glyph < spans.len() && spans[next_glyph].1 <= begin {
                next_glyph += 1;
            }
            let rects: Vec<_> = spans[next_glyph..]
                .iter()
                .take_while(|span| span.0 < end)
                .map(|span| {
                    let g = &glyphs[span.2];
                    PageRect {
                        x: g.x,
                        y: g.y,
                        width: g.width,
                        height: g.height,
                    }
                })
                .collect();
            (!rects.is_empty()).then_some(SearchHit { rects })
        })
        .collect()
}

fn normalize(out: &mut String, text: &str) {
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.extend(ch.to_lowercase());
        }
    }
}
