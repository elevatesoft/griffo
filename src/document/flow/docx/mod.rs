mod numbering;
mod styles;
pub(super) mod xml;

use std::{
    borrow::Cow,
    collections::HashMap,
    io::{Cursor, Read},
    sync::Arc,
};

use zip::{ZipArchive, result::ZipError};

use super::{
    Block, Cell, FlowDoc, Image, Inline, Link, MAX_BLOCKS, OpenError, Paragraph, Run, RunStyle,
    Table, TableWidth, image, points,
};
use numbering::Numbering;
pub(super) use numbering::label;
use styles::Styles;
use xml::{Node, Xml};

const MAX_UNPACKED: usize = 64 * 1024 * 1024;
const MAX_XML: usize = 24 * 1024 * 1024;
pub(super) const MAX_IMAGE: usize = 8 * 1024 * 1024;
const MAX_COLUMNS: usize = 64;
const PROGRESSIVE_XML_BYTES: usize = 512 * 1024;
const PREVIEW_CHILDREN: usize = 40;

pub(super) struct Package<'a> {
    zip: ZipArchive<Cursor<&'a [u8]>>,
    remaining: usize,
}

impl<'a> Package<'a> {
    pub(super) fn new(data: &'a [u8]) -> Result<Self, OpenError> {
        let zip = ZipArchive::new(Cursor::new(data)).map_err(|_| OpenError::Damaged)?;
        if zip.len() > 4096 {
            return Err(OpenError::TooLarge);
        }
        Ok(Self {
            zip,
            remaining: MAX_UNPACKED,
        })
    }

    pub(super) fn bytes(&mut self, path: &str, max: usize) -> Result<Option<Vec<u8>>, OpenError> {
        let entry = match self.zip.by_name(path) {
            Ok(entry) => entry,
            Err(ZipError::FileNotFound) => return Ok(None),
            Err(ZipError::UnsupportedArchive(_)) => return Err(OpenError::Unsupported),
            Err(_) => return Err(OpenError::Damaged),
        };
        let limit = self.remaining.min(max);
        if entry.size() > limit as u64 {
            return Err(OpenError::TooLarge);
        }
        let mut bytes = Vec::new();
        entry
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| OpenError::Damaged)?;
        self.remaining = self.remaining.saturating_sub(bytes.len());
        if bytes.len() > limit {
            return Err(OpenError::TooLarge);
        }
        Ok(Some(bytes))
    }

    pub(super) fn xml(&mut self, path: &str) -> Result<Option<String>, OpenError> {
        self.bytes(path, MAX_XML)?
            .map(|b| {
                if b.starts_with(b"\xff\xfe") || b.starts_with(b"\xfe\xff") {
                    return Ok(super::text::decode(&b).into_owned());
                }
                String::from_utf8(b).map_err(|_| OpenError::Damaged)
            })
            .transpose()
    }
}

struct Relation {
    kind: String,
    target: String,
    external: bool,
}

#[derive(Default)]
struct Relations(HashMap<String, Relation>);

impl Relations {
    fn read(package: &mut Package<'_>, part: &str) -> Result<Self, OpenError> {
        let (parent, name) = part.rsplit_once('/').unwrap_or(("", part));
        let relationships = if part.is_empty() {
            "_rels/.rels".into()
        } else if parent.is_empty() {
            format!("_rels/{name}.rels")
        } else {
            format!("{parent}/_rels/{name}.rels")
        };
        let Some(source) = package.xml(&relationships)? else {
            return Ok(Self::default());
        };
        let xml = Xml::parse(&source)?;
        let mut result = HashMap::new();
        for n in xml
            .root()
            .children()
            .filter(|n| n.name() == "Relationship")
            .take(4096)
        {
            let (Some(id), Some(kind), Some(target)) =
                (n.attr("Id"), n.attr("Type"), n.attr("Target"))
            else {
                continue;
            };
            if id.len() > 256 || kind.len() > 256 || target.len() > 4096 {
                continue;
            }
            let external = n
                .attr("TargetMode")
                .is_some_and(|mode| mode.eq_ignore_ascii_case("External"));
            let Ok(target) = quick_xml::escape::unescape(target) else {
                continue;
            };
            let normalized = if external {
                Some(target.into_owned())
            } else {
                relative(part, &target)
            };
            if let Some(target) = normalized {
                result.insert(
                    id.into(),
                    Relation {
                        kind: kind.rsplit('/').next().unwrap_or(kind).into(),
                        target,
                        external,
                    },
                );
            }
        }
        Ok(Self(result))
    }

    fn part(&self, kind: &str) -> Option<&str> {
        self.0
            .values()
            .find(|rel| !rel.external && rel.kind == kind)
            .map(|rel| rel.target.as_str())
    }
}

pub(super) fn relative(part: &str, target: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(target.len());
    let mut tail = target.as_bytes();
    while let Some((&byte, rest)) = tail.split_first() {
        if byte == b'%' {
            let hex = std::str::from_utf8(rest.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            tail = rest.get(2..)?;
        } else {
            bytes.push(byte);
            tail = rest;
        }
    }
    let decoded = std::str::from_utf8(&bytes).ok()?;
    if decoded.starts_with("//")
        || decoded.contains(['\\', ':', '?', '#'])
        || decoded.chars().any(char::is_control)
    {
        return None;
    }
    let (parent, _) = part.rsplit_once('/').unwrap_or(("", ""));
    let mut path: Vec<_> = if decoded.starts_with('/') || parent.is_empty() {
        Vec::new()
    } else {
        parent.split('/').collect()
    };
    for component in decoded.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                path.pop()?;
            }
            s => path.push(s),
        }
    }
    (!path.is_empty()).then(|| path.join("/"))
}

pub(super) fn parse(data: &[u8]) -> Result<FlowDoc, OpenError> {
    read(data, None)
}

pub(super) fn read(
    data: &[u8],
    mut preview: Option<&mut dyn FnMut(FlowDoc)>,
) -> Result<FlowDoc, OpenError> {
    let mut package = Package::new(data)?;
    let root = Relations::read(&mut package, "")?;
    let part = root.part("officeDocument").unwrap_or("word/document.xml");
    let relations = Relations::read(&mut package, part)?;
    let document = package.xml(part)?.ok_or(OpenError::Damaged)?;
    let style_source = package.xml(relations.part("styles").unwrap_or("word/styles.xml"))?;
    let number_source = package.xml(relations.part("numbering").unwrap_or("word/numbering.xml"))?;
    let theme_source = package.xml(relations.part("theme").unwrap_or("word/theme/theme1.xml"))?;
    let foot_part = relations
        .part("footnotes")
        .unwrap_or("word/footnotes.xml")
        .to_owned();
    let style_xml = style_source.as_deref().map(Xml::parse).transpose()?;
    let number_xml = number_source.as_deref().map(Xml::parse).transpose()?;
    let theme_xml = theme_source.as_deref().map(Xml::parse).transpose()?;
    let progressive = preview.is_some() && document.len() >= PROGRESSIVE_XML_BYTES;
    let prefix = if progressive {
        Xml::prefix(&document)?
    } else {
        None
    };
    let mut reader = Document {
        package,
        styles: Styles::new(
            style_xml.as_ref().map(Xml::root),
            theme_xml.as_ref().map(Xml::root),
        ),
        numbering: Numbering::new(number_xml.as_ref().map(Xml::root)),
        relations,
        images: HashMap::new(),
        pixels: 0,
        count: 0,
        notes: HashMap::new(),
    };
    let mut consumed = 0;
    let mut cap = None;
    if let Some(body) = prefix.as_ref().and_then(|xml| xml.root().child("body"))
        && let Some(width) = body_width(body)
    {
        consumed = send_preview(&mut reader, body, Some(width), &mut cap, &mut preview)?;
    }
    let full = Xml::parse(&document)?;
    let body = full.root().child("body").ok_or(OpenError::Damaged)?;
    let width = body_width(body);
    if progressive && consumed == 0 {
        consumed = send_preview(&mut reader, body, width, &mut cap, &mut preview)?;
    }
    let mut blocks = Vec::new();
    reader.append_blocks(body.children().skip(consumed), None, &mut blocks, &mut cap)?;
    blocks.extend(cap.map(Block::Paragraph));
    if let Some(notes) = reader.package.xml(&foot_part)? {
        reader.relations = Relations::read(&mut reader.package, &foot_part)?;
        reader.footnotes(Xml::parse(&notes)?.root(), &mut blocks)?;
    }
    Ok(FlowDoc {
        blocks,
        width,
        ..FlowDoc::default()
    })
}

fn send_preview<'x>(
    reader: &mut Document<'_, 'x>,
    body: Node<'x>,
    width: Option<f64>,
    cap: &mut Option<Paragraph>,
    preview: &mut Option<&mut dyn FnMut(FlowDoc)>,
) -> Result<usize, OpenError> {
    let mut blocks = Vec::new();
    let mut read = 0;
    reader.append_blocks(
        body.children()
            .take(PREVIEW_CHILDREN)
            .inspect(|_| read += 1),
        None,
        &mut blocks,
        cap,
    )?;
    if !blocks.is_empty()
        && let Some(preview) = preview.take()
    {
        preview(FlowDoc {
            blocks,
            width,
            ..FlowDoc::default()
        });
    }
    Ok(read)
}

fn body_width(body: Node<'_>) -> Option<f64> {
    body.children()
        .filter_map(|n| match n.name() {
            "sectPr" => Some(n),
            "p" => n.child("pPr")?.child("sectPr"),
            _ => None,
        })
        .find_map(column_width)
}

fn column_width(section: Node<'_>) -> Option<f64> {
    let width = num(section.child("pgSz")?.attr("w"))?;
    let margins = section.child("pgMar");
    let margin = |side| margins.and_then(|n| num(n.attr(side))).unwrap_or(1440);
    let available = width
        .saturating_sub(margin("left"))
        .saturating_sub(margin("right"))
        .saturating_sub(margins.and_then(|n| num(n.attr("gutter"))).unwrap_or(0));
    (available > 0).then(|| points(available).clamp(120.0, 1600.0))
}

struct Document<'p, 'x> {
    package: Package<'p>,
    styles: Styles<'x>,
    numbering: Numbering<'x>,
    relations: Relations,
    images: HashMap<String, Option<(Image, u64)>>,
    pixels: u64,
    count: usize,
    notes: HashMap<i32, usize>,
}

impl<'x> Document<'_, 'x> {
    fn blocks(&mut self, root: Node<'x>, table: Option<Node<'x>>) -> Result<Vec<Block>, OpenError> {
        let mut blocks = Vec::new();
        let mut cap = None;
        self.append_blocks(root.children(), table, &mut blocks, &mut cap)?;
        blocks.extend(cap.map(Block::Paragraph));
        Ok(blocks)
    }

    fn append_blocks(
        &mut self,
        nodes: impl Iterator<Item = Node<'x>>,
        table: Option<Node<'x>>,
        blocks: &mut Vec<Block>,
        drop_cap: &mut Option<Paragraph>,
    ) -> Result<(), OpenError> {
        for n in nodes {
            let block = match n.name() {
                "p" => {
                    let mut p = self.paragraph(n, table);
                    if n.child("pPr")
                        .and_then(|n| n.child("framePr"))
                        .is_some_and(|n| matches!(n.attr("dropCap"), Some("drop" | "margin")))
                    {
                        self.count += 1;
                        if self.count > MAX_BLOCKS {
                            return Err(OpenError::TooLarge);
                        }
                        if let Some(cap) = drop_cap.replace(p) {
                            blocks.push(Block::Paragraph(cap));
                        }
                        continue;
                    }
                    if let Some(first) = p.runs.first()
                        && let Some(mut cap) = drop_cap.take()
                    {
                        for r in &mut cap.runs {
                            r.style.size = first.style.size;
                        }
                        cap.runs.append(&mut p.runs);
                        p.runs = cap.runs;
                        p.anchors.append(&mut cap.anchors);
                    }
                    Block::Paragraph(p)
                }
                "tbl" => {
                    if let Some(cap) = drop_cap.take() {
                        blocks.push(Block::Paragraph(cap));
                    }
                    Block::Table(self.table(n)?)
                }
                _ => {
                    if let Some(content) = wrapper(n) {
                        self.append_blocks(content.children(), table, blocks, drop_cap)?;
                    }
                    continue;
                }
            };
            self.count += 1;
            if self.count > MAX_BLOCKS {
                return Err(OpenError::TooLarge);
            }
            blocks.push(block);
        }
        Ok(())
    }

    fn paragraph(&mut self, node: Node<'x>, table: Option<Node<'x>>) -> Paragraph {
        let props = node.child("pPr");
        let id = props.and_then(|n| n.child("pStyle")).and_then(Node::value);
        let style = id.and_then(|id| self.styles.get(id));
        let (marker, num_props) = Numbering::membership(props, style, &self.styles)
            .map(|(id, level)| self.numbering.marker(id, level))
            .unwrap_or_default();
        let (mut para, run, mut heading) =
            self.styles.paragraph_layers(style, table, props, num_props);
        if heading.is_none() {
            heading = id
                .and_then(|id| id.strip_prefix("Heading"))
                .and_then(|id| id.parse::<u8>().ok())
                .filter(|n| (1..=9).contains(n));
        }
        if marker.as_ref().is_some_and(|s| s.ends_with('\t')) && para.left + para.first >= para.left
        {
            para.left += 18.0;
            para.first = -18.0;
        }
        let mut p = Paragraph {
            style: para,
            heading,
            marker,
            ..Paragraph::default()
        };
        self.inlines(node, &mut p, &run, None);
        p
    }

    fn inlines(&mut self, node: Node<'x>, p: &mut Paragraph, base: &RunStyle, link: Option<&Link>) {
        for n in node.children() {
            match n.name() {
                "r" => {
                    let run = self.styles.character(base, n.child("rPr"));
                    self.run_content(n, p, &run, link);
                }
                "hyperlink" => {
                    let dest = n
                        .attr("id")
                        .and_then(|id| self.relations.0.get(id))
                        .filter(|r| r.kind == "hyperlink" && r.external)
                        .and_then(|r| Link::target(&r.target))
                        .or_else(|| {
                            n.attr("anchor")
                                .filter(|s| !s.is_empty() && s.len() <= 512)
                                .map(|anchor| Link::Anchor(anchor.into()))
                        });
                    self.inlines(n, p, base, dest.as_ref().or(link));
                }
                "bookmarkStart" => {
                    if let Some(name) = n.attr("name").filter(|s| !s.is_empty() && s.len() <= 512) {
                        p.anchors.push(name.into());
                    }
                }
                "fldSimple" => self.inlines(n, p, base, link),
                _ => {
                    if let Some(content) = wrapper(n) {
                        self.inlines(content, p, base, link);
                    }
                }
            }
        }
    }

    fn run_content(
        &mut self,
        n: Node<'x>,
        p: &mut Paragraph,
        style: &RunStyle,
        link: Option<&Link>,
    ) {
        for n in n.children() {
            match n.name() {
                "t" => p.push(&n.text(), style, link),
                "tab" | "ptab" => p.push("\t", style, link),
                "br" if !matches!(n.attr("type"), Some("page" | "column")) => {
                    p.push("\u{2028}", style, link)
                }
                "cr" => p.push("\u{2028}", style, link),
                "noBreakHyphen" => p.push("\u{2011}", style, link),
                "softHyphen" => p.push("\u{00ad}", style, link),
                "sym" => {
                    if let Some(c) = n
                        .attr("char")
                        .and_then(|s| u32::from_str_radix(s, 16).ok())
                        .and_then(char::from_u32)
                    {
                        let mut style = style.clone();
                        style.font = n
                            .attr("font")
                            .filter(|s| s.len() <= 128)
                            .map(Arc::from)
                            .or(style.font);
                        p.push(c.encode_utf8(&mut [0; 4]), &style, link);
                    }
                }
                "footnoteReference" => {
                    if let Some(id) = num(n.attr("id")).filter(|&i| i >= 0) {
                        let next = self.notes.len() + 1;
                        let index = *self.notes.entry(id).or_insert(next);
                        let mut style = style.clone();
                        style.script = 1;
                        p.push(
                            &index.to_string(),
                            &style,
                            Some(&Link::Anchor(format!("griffo:note:{id}").into())),
                        );
                    }
                }
                "drawing" | "pict" => {
                    if let Some(image) = self.picture(n) {
                        p.runs.push(Run {
                            content: Inline::Image(image),
                            style: style.clone(),
                            link: None,
                        });
                    } else if let Some(alt) = alt(n) {
                        p.push(&alt, style, link);
                    }
                }
                _ => {
                    if let Some(content) = wrapper(n) {
                        self.run_content(content, p, style, link);
                    }
                }
            }
        }
    }

    fn picture(&mut self, node: Node<'x>) -> Option<Image> {
        let id = node.descendants().find_map(|n| match n.name() {
            "blip" => n.attr("embed"),
            "imagedata" => n.attr("id"),
            _ => None,
        })?;
        let relation = self
            .relations
            .0
            .get(id)
            .filter(|r| r.kind == "image" && !r.external)?;
        let target = &relation.target;
        let cached = self.images.entry(target.clone()).or_insert_with(|| {
            let bytes = self.package.bytes(target, MAX_IMAGE).ok().flatten()?;
            image::embedded(bytes)
        });
        let (mut image, pixels) = cached.clone()?;
        self.pixels = self.pixels.saturating_add(pixels);
        if self.pixels > image::MAX_DOCUMENT_PIXELS {
            return None;
        }
        if let Some((cx, cy)) = node
            .descendants()
            .filter(|n| n.name() == "extent")
            .find_map(|n| Some((num(n.attr("cx"))?, num(n.attr("cy"))?)))
            .filter(|&(x, y)| x > 0 && y > 0)
        {
            image.width = f64::from(cx) / 12_700.0;
            image.height = f64::from(cy) / 12_700.0;
        }
        image.alt = alt(node).map(Cow::into_owned);
        Some(image)
    }

    fn table(&mut self, node: Node<'x>) -> Result<Table, OpenError> {
        let mut table = Table::default();
        if let Some(grid) = node.child("tblGrid") {
            table.grid = grid
                .children()
                .filter(|n| n.name() == "gridCol")
                .take(MAX_COLUMNS)
                .map(|n| points(num(n.attr("w")).unwrap_or(0)).max(0.0))
                .collect();
            table.columns = table.grid.len();
        }
        table.width = node
            .child("tblPr")
            .and_then(|n| n.child("tblW"))
            .and_then(|n| {
                let value = num(n.attr("w")).filter(|&n| n > 0)?;
                match n.attr("type") {
                    Some("dxa") => Some(TableWidth::Points(points(value))),
                    Some("pct") => Some(TableWidth::Fraction((f64::from(value) / 5000.0).min(1.0))),
                    _ => None,
                }
            });
        let style = node
            .child("tblPr")
            .and_then(|n| n.child("tblStyle"))
            .and_then(Node::value)
            .and_then(|id| self.styles.get(id));
        let mut previous = [None; MAX_COLUMNS];
        for (row, tr) in node
            .children()
            .flat_map(table_rows)
            .filter(|tr| tr.child("trPr").and_then(|n| n.child("del")).is_none())
            .enumerate()
        {
            let mut next = [None; MAX_COLUMNS];
            let mut col = tr
                .child("trPr")
                .and_then(|p| p.child("gridBefore"))
                .and_then(|n| num(n.value()))
                .unwrap_or(0)
                .clamp(0, (MAX_COLUMNS - 1) as i32) as usize;
            let mut left: Option<usize> = None;
            for tc in tr.children().flat_map(table_cells) {
                let props = tc.child("tcPr");
                let span = props
                    .and_then(|p| p.child("gridSpan"))
                    .and_then(|p| num(p.value()))
                    .unwrap_or(1)
                    .clamp(1, MAX_COLUMNS as i32) as usize;
                let end = (col + span).min(MAX_COLUMNS);
                let blocks = self.blocks(tc, style)?;
                if col == MAX_COLUMNS {
                    if let Some(i) = left {
                        table.cells[i].blocks.extend(blocks);
                    }
                    continue;
                }
                let vertical = props.and_then(|n| n.child("vMerge"));
                let horizontal = props.and_then(|n| n.child("hMerge"));
                let above: Option<usize> = previous[col];
                let continuation = above.filter(|&i| {
                    let cell: &Cell = &table.cells[i];
                    vertical.is_some_and(|v| v.value() != Some("restart"))
                        && cell.column == col
                        && cell.columns == end - col
                        && cell.row + cell.rows == row
                });
                let left_merge =
                    left.filter(|_| horizontal.is_some_and(|n| n.value() != Some("restart")));
                if let Some(i) = continuation {
                    let cell = &mut table.cells[i];
                    cell.rows += 1;
                    cell.blocks.extend(blocks.into_iter().filter(nonempty));
                    next[col..end].fill(Some(i));
                    left = Some(i);
                } else if let Some(i) = left_merge.filter(|&i| table.cells[i].row == row) {
                    table.cells[i].columns += end - col;
                    table.cells[i]
                        .blocks
                        .extend(blocks.into_iter().filter(nonempty));
                    if vertical.is_some() {
                        next[col..end].fill(Some(i));
                    }
                } else {
                    let i = table.cells.len();
                    table.cells.push(Cell {
                        row,
                        column: col,
                        rows: 1,
                        columns: end - col,
                        blocks,
                    });
                    self.count += 1;
                    if self.count > MAX_BLOCKS {
                        return Err(OpenError::TooLarge);
                    }
                    if vertical.is_some_and(|v| v.value() == Some("restart")) {
                        next[col..end].fill(Some(i));
                    }
                    left = Some(i);
                }
                col = end;
            }
            table.columns = table.columns.max(col);
            previous = next;
        }
        Ok(table)
    }

    fn footnotes(&mut self, root: Node<'x>, blocks: &mut Vec<Block>) -> Result<(), OpenError> {
        let mut found = Vec::new();
        for note in root.children().filter(|n| n.name() == "footnote") {
            if let Some((id, index)) =
                num(note.attr("id")).and_then(|id| self.notes.get(&id).map(|&i| (id, i)))
            {
                let marker = Paragraph {
                    marker: Some(format!("{index}. ")),
                    anchors: vec![format!("griffo:note:{id}")],
                    ..Paragraph::default()
                };
                let mut note = self.blocks(note, None)?;
                if let Some(Block::Paragraph(p)) = note.first_mut() {
                    p.marker = marker.marker;
                    p.anchors.extend(marker.anchors);
                } else {
                    note.insert(0, Block::Paragraph(marker));
                }
                found.push((index, note));
            }
        }
        if !found.is_empty() {
            let mut title = Paragraph {
                heading: Some(2),
                ..Paragraph::default()
            };
            title.style.before = 18.0;
            title.style.after = 8.0;
            title.push(
                "Footnotes",
                &RunStyle {
                    bold: true,
                    ..RunStyle::default()
                },
                None,
            );
            blocks.push(Block::Paragraph(title));
            found.sort_by_key(|(i, _)| *i);
            blocks.extend(found.into_iter().flat_map(|(_, note)| note));
        }
        Ok(())
    }
}

fn nonempty(block: &Block) -> bool {
    !matches!(block, Block::Paragraph(p) if p.runs.is_empty())
}

fn wrapper(n: Node<'_>) -> Option<Node<'_>> {
    match n.name() {
        "ins" | "moveTo" | "customXml" | "smartTag" => Some(n),
        "sdt" => n.child("sdtContent"),
        "AlternateContent" => n.child("Choice").or_else(|| n.child("Fallback")),
        _ => None,
    }
}

fn table_rows(n: Node<'_>) -> Vec<Node<'_>> {
    if n.name() == "tr" {
        vec![n]
    } else {
        wrapper(n)
            .map(|n| n.children().flat_map(table_rows).collect())
            .unwrap_or_default()
    }
}

fn table_cells(n: Node<'_>) -> Vec<Node<'_>> {
    if n.name() == "tc" {
        vec![n]
    } else {
        wrapper(n)
            .map(|n| n.children().flat_map(table_cells).collect())
            .unwrap_or_default()
    }
}

fn alt(n: Node<'_>) -> Option<Cow<'_, str>> {
    n.descendants()
        .find(|n| matches!(n.name(), "docPr" | "cNvPr"))
        .and_then(|n| n.attr("descr").or_else(|| n.attr("title")))
        .filter(|s| !s.is_empty() && s.len() <= 512)
        .and_then(|s| quick_xml::escape::unescape(s).ok())
}

fn num(value: Option<&str>) -> Option<i32> {
    value?.parse().ok()
}

#[cfg(test)]
mod tests;
