use super::{
    Alignment, Block, FlowDoc, Inline, Link, MAX_BLOCKS, Math, OpenError, Paragraph, Run, RunStyle,
    code, text,
};
use crate::math::{Formula, Macros};

const BLOCK_AFTER: f64 = 12.0;
const LINE_HEIGHT: f64 = 18.0;
const MAX_INLINE: usize = 4096;
const MAX_DISPLAY: usize = 32 * 1024;
const MAX_FORMULAS: usize = 4096;
const MAX_MATH_BYTES: usize = 512 * 1024;

#[derive(Default)]
struct MathReader {
    macros: Option<Macros>,
    count: usize,
    bytes: usize,
}

impl MathReader {
    fn run(
        &mut self,
        p: &mut Paragraph,
        raw: &str,
        content: &str,
        display: bool,
        base: &RunStyle,
        link: Option<&Link>,
    ) {
        let budget = self.bytes.saturating_add(content.len());
        if self.count < MAX_FORMULAS
            && budget <= MAX_MATH_BYTES
            && content.len() <= MAX_DISPLAY
            && !content.trim().is_empty()
        {
            self.count += 1;
            self.bytes = budget;
            if let Some(formula) = Formula::parse(
                content,
                display,
                self.macros.get_or_insert_with(Macros::default),
            ) {
                p.runs.push(Run {
                    content: Inline::Math(Math {
                        source: raw.into(),
                        formula,
                        display,
                    }),
                    style: base.clone(),
                    link: link.cloned(),
                });
                return;
            }
        }
        p.push(raw, &Math::source_style(base, display), link);
    }

    fn block(&mut self, doc: &mut FlowDoc, raw: &str, content: &str) -> Result<(), OpenError> {
        let mut p = Paragraph::default();
        self.run(&mut p, raw, content, true, &RunStyle::default(), None);
        p.style.before = match doc.blocks.last() {
            Some(Block::Paragraph(previous)) => (BLOCK_AFTER - previous.style.after).max(0.0),
            _ => 0.0,
        };
        p.style.after = BLOCK_AFTER;
        p.style.line_height = Some(15.75);
        if matches!(p.runs.first().map(|r| &r.content), Some(Inline::Math(_))) {
            p.style.align = Alignment::Center;
        } else {
            p.style.centered_lines = true;
        }
        append(doc, p)
    }
}

pub(super) fn parse(data: &[u8]) -> Result<FlowDoc, OpenError> {
    let decoded = text::decode(data);
    let source = text::normalize(&decoded);
    let mut lines = source.lines().peekable();
    let mut doc = FlowDoc::default();
    let mut fence: Option<(u8, usize, &str, usize)> = None;
    let mut listing = String::new();
    let mut prose = String::new();
    let mut math = MathReader::default();
    let body = RunStyle::default();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start_matches(' ');
        let leading = line.len() - trimmed.len();
        let line_fence = if leading <= 3 {
            fence_start(trimmed)
        } else {
            None
        };
        if let Some((kind, count, info, start)) = fence {
            if line_fence
                .is_some_and(|(b, n)| b == kind && n >= count && trimmed[n..].trim().is_empty())
            {
                if info.trim().eq_ignore_ascii_case("math") {
                    let end = line.as_ptr() as usize - source.as_ptr() as usize + line.len();
                    math.block(&mut doc, &source[start..end], &listing)?;
                    listing.clear();
                } else {
                    finish_fence(&mut doc, info, &mut listing)?;
                }
                fence = None;
            } else {
                listing.push_str(line);
                listing.push('\n');
            }
        } else if let Some((kind, count)) = line_fence {
            flush(&mut doc, &mut prose, &body, &mut math)?;
            let start = line.as_ptr() as usize - source.as_ptr() as usize;
            fence = Some((kind, count, &trimmed[count..], start));
        } else if leading <= 3
            && let Some((raw, content, extra_lines)) =
                display_formula(&source, trimmed, lines.clone())
        {
            flush(&mut doc, &mut prose, &body, &mut math)?;
            math.block(&mut doc, raw, content)?;
            for _ in 0..extra_lines {
                lines.next();
            }
        } else if trimmed.trim().is_empty() {
            flush(&mut doc, &mut prose, &body, &mut math)?;
        } else if let Some((level, title)) = (leading <= 3).then(|| atx(trimmed)).flatten() {
            flush(&mut doc, &mut prose, &body, &mut math)?;
            heading(&mut doc, level, title, &mut math)?;
        } else if let Some(level) = lines.peek().and_then(|s| setext(s)) {
            lines.next();
            join_line(&mut prose, line.trim_start());
            heading(&mut doc, level, &prose, &mut math)?;
            prose.clear();
        } else if let Some((marker, rest)) = list(trimmed) {
            flush(&mut doc, &mut prose, &body, &mut math)?;
            let mut p = Paragraph {
                marker: Some(format!("{marker}\t")),
                ..paragraph()
            };
            p.style.left = (leading.min(24) / 2) as f64 * 15.0 + 18.0;
            p.style.first = -18.0;
            p.style.after = 2.0;
            inline(&mut p, rest, &body, None, 0, &mut 128, &mut math);
            append(&mut doc, p)?;
        } else if let Some(quote) = trimmed.strip_prefix('>') {
            flush(&mut doc, &mut prose, &body, &mut math)?;
            let mut p = paragraph();
            p.style.left = 16.0;
            p.style.after = 2.0;
            inline(
                &mut p,
                quote.trim_start(),
                &body,
                None,
                0,
                &mut 128,
                &mut math,
            );
            append(&mut doc, p)?;
        } else {
            join_line(&mut prose, line.trim_start());
        }
    }
    if let Some((_, _, info, start)) = fence
        && info.trim().eq_ignore_ascii_case("math")
    {
        math.block(&mut doc, &source[start..], "")?;
    } else if let Some((_, _, info, _)) = fence {
        finish_fence(&mut doc, info, &mut listing)?;
    }
    flush(&mut doc, &mut prose, &body, &mut math)?;
    Ok(doc)
}

fn display_formula<'a>(
    source: &'a str,
    line: &'a str,
    lines: impl Iterator<Item = &'a str>,
) -> Option<(&'a str, &'a str, usize)> {
    let (rest, end) = if let Some(rest) = line.strip_prefix("$$") {
        if rest.starts_with('$') {
            return None;
        }
        (rest, "$$")
    } else {
        (line.strip_prefix(r"\[")?, r"\]")
    };
    let start = line.as_ptr() as usize - source.as_ptr() as usize;
    for (extra, tail) in std::iter::once(rest).chain(lines).enumerate() {
        let at = tail.as_ptr() as usize - source.as_ptr() as usize;
        let next = tail.trim_start();
        if at - start + tail.len() > MAX_DISPLAY
            || extra >= 256
            || extra > 0
                && (fence_start(next).is_some()
                    || next
                        .strip_prefix("$$")
                        .is_some_and(|rest| !rest.trim().is_empty())
                    || next.starts_with(r"\["))
        {
            return None;
        }
        let Some(before) = tail.trim_end().strip_suffix(end) else {
            continue;
        };
        let close = at + before.len();
        if !escaped(source, close) && (end != "$$" || !before.ends_with('$')) {
            let content = &source[start + 2..close];
            if !content.trim().is_empty() {
                return Some((&source[start..close + 2], content, extra));
            }
        }
    }
    None
}

fn escaped(source: &str, at: usize) -> bool {
    source.as_bytes()[..at]
        .iter()
        .rev()
        .take_while(|&&b| b == b'\\')
        .count()
        % 2
        != 0
}

fn inline_formula(source: &str, at: usize) -> Option<(&str, &str)> {
    let look = &source[at..source.floor_char_boundary((at + MAX_INLINE).min(source.len()))];
    let look = look.split(['\n', '\u{2028}']).next()?;
    let (opener, end) = if let Some(tail) = look.strip_prefix('$') {
        if tail.starts_with(|c: char| c == '$' || c.is_whitespace())
            || source[..at].ends_with('$')
            || escaped(source, at)
        {
            return None;
        }
        (1, "$")
    } else {
        look.strip_prefix(r"\(")?;
        (2, r"\)")
    };
    let rest = &look[opener..];
    for (close, _) in rest.match_indices(end) {
        let index = opener + close;
        if escaped(look, index) {
            continue;
        }
        let content = &rest[..close];
        let after = &look[index + end.len()..];
        if content.is_empty() || content.contains('`') {
            return None;
        }
        if end == "$"
            && (content.ends_with(char::is_whitespace)
                || content.ends_with('$')
                || after.starts_with(|c: char| c == '$' || c.is_ascii_digit()))
        {
            return None;
        }
        return Some((&look[..index + end.len()], content));
    }
    None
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
        prose.push('\n');
    }
    let trimmed = line.trim_end();
    prose.push_str(trimmed);
    if line.ends_with("  ") {
        prose.push('\u{2028}');
    }
}

fn prose_push(p: &mut Paragraph, source: &str, style: &RunStyle, link: Option<&Link>) {
    if source.contains('\n') {
        p.push(&source.replace('\n', " "), style, link);
    } else {
        p.push(source, style, link);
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

fn flush(
    doc: &mut FlowDoc,
    prose: &mut String,
    body: &RunStyle,
    math: &mut MathReader,
) -> Result<(), OpenError> {
    if !prose.is_empty() {
        let mut p = paragraph();
        p.style.after = BLOCK_AFTER;
        inline(&mut p, prose, body, None, 0, &mut 1024, math);
        append(doc, p)?;
        prose.clear();
    }
    Ok(())
}

fn heading(
    doc: &mut FlowDoc,
    level: u8,
    title: &str,
    math: &mut MathReader,
) -> Result<(), OpenError> {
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
            semibold: level == 1,
            tracking: if level == 1 { -0.48 } else { 0.0 },
            ..heading_style(level)
        },
        None,
        0,
        &mut 128,
        math,
    );
    append(doc, p)
}

pub(super) fn heading_style(level: u8) -> RunStyle {
    RunStyle {
        bold: true,
        size: (26.0 - 2.0 * f64::from(level)).max(13.0),
        ..RunStyle::default()
    }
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
    math: &mut MathReader,
) {
    if depth == 8 || *budget == 0 {
        prose_push(p, source, base, link);
        return;
    }
    let mut remaining = source;
    let mut plain = 0;
    while let Some(i) = remaining.as_bytes()[plain..]
        .iter()
        .position(|b| {
            matches!(
                b,
                b'\\' | b'$' | b'*' | b'_' | b'`' | b'[' | b'!' | b'<' | b'~'
            )
        })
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
        if matches!(first, b'$' | b'\\')
            && let Some((raw, content)) = inline_formula(remaining, i)
        {
            prose_push(p, &remaining[..i], base, link);
            math.run(p, raw, content, false, base, link);
            remaining = &special[raw.len()..];
            plain = 0;
            continue;
        }
        if first == b'\\'
            && special
                .as_bytes()
                .get(1)
                .is_some_and(u8::is_ascii_punctuation)
        {
            prose_push(p, &remaining[..i], base, link);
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
                prose_push(p, &remaining[..i], base, link);
                let dest = Link::target(target.trim().trim_matches(['<', '>']));
                inline(
                    p,
                    label,
                    base,
                    if first == b'!' { None } else { dest.as_ref() },
                    depth + 1,
                    budget,
                    math,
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
            prose_push(p, &remaining[..i], base, link);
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
                    prose_push(p, &remaining[..i], base, link);
                    let mut style = base.clone();
                    match first {
                        b'`' => {
                            style.monospace = true;
                            style.size *= 0.875;
                            prose_push(p, content, &style, link);
                        }
                        b'~' => {
                            style.strike = true;
                            inline(p, content, &style, link, depth + 1, budget, math);
                        }
                        _ => {
                            style.bold |= eligible >= 2;
                            style.italic |= eligible % 2 != 0;
                            inline(p, content, &style, link, depth + 1, budget, math);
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
    prose_push(p, remaining, base, link);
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

    #[test]
    fn recognizes_math_without_consuming_currency_escapes_or_code_spans() {
        let doc = parse(
            br#"It costs $5 and $10. Use `$x$` or \$y; signed $z^2$ and \(a+b\).
No formula crosses this $line
break$. The next is $v$.

$$
\frac{1}{2}
$$

\[x+y\]

```math
x_1^2
```

Unsupported $\ce{H2O}$ still shows its delimiters.
"#,
        )
        .unwrap();
        let mut sources = Vec::new();
        let mut plain = String::new();
        for block in &doc.blocks {
            let Block::Paragraph(p) = block else { panic!() };
            for run in &p.runs {
                match &run.content {
                    Inline::Math(math) => sources.push((&*math.source, math.display)),
                    Inline::Text(text) => plain.push_str(text),
                    _ => {}
                }
            }
        }
        assert_eq!(
            sources,
            [
                ("$z^2$", false),
                (r"\(a+b\)", false),
                ("$v$", false),
                ("$$\n\\frac{1}{2}\n$$", true),
                (r"\[x+y\]", true),
                ("```math\nx_1^2\n```", true),
            ],
        );
        for text in ["$5 and $10", "$x$", "$y", "$line break$", r"$\ce{H2O}$"] {
            assert!(plain.contains(text), "{text}");
        }
    }

    #[test]
    fn formula_source_uses_secondary_ink_without_changing_the_code_palette() {
        let doc = parse(b"`x` $\\unknown{x}$\n\n$$\\unknown{x}$$\n\n```rust\n// x\n```").unwrap();
        let styles: Vec<_> = doc
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Paragraph(p) => Some(&p.runs),
                _ => None,
            })
            .flatten()
            .filter_map(|run| match &run.content {
                Inline::Text(text) if !text.trim().is_empty() => Some((text.as_str(), &run.style)),
                _ => None,
            })
            .collect();
        assert_eq!(
            styles.iter().map(|(text, _)| *text).collect::<Vec<_>>(),
            ["x", "$\\unknown{x}$", "$$\\unknown{x}$$", "// x"]
        );
        assert!(!styles[0].1.muted && styles[0].1.monospace);
        assert!(styles[1].1.muted && styles[1].1.monospace);
        assert!(styles[2].1.muted && styles[2].1.monospace);
        assert_eq!(styles[1].1.size, 10.5);
        assert_eq!(styles[2].1.size, 9.75);
        assert!(!styles[3].1.muted);
        assert_eq!(styles[3].1.token, Some(code::Token::Comment));
    }

    #[test]
    fn an_unclosed_math_block_does_not_swallow_following_markdown() {
        let doc = parse(b"$$\nnever closed\n\n# Heading\n\n$$x$$\n").unwrap();
        assert!(
            doc.blocks
                .iter()
                .any(|block| matches!(block, Block::Paragraph(p) if p.heading == Some(1)))
        );
        assert!(doc.blocks.iter().any(|block| matches!(block, Block::Paragraph(p) if
            matches!(&p.runs[..], [Run { content: Inline::Math(math), .. }] if math.source == "$$x$$"))));
    }
}
