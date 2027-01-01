use super::{
    Block, FlowDoc, Inline, Link, MAX_BLOCKS, OpenError, Paragraph, Run, RunStyle, code, text,
};

const BLOCK_AFTER: f64 = 12.0;
const LINE_HEIGHT: f64 = 18.0;

pub(super) fn parse(data: &[u8]) -> Result<FlowDoc, OpenError> {
    let decoded = text::decode(data);
    let source = text::normalize(&decoded);
    let mut lines = source.lines().peekable();
    let mut doc = FlowDoc::default();
    let mut fence: Option<(u8, usize, &str)> = None;
    let mut listing = String::new();
    let mut prose = String::new();
    let body = RunStyle::default();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start_matches(' ');
        let leading = line.len() - trimmed.len();
        let line_fence = if leading <= 3 {
            fence_start(trimmed)
        } else {
            None
        };
        if let Some((kind, count, info)) = fence {
            if line_fence
                .is_some_and(|(b, n)| b == kind && n >= count && trimmed[n..].trim().is_empty())
            {
                finish_fence(&mut doc, info, &mut listing)?;
                fence = None;
            } else {
                listing.push_str(line);
                listing.push('\n');
            }
        } else if let Some((kind, count)) = line_fence {
            flush(&mut doc, &mut prose, &body)?;
            fence = Some((kind, count, &trimmed[count..]));
        } else if trimmed.trim().is_empty() {
            flush(&mut doc, &mut prose, &body)?;
        } else if let Some((level, title)) = (leading <= 3).then(|| atx(trimmed)).flatten() {
            flush(&mut doc, &mut prose, &body)?;
            heading(&mut doc, level, title)?;
        } else if let Some(level) = lines.peek().and_then(|s| setext(s)) {
            lines.next();
            join_line(&mut prose, line.trim_start());
            heading(&mut doc, level, &prose)?;
            prose.clear();
        } else if let Some((marker, rest)) = list(trimmed) {
            flush(&mut doc, &mut prose, &body)?;
            let mut p = Paragraph {
                marker: Some(format!("{marker}\t")),
                ..paragraph()
            };
            p.style.left = (leading.min(24) / 2) as f64 * 15.0 + 18.0;
            p.style.first = -18.0;
            p.style.after = 2.0;
            inline(&mut p, rest, &body, None, 0, &mut 128);
            append(&mut doc, p)?;
        } else if let Some(quote) = trimmed.strip_prefix('>') {
            flush(&mut doc, &mut prose, &body)?;
            let mut p = paragraph();
            p.style.left = 16.0;
            p.style.after = 2.0;
            inline(&mut p, quote.trim_start(), &body, None, 0, &mut 128);
            append(&mut doc, p)?;
        } else {
            join_line(&mut prose, line.trim_start());
        }
    }
    if let Some((_, _, info)) = fence {
        finish_fence(&mut doc, info, &mut listing)?;
    }
    flush(&mut doc, &mut prose, &body)?;
    Ok(doc)
}

fn finish_fence(doc: &mut FlowDoc, info: &str, listing: &mut String) -> Result<(), OpenError> {
    let source = std::mem::take(listing);
    let Some(source) = source.strip_suffix('\n') else {
        return Ok(());
    };
    let mut lines = vec![code::paragraph()];
    code::highlight(code::for_fence(info), source, &mut |piece| {
        let code::Piece::Text(token, text) = piece else {
            return;
        };
        let style = code::style(token);
        for (i, part) in text.split('\n').enumerate() {
            if i > 0 {
                lines.push(code::paragraph());
            }
            if let Some(line) = lines.last_mut() {
                line.push(part, &style, None);
            }
        }
    });
    for line in lines.iter_mut().filter(|line| line.runs.is_empty()) {
        line.runs.push(Run {
            content: Inline::Text(String::new()),
            style: code::style(code::Token::Text),
            link: None,
        });
    }
    if let Some(last) = lines.last_mut() {
        last.style.after = BLOCK_AFTER;
    }
    for line in lines {
        append(doc, line)?;
    }
    Ok(())
}

fn join_line(prose: &mut String, line: &str) {
    if !prose.is_empty() && !prose.ends_with('\u{2028}') {
        prose.push(' ');
    }
    let trimmed = line.trim_end();
    prose.push_str(trimmed);
    if line.ends_with("  ") {
        prose.push('\u{2028}');
    }
}

fn paragraph() -> Paragraph {
    let mut p = Paragraph::default();
    p.style.line_height = Some(LINE_HEIGHT);
    p.style.centered_lines = true;
    p
}

fn append(doc: &mut FlowDoc, p: Paragraph) -> Result<(), OpenError> {
    if doc.blocks.len() >= MAX_BLOCKS {
        return Err(OpenError::TooLarge);
    }
    doc.blocks.push(Block::Paragraph(p));
    Ok(())
}

fn flush(doc: &mut FlowDoc, prose: &mut String, body: &RunStyle) -> Result<(), OpenError> {
    if !prose.is_empty() {
        let mut p = paragraph();
        p.style.after = BLOCK_AFTER;
        inline(&mut p, prose, body, None, 0, &mut 1024);
        append(doc, p)?;
        prose.clear();
    }
    Ok(())
}

fn heading(doc: &mut FlowDoc, level: u8, title: &str) -> Result<(), OpenError> {
    let mut slug = String::new();
    let mut gap = false;
    for c in title.chars().take(256) {
        if c.is_alphanumeric() || c == '_' || c == '-' {
            if gap && !slug.is_empty() {
                slug.push('-');
            }
            slug.extend(c.to_lowercase());
            gap = false;
        } else if c.is_whitespace() {
            gap = true;
        }
    }
    let mut p = Paragraph {
        heading: Some(level),
        anchors: if slug.is_empty() {
            Vec::new()
        } else {
            vec![slug]
        },
        ..Paragraph::default()
    };
    p.style.before = if doc.blocks.is_empty() { 0.0 } else { 10.0 };
    p.style.after = 6.0;
    if level == 1 {
        p.style.after = BLOCK_AFTER;
        p.style.line_height = Some(28.5);
        p.style.centered_lines = true;
    }
    inline(
        &mut p,
        title,
        &RunStyle {
            bold: true,
            semibold: level == 1,
            size: (26.0 - 2.0 * f64::from(level)).max(13.0),
            tracking: if level == 1 { -0.48 } else { 0.0 },
            ..RunStyle::default()
        },
        None,
        0,
        &mut 128,
    );
    append(doc, p)
}

fn fence_start(line: &str) -> Option<(u8, usize)> {
    let b = *line.as_bytes().first()?;
    if !matches!(b, b'`' | b'~') {
        return None;
    }
    let run = line.bytes().take_while(|x| *x == b).count();
    (run >= 3).then_some((b, run))
}

fn atx(line: &str) -> Option<(u8, &str)> {
    let n = line.bytes().take_while(|b| *b == b'#').count();
    let rest = &line[n..];
    if !(1..=6).contains(&n) || (!rest.is_empty() && !rest.starts_with([' ', '\t'])) {
        return None;
    }
    let text = rest.trim();
    let tail = text.trim_end_matches('#');
    let text = if tail.ends_with([' ', '\t']) {
        tail.trim_end()
    } else {
        text
    };
    Some((n as u8, text))
}

fn setext(line: &str) -> Option<u8> {
    let line = line.trim();
    let b = *line.as_bytes().first()?;
    match b {
        b'=' if line.bytes().all(|v| v == b) => Some(1),
        b'-' if line.bytes().all(|v| v == b) => Some(2),
        _ => None,
    }
}

fn list(line: &str) -> Option<(&str, &str)> {
    let (&first, rest) = line.as_bytes().split_first()?;
    if matches!(first, b'-' | b'+' | b'*') && rest.first().is_some_and(u8::is_ascii_whitespace) {
        return Some(("•", line[1..].trim_start()));
    }
    let n = line.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&n)
        && matches!(line.as_bytes().get(n), Some(b'.' | b')'))
        && line
            .as_bytes()
            .get(n + 1)
            .is_some_and(u8::is_ascii_whitespace)
    {
        return Some((&line[..n + 1], line[n + 1..].trim_start()));
    }
    None
}

fn inline(
    p: &mut Paragraph,
    source: &str,
    base: &RunStyle,
    link: Option<&Link>,
    depth: usize,
    budget: &mut usize,
) {
    if depth == 8 || *budget == 0 {
        p.push(source, base, link);
        return;
    }
    let mut remaining = source;
    let mut plain = 0;
    while let Some(i) = remaining.as_bytes()[plain..]
        .iter()
        .position(|b| matches!(b, b'\\' | b'*' | b'_' | b'`' | b'[' | b'!' | b'<' | b'~'))
        .map(|i| plain + i)
    {
        let special = &remaining[i..];
        let first = special.as_bytes()[0];
        let max = special.floor_char_boundary(special.len().min(4096));
        let look = &special[..max];
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        if first == b'\\'
            && special
                .as_bytes()
                .get(1)
                .is_some_and(u8::is_ascii_punctuation)
        {
            p.push(&remaining[..i], base, link);
            p.push(&special[1..2], base, link);
            remaining = &special[2..];
            plain = 0;
            continue;
        }
        if (first == b'[' || special.starts_with("![")) && link.is_none() {
            let from = if first == b'!' { 2 } else { 1 };
            if let Some((label, tail)) = look[from..].split_once("](")
                && let Some((target, _)) = tail.split_once(')')
                && !label.is_empty()
                && !label.contains('[')
            {
                p.push(&remaining[..i], base, link);
                let dest = Link::target(target.trim().trim_matches(['<', '>']));
                inline(
                    p,
                    label,
                    base,
                    if first == b'!' { None } else { dest.as_ref() },
                    depth + 1,
                    budget,
                );
                remaining = &special[from + label.len() + 2 + target.len() + 1..];
                plain = 0;
                continue;
            }
        }
        if first == b'<'
            && link.is_none()
            && let Some((target, _)) = look[1..].split_once('>')
            && (target.starts_with("https://") || target.starts_with("http://"))
            && !target.chars().any(char::is_whitespace)
        {
            p.push(&remaining[..i], base, link);
            p.push(target, base, Link::target(target).as_ref());
            remaining = &special[target.len() + 2..];
            plain = 0;
            continue;
        }
        let count = look.bytes().take_while(|&b| b == first).count();
        let eligible = match first {
            b'`' => count,
            b'*' | b'_' => count.min(3),
            b'~' if count >= 2 => 2,
            _ => 0,
        };
        if eligible > 0 && !(first == b'_' && remaining[..i].ends_with(char::is_alphanumeric)) {
            let delimiter = &look[..eligible];
            let tail = &look[eligible..];
            if let Some(end) = tail.find(delimiter).filter(|&end| end > 0) {
                let content = &tail[..end];
                let valid = first == b'`'
                    || !(content.starts_with(char::is_whitespace)
                        || content.ends_with(char::is_whitespace));
                if valid {
                    p.push(&remaining[..i], base, link);
                    let mut style = base.clone();
                    match first {
                        b'`' => {
                            style.monospace = true;
                            style.size *= 0.875;
                            p.push(content, &style, link);
                        }
                        b'~' => {
                            style.strike = true;
                            inline(p, content, &style, link, depth + 1, budget);
                        }
                        _ => {
                            style.bold |= eligible >= 2;
                            style.italic |= eligible % 2 != 0;
                            inline(p, content, &style, link, depth + 1, budget);
                        }
                    }
                    remaining = &special[eligible + end + eligible..];
                    plain = 0;
                    continue;
                }
            }
        }
        plain = i + count.max(1);
    }
    p.push(remaining, base, link);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::flow::Inline;

    #[test]
    fn headings_lists_links_emphasis_fences_and_bad_delimiters() {
        let doc = parse(b"# Hello ##\n\n1. **bold** [link](#hello) *broken\n\n```rs\nlet n = 1;\n")
            .unwrap();
        let Block::Paragraph(p) = &doc.blocks[0] else {
            panic!()
        };
        assert_eq!(p.heading, Some(1));
        assert_eq!(p.anchors, ["hello"]);
        let Block::Paragraph(p) = &doc.blocks[1] else {
            panic!()
        };
        assert_eq!(p.marker.as_deref(), Some("1.\t"));
        assert!(p.runs[0].style.bold);
        assert_eq!(p.runs[2].link, Some(Link::Anchor("hello".into())));
        assert!(matches!(&p.runs[3].content, Inline::Text(t) if t.ends_with("*broken")));
        assert!(matches!(&doc.blocks[2], Block::Paragraph(p) if p.runs[0].style.monospace));
        assert!(parse(format!("{}!", "\\".repeat(8193)).as_bytes()).is_ok());
    }

    #[test]
    fn fence_keeps_code_lines_together_and_spaces_the_next_block() {
        let doc = parse(b"Intro\n\n```\nfirst\nsecond\n```\n\nNext\n").unwrap();
        let spacing: Vec<_> = doc
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Paragraph(p) => Some(p.style.after),
                _ => None,
            })
            .collect();
        assert_eq!(spacing, [12.0, 0.0, 12.0, 12.0]);
    }
}
