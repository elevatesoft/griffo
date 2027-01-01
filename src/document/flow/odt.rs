use std::{borrow::Cow, collections::HashMap, sync::Arc};

use quick_xml::{Reader, escape::unescape, events::Event};

use super::{
    Alignment, Block, Cell, FlowDoc, Image, Inline, Link, MAX_BLOCKS, OpenError, Paragraph, Run,
    RunStyle, Table,
    docx::{
        MAX_IMAGE, Package, label, relative,
        xml::{Node, Xml},
    },
    html::percent,
    image, markdown,
};

const MEDIA_TYPE: &[u8] = b"application/vnd.oasis.opendocument.text";
const MAX_TEXT: usize = 24 * 1024 * 1024;
const MAX_COLUMNS: usize = 64;

pub(super) fn parse(data: &[u8]) -> Result<FlowDoc, OpenError> {
    let mut package = Package::new(data)?;
    if let Some(kind) = package.bytes("mimetype", 256)?
        && kind != MEDIA_TYPE
    {
        return Err(OpenError::Unsupported);
    }
    if let Some(manifest) = package.xml("META-INF/manifest.xml")?
        && Xml::parse(&manifest)?
            .root()
            .descendants()
            .any(|n| n.name() == "encryption-data")
    {
        return Err(OpenError::Unsupported);
    }
    let content = package.xml("content.xml")?.ok_or(OpenError::Damaged)?;
    let content = Xml::mixed(&content)?;
    let root = content.root();
    let body = root
        .child("body")
        .and_then(|body| body.child("text"))
        .filter(|_| root.name() == "document-content")
        .ok_or(OpenError::Damaged)?;
    let styles = package.xml("styles.xml")?;
    let styles = styles.as_deref().map(Xml::parse).transpose()?;
    let mut reader = Document {
        package,
        styles: Styles::new(root, styles.as_ref().map(Xml::root)),
        images: HashMap::new(),
        pixels: 0,
        bytes: 0,
        work: 0,
        note_count: 0,
        notes: Vec::new(),
    };
    let mut blocks = reader.blocks(body)?;
    if !reader.notes.is_empty() {
        let mut heading = Paragraph {
            heading: Some(2),
            ..Paragraph::default()
        };
        heading.style.before = 18.0;
        heading.push("Notes", &markdown::heading_style(2), None);
        blocks.push(Block::Paragraph(heading));
        blocks.append(&mut reader.notes);
    }
    Ok(FlowDoc {
        blocks,
        ..FlowDoc::default()
    })
}

#[derive(Default)]
struct Styles<'a> {
    fonts: HashMap<&'a str, &'a str>,
    names: HashMap<(&'a str, &'a str), Node<'a>>,
    lists: HashMap<&'a str, Node<'a>>,
}

impl<'a> Styles<'a> {
    fn new(content: Node<'a>, styles: Option<Node<'a>>) -> Self {
        let mut result = Self::default();
        for root in styles.into_iter().chain([content]) {
            if let Some(declarations) = root.child("font-face-decls") {
                for node in declarations.children() {
                    if let (Some(name), Some(family)) =
                        (node.attr("name"), node.attr("font-family"))
                    {
                        result.fonts.insert(name, family);
                    }
                }
            }
            for section in root
                .children()
                .filter(|n| matches!(n.name(), "styles" | "automatic-styles"))
            {
                for node in section.children() {
                    match node.name() {
                        "style" | "default-style" => {
                            if let Some(family) = node.attr("family") {
                                result
                                    .names
                                    .insert((family, node.attr("name").unwrap_or("")), node);
                            }
                        }
                        "list-style" => {
                            if let Some(name) = node.attr("name") {
                                result.lists.insert(name, node);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        result
    }

    fn chain(&self, family: &str, name: &str) -> Vec<Node<'a>> {
        let mut chain = Vec::new();
        let mut next = self.names.get(&(family, name)).copied();
        while let Some(style) = next {
            if style.attr("name").is_none() || chain.len() == 16 {
                break;
            }
            chain.push(style);
            next = style
                .attr("parent-style-name")
                .and_then(|name| self.names.get(&(family, name)).copied());
        }
        chain.reverse();
        if let Some(base) = self.names.get(&(family, "")) {
            chain.insert(0, *base);
        }
        chain
    }

    fn text_style(&self, r: &mut RunStyle, n: Node<'_>) {
        if let Some(font) = n.attr("font-family").or_else(|| {
            n.attr("font-name")
                .and_then(|name| self.fonts.get(name).copied())
        }) && let Ok(font) = unescape(font)
        {
            r.font = Some(Arc::from(font.trim_matches(['\'', '"'])));
        }
        if let Some(raw) = n.attr("font-size") {
            let size = percentage(raw).map(|p| r.size * p).or_else(|| length(raw));
            if let Some(size) = size {
                r.size = size.clamp(4.0, 144.0);
            }
        }
        if let Some(value) = n.attr("font-weight") {
            r.bold = value == "bold" || value.parse::<u16>().is_ok_and(|weight| weight >= 600);
        }
        if let Some(value) = n.attr("font-style") {
            r.italic = matches!(value, "italic" | "oblique");
        }
        if let Some(value) = n.attr("text-underline-style") {
            r.underline = value != "none";
        }
        if let Some(value) = n.attr("text-line-through-style") {
            r.strike = value != "none";
        }
        if let Some(value) = n.attr("font-variant") {
            r.small_caps = value == "small-caps";
        }
        if let Some(value) = n.attr("text-transform") {
            r.all_caps = value == "uppercase";
        }
        if let Some(value) = n
            .attr("text-position")
            .and_then(|s| s.split_whitespace().next())
        {
            r.script = match value {
                "super" => 1,
                "sub" => -1,
                value => percentage(value).map_or(0, |p| {
                    if p > 0.0 {
                        1
                    } else if p < 0.0 {
                        -1
                    } else {
                        0
                    }
                }),
            };
        }
        if let Some(value) = n.attr("color") {
            r.color = color(value);
        }
        if let Some(value) = n.attr("background-color") {
            r.background = color(value);
        }
    }
}

struct Document<'a, 'b> {
    package: Package<'b>,
    styles: Styles<'a>,
    images: HashMap<String, Option<Image>>,
    pixels: u64,
    bytes: usize,
    work: usize,
    note_count: usize,
    notes: Vec<Block>,
}

#[derive(Default)]
struct White {
    space: bool,
    line_text: bool,
}

impl Document<'_, '_> {
    fn step(&mut self) -> Result<(), OpenError> {
        self.work += 1;
        if self.work > MAX_BLOCKS {
            return Err(OpenError::TooLarge);
        }
        Ok(())
    }

    fn charge(&mut self, bytes: usize) -> Result<(), OpenError> {
        self.bytes += bytes;
        if self.bytes > MAX_TEXT {
            return Err(OpenError::TooLarge);
        }
        Ok(())
    }

    fn blocks(&mut self, node: Node<'_>) -> Result<Vec<Block>, OpenError> {
        let mut blocks = Vec::new();
        for child in node.children() {
            match child.name() {
                "p" | "h" => blocks.push(Block::Paragraph(self.paragraph(child)?)),
                "list" => self.list(child, 1, None, &mut blocks)?,
                "table" => {
                    if let Some(table) = self.table(child)? {
                        blocks.push(Block::Table(table));
                    }
                }
                "section" => blocks.append(&mut self.blocks(child)?),
                _ => {}
            }
        }
        Ok(blocks)
    }

    fn paragraph(&mut self, node: Node<'_>) -> Result<Paragraph, OpenError> {
        self.step()?;
        let mut p = Paragraph::default();
        if node.name() == "h" {
            p.heading = Some(number(node, "outline-level", 1).clamp(1, 10) as u8);
            p.style.before = 10.0;
            p.style.after = 6.0;
        }
        let mut run = p.heading.map(markdown::heading_style).unwrap_or_default();
        for style in self
            .styles
            .chain("paragraph", node.attr("style-name").unwrap_or(""))
        {
            if let Some(props) = style.child("paragraph-properties") {
                apply_paragraph(&mut p, props);
            }
            if let Some(props) = style.child("text-properties") {
                self.styles.text_style(&mut run, props);
            }
        }
        self.inline(node, &mut p, &run, None, &mut White::default())?;
        Ok(p)
    }

    fn inline(
        &mut self,
        node: Node<'_>,
        p: &mut Paragraph,
        run: &RunStyle,
        link: Option<&Link>,
        white: &mut White,
    ) -> Result<(), OpenError> {
        for (text, child) in node.mixed_children() {
            if !text.is_empty() {
                let text = mixed_text(text)?;
                let mut normalized = String::with_capacity(text.len());
                for c in text.chars() {
                    if matches!(c, ' ' | '\n' | '\r' | '\t') {
                        white.space = white.line_text;
                    } else {
                        if std::mem::take(&mut white.space) {
                            normalized.push(' ');
                        }
                        normalized.push(c);
                        white.line_text = true;
                    }
                }
                self.charge(normalized.len())?;
                p.push(&normalized, run, link);
            }
            let Some(child) = child else { continue };
            match child.name() {
                "s" | "tab" | "line-break" => {
                    white.space = false;
                    let value = match child.name() {
                        "s" => {
                            let count = number(child, "c", 1);
                            if count > 4096 {
                                return Err(OpenError::TooLarge);
                            }
                            Cow::Owned(" ".repeat(count.max(1)))
                        }
                        "tab" => Cow::Borrowed("\t"),
                        _ => Cow::Borrowed("\n"),
                    };
                    white.line_text = child.name() != "line-break";
                    self.charge(value.len())?;
                    p.push(&value, run, link);
                }
                "span" | "a" => {
                    let mut styled = run.clone();
                    for style in self
                        .styles
                        .chain("text", child.attr("style-name").unwrap_or(""))
                    {
                        if let Some(props) = style.child("text-properties") {
                            self.styles.text_style(&mut styled, props);
                        }
                    }
                    let target = if child.name() == "a" {
                        attr(child, "href").and_then(|href| link_target(&href))
                    } else {
                        None
                    };
                    self.inline(child, p, &styled, target.as_ref().or(link), white)?;
                }
                "bookmark" | "bookmark-start" | "reference-mark" | "reference-mark-start" => {
                    if let Some(name) = attr(child, "name").filter(|name| name.len() <= 4096) {
                        p.anchors.push(name.into_owned());
                    }
                }
                "note" => {
                    before_object(p, white, run, link);
                    self.note(p, child, run)?;
                }
                "frame" => {
                    before_object(p, white, run, link);
                    self.frame(p, child, run, link)?;
                }
                "page-number" | "page-count" | "date" | "time" | "title" | "bookmark-ref"
                | "reference-ref" | "sequence" | "variable-get" => {
                    self.inline(child, p, run, link, white)?
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn note(&mut self, p: &mut Paragraph, node: Node<'_>, run: &RunStyle) -> Result<(), OpenError> {
        let Some(body) = node.child("note-body") else {
            return Ok(());
        };
        self.note_count += 1;
        let id = self.note_count;
        let title = node
            .child("note-citation")
            .and_then(|n| n.mixed_children().next())
            .and_then(|(text, _)| mixed_text(text).ok())
            .filter(|text| !text.trim().is_empty() && text.len() <= 64)
            .map_or_else(|| id.to_string(), |text| text.trim().to_owned());
        let target = format!("odt-note:{id}");
        let back = format!("odt-noteref:{id}");
        p.anchors.push(back.clone());
        let mut raised = run.clone();
        raised.script = 1;
        p.push(
            &title,
            &raised,
            Some(&Link::Anchor(Arc::from(target.as_str()))),
        );
        let mut blocks = self.blocks(body)?;
        if let Some(Block::Paragraph(first)) = blocks.first_mut() {
            first.anchors.push(target);
            let mut prefix = Paragraph::default();
            prefix.push(
                &title,
                &RunStyle::default(),
                Some(&Link::Anchor(back.into())),
            );
            prefix.push("  ", &RunStyle::default(), None);
            prefix.runs.append(&mut first.runs);
            first.runs = prefix.runs;
        } else {
            self.step()?;
            let mut first = Paragraph {
                anchors: vec![target],
                ..Paragraph::default()
            };
            first.push(
                &title,
                &RunStyle::default(),
                Some(&Link::Anchor(back.into())),
            );
            blocks.insert(0, Block::Paragraph(first));
        }
        self.notes.append(&mut blocks);
        Ok(())
    }

    fn frame(
        &mut self,
        p: &mut Paragraph,
        node: Node<'_>,
        run: &RunStyle,
        link: Option<&Link>,
    ) -> Result<(), OpenError> {
        let alt = node
            .children()
            .find(|n| matches!(n.name(), "desc" | "title"))
            .and_then(|n| n.mixed_children().next())
            .and_then(|(text, _)| mixed_text(text).ok())
            .map(|text| text.trim().chars().take(512).collect::<String>())
            .filter(|text| !text.is_empty());
        if let Some(mut picture) = node
            .children()
            .filter(|n| n.name() == "image")
            .filter_map(|n| relative("", &attr(n, "href")?))
            .find_map(|path| self.image(&path))
        {
            let width = node.attr("width").and_then(length).filter(|n| *n > 0.0);
            let height = node.attr("height").and_then(length).filter(|n| *n > 0.0);
            let ratio = picture.width / picture.height;
            picture.width = width
                .or_else(|| height.map(|h| h * ratio))
                .unwrap_or(picture.width);
            picture.height = height
                .or_else(|| width.map(|w| w / ratio))
                .unwrap_or(picture.height);
            picture.alt = alt;
            p.runs.push(Run {
                content: Inline::Image(picture),
                style: run.clone(),
                link: link.cloned(),
            });
        } else if let Some(alt) = alt {
            self.charge(alt.len())?;
            p.push(&alt, run, link);
        }
        Ok(())
    }

    fn image(&mut self, path: &str) -> Option<Image> {
        if let Some(image) = self.images.get(path) {
            return image.clone();
        }
        let image = self
            .package
            .bytes(path, MAX_IMAGE)
            .ok()
            .flatten()
            .and_then(image::embedded)
            .and_then(|(image, pixels)| {
                if self.pixels + pixels > image::MAX_DOCUMENT_PIXELS {
                    return None;
                }
                self.pixels += pixels;
                Some(image)
            });
        self.images.insert(path.into(), image.clone());
        image
    }

    fn list(
        &mut self,
        node: Node<'_>,
        depth: usize,
        inherited: Option<&str>,
        out: &mut Vec<Block>,
    ) -> Result<(), OpenError> {
        let style_name = node.attr("style-name").or(inherited);
        let style = style_name
            .and_then(|name| self.styles.lists.get(name))
            .and_then(|style| style.children().find(|n| number(*n, "level", 1) == depth));
        let mut next = style
            .map_or(1, |n| number(n, "start-value", 1))
            .min(1_000_000);
        for item in node
            .children()
            .filter(|n| matches!(n.name(), "list-item" | "list-header"))
        {
            let mut first = item.name() == "list-item";
            if first {
                next = number(item, "start-value", next).min(1_000_000);
            }
            for child in item.children() {
                match child.name() {
                    "p" | "h" => {
                        let mut p = self.paragraph(child)?;
                        p.style.left += 24.0 * depth.min(MAX_COLUMNS) as f64;
                        if std::mem::take(&mut first) {
                            p.style.first = -18.0;
                            p.marker = marker(style, next);
                            next += 1;
                        }
                        out.push(Block::Paragraph(p));
                    }
                    "list" => self.list(child, depth + 1, style_name, out)?,
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn table(&mut self, node: Node<'_>) -> Result<Option<Table>, OpenError> {
        self.step()?;
        let mut table = Table::default();
        let mut row = 0;
        self.rows(node, &mut row, &mut table)?;
        Ok((!table.cells.is_empty()).then_some(table))
    }

    fn rows(
        &mut self,
        parent: Node<'_>,
        row: &mut usize,
        table: &mut Table,
    ) -> Result<(), OpenError> {
        for node in parent.children() {
            match node.name() {
                "table-header-rows" | "table-rows" | "table-row-group" => {
                    self.rows(node, row, table)?
                }
                "table-row" => {
                    let repeat = number(node, "number-rows-repeated", 1);
                    if repeat == 0 || repeat > MAX_BLOCKS - self.work {
                        return Err(OpenError::TooLarge);
                    }
                    for _ in 0..repeat {
                        self.step()?;
                        let mut column = 0;
                        for cell in node
                            .children()
                            .filter(|n| matches!(n.name(), "table-cell" | "covered-table-cell"))
                        {
                            let repeat = number(cell, "number-columns-repeated", 1);
                            if repeat == 0 || repeat > MAX_COLUMNS - column {
                                return Err(OpenError::TooLarge);
                            }
                            for _ in 0..repeat {
                                self.step()?;
                                if cell.name() == "table-cell" {
                                    let columns = number(cell, "number-columns-spanned", 1)
                                        .clamp(1, MAX_COLUMNS - column);
                                    let rows = number(cell, "number-rows-spanned", 1)
                                        .clamp(1, MAX_BLOCKS - *row);
                                    table.columns = table.columns.max(column + columns);
                                    table.cells.push(Cell {
                                        row: *row,
                                        column,
                                        rows,
                                        columns,
                                        blocks: self.blocks(cell)?,
                                    });
                                }
                                column += 1;
                            }
                        }
                        *row += 1;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

fn before_object(p: &mut Paragraph, white: &mut White, run: &RunStyle, link: Option<&Link>) {
    if std::mem::take(&mut white.space) {
        p.push(" ", run, link);
    }
    white.line_text = true;
}

fn attr<'a>(node: Node<'a>, key: &str) -> Option<Cow<'a, str>> {
    unescape(node.attr(key)?).ok()
}

fn number(node: Node<'_>, key: &str, fallback: usize) -> usize {
    node.attr(key)
        .and_then(|n| n.parse().ok())
        .unwrap_or(fallback)
}

fn length(raw: &str) -> Option<f64> {
    let (number, unit) = raw
        .trim()
        .split_at(raw.trim().find(|c: char| c.is_ascii_alphabetic())?);
    let factor = match unit {
        "pt" => 1.0,
        "cm" => 72.0 / 2.54,
        "mm" => 72.0 / 25.4,
        "in" => 72.0,
        "pc" => 12.0,
        "px" => 0.75,
        _ => return None,
    };
    let points = number.parse::<f64>().ok()? * factor;
    points.is_finite().then(|| points.clamp(-2000.0, 2000.0))
}

fn percentage(raw: &str) -> Option<f64> {
    let percent = raw.strip_suffix('%')?.parse::<f64>().ok()?;
    percent
        .is_finite()
        .then(|| percent.clamp(-1000.0, 1000.0) / 100.0)
}

fn color(raw: &str) -> Option<u32> {
    let hex = raw.strip_prefix('#').filter(|value| value.len() == 6)?;
    u32::from_str_radix(hex, 16).ok()
}

fn apply_paragraph(p: &mut Paragraph, node: Node<'_>) {
    let s = &mut p.style;
    if let Some(align) = node.attr("text-align") {
        s.align = match align {
            "center" => Alignment::Center,
            "end" | "right" => Alignment::Right,
            "justify" => Alignment::Justified,
            _ => Alignment::Left,
        };
    }
    for (key, place) in [
        ("margin-top", &mut s.before),
        ("margin-bottom", &mut s.after),
        ("margin-left", &mut s.left),
        ("margin-right", &mut s.right),
        ("text-indent", &mut s.first),
    ] {
        if let Some(value) = node.attr(key).and_then(length) {
            *place = value;
        }
    }
    if let Some(value) = node.attr("line-height") {
        s.line_height = length(value);
        s.line_multiple = percentage(value).map(|value| value.clamp(0.5, 4.0));
    }
}

fn marker(style: Option<Node<'_>>, number: usize) -> Option<String> {
    match style.map(Node::name) {
        Some("list-level-style-number") => {
            let style = style?;
            let kind = match style.attr("num-format").unwrap_or("1") {
                "" => return None,
                "a" => "lowerLetter",
                "A" => "upperLetter",
                "i" => "lowerRoman",
                "I" => "upperRoman",
                _ => "decimal",
            };
            let prefix = attr(style, "num-prefix").unwrap_or_default();
            let suffix = attr(style, "num-suffix").unwrap_or(Cow::Borrowed("."));
            Some(
                format!("{prefix}{}{suffix}", label(number as i32, kind))
                    .chars()
                    .take(64)
                    .collect(),
            )
        }
        Some("list-level-style-bullet") => Some(
            attr(style?, "bullet-char")
                .and_then(|c| c.chars().next())
                .unwrap_or('•')
                .to_string(),
        ),
        _ => Some("•".into()),
    }
}

fn link_target(href: &str) -> Option<Link> {
    if let Some(fragment) = href.strip_prefix('#') {
        return Link::target(&format!("#{}", percent(fragment)));
    }
    let scheme = href.split_once(':')?.0;
    ["http", "https", "mailto"]
        .iter()
        .any(|supported| scheme.eq_ignore_ascii_case(supported))
        .then(|| Link::target(href))
        .flatten()
}

fn mixed_text(raw: &str) -> Result<Cow<'_, str>, OpenError> {
    if !raw.contains('<') {
        return unescape(raw).map_err(|_| OpenError::Damaged);
    }
    let mut text = String::new();
    let mut reader = Reader::from_str(raw);
    loop {
        match reader.read_event().map_err(|_| OpenError::Damaged)? {
            Event::Text(value) => text.push_str(&value.decode().map_err(|_| OpenError::Damaged)?),
            Event::CData(value) => text.push_str(&value.decode().map_err(|_| OpenError::Damaged)?),
            Event::GeneralRef(value) => {
                let value = value.decode().map_err(|_| OpenError::Damaged)?;
                text.push_str(&unescape(&format!("&{value};")).map_err(|_| OpenError::Damaged)?);
            }
            Event::Eof => return Ok(Cow::Owned(text)),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
