use std::{borrow::Cow, ops::Range, sync::Arc};

use windows::{
    Win32::Graphics::DirectWrite::*,
    core::{IUnknown, Interface, PCWSTR, Result, w},
};

use crate::document::{
    OutlineEntry,
    flow::{Alignment, Block, FlowDoc, Inline, Link, Picture, RunStyle, TAB, Token},
};

use super::text_hit;

mod math;
mod table;
pub(super) use math::Formula;
pub(super) use table::Frame;

const DIP_PER_POINT: f32 = 4.0 / 3.0;
const CODE_ADVANCE: f32 = 7.8;
const CODE_LINE: f32 = 21.0;
pub(super) const CODE_MARGIN: f32 = 44.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Text,
    Markdown,
    Book,
}

pub(super) struct CodeFont {
    collection: IDWriteFontCollection,
    loader: IDWriteInMemoryFontFileLoader,
    factory: IDWriteFactory5,
}

impl CodeFont {
    pub fn new(factory: &IDWriteFactory) -> Result<Self> {
        let factory: IDWriteFactory5 = factory.cast()?;
        unsafe {
            let loader = factory.CreateInMemoryFontFileLoader()?;
            factory.RegisterFontFileLoader(&loader)?;
            let collection = (|| {
                let data = crate::fonts::code();
                let file = loader.CreateInMemoryFontFileReference(
                    &factory,
                    data.as_ptr().cast(),
                    data.len() as u32,
                    None::<&IUnknown>,
                )?;
                let builder = factory.CreateFontSetBuilder()?;
                builder.AddFontFile(&file)?;
                let set = builder.CreateFontSet()?;
                factory.CreateFontCollectionFromFontSet(&set)?.cast()
            })();
            match collection {
                Ok(collection) => Ok(Self {
                    collection,
                    loader,
                    factory,
                }),
                Err(error) => {
                    let _ = factory.UnregisterFontFileLoader(&loader);
                    Err(error)
                }
            }
        }
    }
}

impl Drop for CodeFont {
    fn drop(&mut self) {
        unsafe {
            let _ = self.factory.UnregisterFontFileLoader(&self.loader);
        }
    }
}

pub(super) struct Paragraph {
    pub layout: IDWriteTextLayout,
    pub text: Vec<u16>,
    pub heading: Option<u8>,
    pub continues: bool,
    pub tokens: Vec<(DWRITE_TEXT_RANGE, Token)>,
    pub muted: Vec<DWRITE_TEXT_RANGE>,
    pub formulas: Vec<Formula>,
    pub pictures: Vec<Illustration>,
    links: Vec<(Range<usize>, Arc<str>)>,
    pub code: bool,
    wraps: Wraps,
    pub x: f32,
    pub y: f32,
    pub height: f32,
    pub width: f32,
}

impl Paragraph {
    pub fn position(&self, x: f32, y: f32) -> Option<usize> {
        Some(
            self.wraps
                .source(text_hit::position(&self.layout, x, y)?)
                .min(self.text.len()),
        )
    }

    pub fn rects(&self, mut source: Range<usize>, x: f32, y: f32) -> Vec<DWRITE_HIT_TEST_METRICS> {
        if source.is_empty() {
            return Vec::new();
        }
        for attachment in self
            .formulas
            .iter()
            .map(|f| &f.source)
            .chain(self.pictures.iter().map(|p| &p.source))
        {
            if source.start < attachment.end && attachment.start < source.end {
                source.start = source.start.min(attachment.start);
                source.end = source.end.max(attachment.end);
            }
        }
        text_hit::rects(&self.layout, self.wraps.display(source), x, y)
    }

    pub fn display_length(&self) -> u32 {
        self.wraps.start(self.text.len()).max(1) as u32
    }

    pub fn link(&self, x: f32, y: f32) -> Option<&str> {
        self.links.iter().find_map(|(range, target)| {
            self.rects(range.clone(), self.x, self.y)
                .iter()
                .any(|r| {
                    (r.left..r.left + r.width).contains(&x)
                        && (r.top..r.top + r.height).contains(&y)
                })
                .then_some(target.as_ref())
        })
    }

    fn offset_y(&self, offset: usize) -> Result<f32> {
        let mut x = 0.0;
        let mut y = 0.0;
        unsafe {
            self.layout.HitTestTextPosition(
                self.wraps.start(offset) as u32,
                false,
                &mut x,
                &mut y,
                &mut DWRITE_HIT_TEST_METRICS::default(),
            )?;
        }
        Ok(self.y + (y / CODE_LINE).floor() * CODE_LINE)
    }
}

pub(super) struct FlowLayout {
    pub code: bool,
    pub kind: Kind,
    pub names: Vec<(OutlineEntry, f32)>,
    entries: Vec<(usize, OutlineEntry)>,
    anchors: Vec<(String, usize)>,
    pub paragraphs: Vec<Paragraph>,
    pub cells: Vec<Frame>,
    vertical: Vec<(usize, f32)>,
    pub height: f32,
}

impl FlowLayout {
    pub fn padding(&self) -> f32 {
        if self.code { 20.0 } else { 64.0 }
    }

    pub fn margin(&self, grid: super::Grid) -> f32 {
        if self.code {
            grid.snap(CODE_MARGIN)
        } else {
            super::paint::flow_margin(grid)
        }
    }

    pub fn book_contents(&self) -> impl Iterator<Item = &OutlineEntry> {
        self.entries.iter().map(|(_, entry)| entry)
    }

    pub fn destination(&self, name: &str) -> Option<usize> {
        self.anchors
            .iter()
            .find_map(|(anchor, index)| (anchor == name).then_some(*index))
    }

    pub fn book_position(&self, scroll: f32) -> usize {
        self.book_contents()
            .filter_map(|entry| entry.page)
            .filter(|&page| self.paragraphs[page].y <= scroll + 0.01)
            .max_by(|&a, &b| self.paragraphs[a].y.total_cmp(&self.paragraphs[b].y))
            .or_else(|| self.book_contents().next()?.page)
            .unwrap_or_default()
    }

    pub fn last_destination(&self) -> f32 {
        if self.code {
            self.names.last().map_or(0.0, |(_, y)| *y)
        } else {
            self.anchors
                .iter()
                .filter_map(|(_, index)| self.paragraphs.get(*index))
                .map(|paragraph| paragraph.y)
                .fold(0.0, f32::max)
        }
    }

    pub fn visible(&self, top: f32, bottom: f32) -> impl Iterator<Item = usize> + '_ {
        let (start, end) = if self.vertical.is_empty() {
            (
                self.paragraphs.partition_point(|p| p.y + p.height < top),
                self.paragraphs.partition_point(|p| p.y < bottom),
            )
        } else {
            (
                self.vertical.partition_point(|(_, end)| *end < top),
                self.vertical
                    .partition_point(|(i, _)| self.paragraphs[*i].y < bottom),
            )
        };
        (start..end).map(|i| self.vertical.get(i).map_or(i, |&(index, _)| index))
    }

    pub fn paragraph_at(&self, x: f32, y: f32) -> Option<usize> {
        let last = self.paragraphs.len().checked_sub(1)?;
        if self.vertical.is_empty() {
            return Some(
                self.paragraphs
                    .partition_point(|p| p.y + p.height <= y)
                    .min(last),
            );
        }
        let distance = |i: usize| {
            let p = &self.paragraphs[i];
            (p.x - x).max(0.0)
                + (x - p.x - p.width).max(0.0)
                + (p.y - y).max(0.0)
                + (y - p.y - p.height).max(0.0)
        };
        self.visible(y - 0.01, y + 0.01)
            .min_by(|&a, &b| distance(a).total_cmp(&distance(b)))
            .or_else(|| {
                let at = self
                    .vertical
                    .partition_point(|(i, _)| self.paragraphs[*i].y < y);
                self.vertical.get(at.min(last)).map(|&(i, _)| i)
            })
    }

    fn order_by_height(&mut self) {
        if !self.cells.is_empty() {
            self.vertical = (0..self.paragraphs.len()).map(|i| (i, 0.0)).collect();
            self.vertical.sort_unstable_by(|&(a, _), &(b, _)| {
                self.paragraphs[a]
                    .y
                    .total_cmp(&self.paragraphs[b].y)
                    .then(a.cmp(&b))
            });
            let mut end = 0.0_f32;
            for (index, bottom) in &mut self.vertical {
                let p = &self.paragraphs[*index];
                end = end.max(p.y + p.height);
                *bottom = end;
            }
        }
    }
}

pub(super) struct Illustration {
    pub source: Range<usize>,
    pub picture: Picture,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

pub(super) fn has_outline(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| match block {
        Block::Paragraph(p) => {
            !p.names.is_empty()
                || p.contents
                    .as_ref()
                    .map_or(p.heading.is_some(), |entries| !entries.is_empty())
        }
        Block::Table(table) => table.cells.iter().any(|cell| has_outline(&cell.blocks)),
    })
}

pub(super) fn nest_outline(entries: &mut [OutlineEntry]) {
    let mut levels = Vec::new();
    for entry in entries {
        while levels.last().is_some_and(|&level| level >= entry.depth) {
            levels.pop();
        }
        levels.push(std::mem::replace(&mut entry.depth, levels.len()));
    }
}

pub(super) fn layout(
    factory: &IDWriteFactory,
    doc: &FlowDoc,
    width: f32,
    code_font: Option<&CodeFont>,
    kind: Kind,
) -> Result<FlowLayout> {
    let collection = if doc.code {
        code_font.map(|font| &font.collection)
    } else {
        None
    };
    let format = unsafe {
        let format = factory.CreateTextFormat(
            if collection.is_some() {
                w!("JetBrains Mono")
            } else if doc.code {
                w!("Consolas")
            } else if kind != Kind::Text {
                w!("Segoe UI")
            } else {
                w!("Times New Roman")
            },
            collection,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            if doc.code { 13.0 } else { 16.0 },
            w!("en-us"),
        )?;
        if doc.code {
            format.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, CODE_LINE, 15.0)?;
            format.SetIncrementalTabStop(CODE_ADVANCE * TAB as f32)?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        }
        format
    };
    let mut output = FlowLayout {
        code: doc.code,
        kind,
        names: Vec::new(),
        entries: Vec::new(),
        anchors: Vec::new(),
        paragraphs: Vec::new(),
        cells: Vec::new(),
        vertical: Vec::new(),
        height: 0.0,
    };
    append(factory, &format, code_font, &doc.blocks, width, &mut output)?;
    output.order_by_height();
    output
        .entries
        .sort_unstable_by_key(|(order, entry)| (*order, entry.page));
    Ok(output)
}

fn append(
    factory: &IDWriteFactory,
    format: &IDWriteTextFormat,
    code_font: Option<&CodeFont>,
    blocks: &[Block],
    width: f32,
    output: &mut FlowLayout,
) -> Result<()> {
    let mut name_levels = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        let paragraph = match block {
            Block::Paragraph(paragraph) => paragraph,
            Block::Table(table) => {
                if output.kind == Kind::Book {
                    table::append(factory, format, code_font, table, width, output)?;
                } else {
                    for cell in &table.cells {
                        append(factory, format, code_font, &cell.blocks, width, output)?;
                    }
                }
                continue;
            }
        };
        let style = &paragraph.style;
        let code = output.code
            || output.kind == Kind::Markdown
                && style.exact_line_height
                && paragraph
                    .runs
                    .first()
                    .is_some_and(|run| run.style.token.is_some());
        let mut align = style.align;
        let x = style.left.max(0.0) as f32 * DIP_PER_POINT;
        let available = (width - x - style.right.max(0.0) as f32 * DIP_PER_POINT).max(1.0);
        let mut text = Vec::new();
        let mut runs = Vec::new();
        let mut tokens = Vec::new();
        let mut muted = Vec::new();
        let mut formulas = Vec::new();
        let mut pictures = Vec::new();
        let mut links = Vec::new();
        if let Some(marker) = &paragraph.marker {
            text.extend(marker.encode_utf16());
            text.push(u16::from(b' '));
        }
        for run in &paragraph.runs {
            let start = text.len();
            let mut run_style = Cow::<RunStyle>::Borrowed(&run.style);
            match &run.content {
                Inline::Text(value) if run.style.all_caps => {
                    text.extend(value.to_uppercase().encode_utf16());
                }
                Inline::Text(value) => text.extend(value.encode_utf16()),
                Inline::Math(math) => {
                    text.extend(math.source.encode_utf16());
                    let size = if math.display { 22.0 } else { 18.0 };
                    if let Some(drawing) = math.formula.draw(size, f64::from(available)) {
                        formulas.push(Formula::new(start..text.len(), drawing, math.display));
                    } else {
                        if math.display {
                            align = Alignment::Left;
                        }
                        run_style = Cow::Owned(crate::document::flow::Math::source_style(
                            &run.style,
                            math.display,
                        ));
                    }
                }
                Inline::Image(image) => {
                    text.extend(
                        image
                            .alt
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .unwrap_or("[Image]")
                            .encode_utf16(),
                    );
                    if output.kind == Kind::Book && image.width > 0.0 && image.height > 0.0 {
                        let width = image.width as f32 * DIP_PER_POINT;
                        let height = image.height as f32 * DIP_PER_POINT;
                        let scale = 1.0f32.min(available / width).min(1024.0 / height);
                        pictures.push(Illustration {
                            source: start..text.len(),
                            picture: image.data.clone(),
                            x: 0.0,
                            y: 0.0,
                            width: width * scale,
                            height: height * scale,
                        });
                    }
                }
            }
            if text.len() != start {
                if output.kind == Kind::Book
                    && let Some(Link::Anchor(target)) = &run.link
                {
                    links.push((start..text.len(), target.clone()));
                }
                runs.push((
                    DWRITE_TEXT_RANGE {
                        startPosition: start as u32,
                        length: (text.len() - start) as u32,
                    },
                    run_style,
                ));
            }
        }
        if output.code && index + 1 == blocks.len() && !paragraph.continues {
            text.push(10);
        }
        if !output.code && text.is_empty() {
            text.push(u16::from(b' '));
        }
        let (display, wraps) = if code {
            let (display, wraps) = Wraps::code(&text, available);
            (Cow::Owned(display), wraps)
        } else if !formulas.is_empty() || !pictures.is_empty() {
            let mut display = text.clone();
            for formula in &formulas {
                display[formula.source.clone()].fill(0xfffc);
            }
            for picture in &pictures {
                display[picture.source.clone()].fill(0xfffc);
            }
            (Cow::Owned(display), Wraps::default())
        } else {
            (Cow::Borrowed(text.as_slice()), Wraps::default())
        };
        let display = if display.is_empty() {
            &[32]
        } else {
            &display[..]
        };
        let paragraph_layout = unsafe {
            let layout = factory.CreateTextLayout(display, format, available, 1_000_000.0)?;
            if code && !output.code {
                layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                layout.SetIncrementalTabStop(CODE_ADVANCE * TAB as f32)?;
                layout.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, CODE_LINE, 15.0)?;
                apply_style(
                    &layout,
                    &RunStyle {
                        size: 9.75,
                        monospace: true,
                        ..RunStyle::default()
                    },
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: display.len() as u32,
                    },
                    code_font,
                )?;
            } else if output.kind == Kind::Markdown
                && formulas.is_empty()
                && style.centered_lines
                && let Some(height) = style.line_height
            {
                let height = height as f32 * DIP_PER_POINT;
                layout.SetLineSpacing(
                    DWRITE_LINE_SPACING_METHOD_UNIFORM,
                    height,
                    (height * 0.75).floor(),
                )?;
            }
            layout.SetTextAlignment(match align {
                Alignment::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Alignment::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Alignment::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
                Alignment::Justified => DWRITE_TEXT_ALIGNMENT_JUSTIFIED,
            })?;
            for (range, style) in runs {
                let start = range.startPosition as usize;
                let end = start + range.length as usize;
                let display = wraps.display(start..end);
                let range = DWRITE_TEXT_RANGE {
                    startPosition: display.start as u32,
                    length: display.len() as u32,
                };
                if !output.code && !code {
                    apply_style(
                        &layout,
                        &style,
                        range,
                        if output.kind == Kind::Markdown {
                            code_font
                        } else {
                            None
                        },
                    )?;
                }
                if let Some(token) = style.token {
                    tokens.push((range, token));
                }
                if style.muted {
                    muted.push(range);
                }
            }
            for (range, _) in &links {
                layout.SetUnderline(
                    true,
                    DWRITE_TEXT_RANGE {
                        startPosition: range.start as u32,
                        length: range.len() as u32,
                    },
                )?;
            }
            for picture in &pictures {
                math::attach(
                    &layout,
                    &picture.source,
                    picture.width,
                    picture.height,
                    picture.height,
                )?;
            }
            math::place(&layout, &mut formulas)?;
            for picture in &mut pictures {
                let mut bounds = DWRITE_HIT_TEST_METRICS::default();
                layout.HitTestTextPosition(
                    picture.source.start as u32,
                    false,
                    &mut 0.0,
                    &mut 0.0,
                    &mut bounds,
                )?;
                picture.x = bounds.left;
                picture.y = bounds.top;
            }
            layout
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            paragraph_layout.GetMetrics(&mut metrics)?;
        }
        output.height += style.before.max(0.0) as f32 * DIP_PER_POINT;
        let rendered = Paragraph {
            layout: paragraph_layout,
            text,
            heading: paragraph.heading,
            continues: paragraph.continues,
            tokens,
            muted,
            formulas,
            pictures,
            links,
            code,
            wraps,
            x,
            y: output.height,
            height: metrics.height,
            width: available,
        };
        if output.kind == Kind::Book {
            let index = output.paragraphs.len();
            let page = Some(index);
            output
                .anchors
                .extend(paragraph.anchors.iter().cloned().map(|id| (id, index)));
            if let Some(contents) = &paragraph.contents {
                output.entries.extend(contents.iter().map(|entry| {
                    (
                        entry.order,
                        OutlineEntry {
                            title: entry.title.clone(),
                            depth: usize::from(entry.level.saturating_sub(1)),
                            page,
                        },
                    )
                }));
            } else if let Some(level) = paragraph.heading {
                output.entries.push((
                    usize::MAX,
                    OutlineEntry {
                        title: String::from_utf16_lossy(&rendered.text),
                        depth: usize::from(level.saturating_sub(1)),
                        page,
                    },
                ));
            }
        }
        if output.code && !paragraph.names.is_empty() {
            let mut runs = paragraph.runs.iter().filter_map(|run| match &run.content {
                Inline::Text(text) => Some(text.as_str()),
                _ => None,
            });
            let (mut bytes, mut units, mut run) = (0, 0, runs.next().unwrap_or(""));
            for name in &paragraph.names {
                while name.offset > bytes + run.len() {
                    bytes += run.len();
                    units += run.encode_utf16().count();
                    let Some(next) = runs.next() else { break };
                    run = next;
                }
                let prefix = name.offset.saturating_sub(bytes).min(run.len());
                let offset = units
                    + run[..run.floor_char_boundary(prefix)]
                        .encode_utf16()
                        .count();
                let target = output.names.len();
                while name_levels.last().is_some_and(|&level| level >= name.level) {
                    name_levels.pop();
                }
                output.names.push((
                    OutlineEntry {
                        page: Some(target),
                        title: name.title.clone(),
                        depth: name_levels.len(),
                    },
                    rendered.offset_y(offset)?,
                ));
                name_levels.push(name.level);
            }
        }
        output.paragraphs.push(rendered);
        output.height += metrics.height + style.after.max(0.0) as f32 * DIP_PER_POINT;
    }
    Ok(())
}

fn apply_style(
    layout: &IDWriteTextLayout,
    style: &RunStyle,
    range: DWRITE_TEXT_RANGE,
    code_font: Option<&CodeFont>,
) -> Result<()> {
    unsafe {
        layout.SetFontSize((style.size as f32 * DIP_PER_POINT).clamp(1.0, 400.0), range)?;
        if let Some(family) = style.font.as_deref() {
            let family: Vec<u16> = family.encode_utf16().chain([0]).collect();
            layout.SetFontFamilyName(PCWSTR(family.as_ptr()), range)?;
        } else if style.monospace {
            if let Some(font) = code_font {
                layout.SetFontCollection(&font.collection, range)?;
                layout.SetFontFamilyName(w!("JetBrains Mono"), range)?;
            } else {
                layout.SetFontFamilyName(w!("Consolas"), range)?;
            }
        }
        if style.semibold {
            layout.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, range)?;
        } else if style.bold {
            layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range)?;
        }
        if style.tracking != 0.0
            && let Ok(layout) = layout.cast::<IDWriteTextLayout1>()
        {
            let side = (style.tracking as f32 * DIP_PER_POINT) * 0.5;
            layout.SetCharacterSpacing(side, side, 0.0, range)?;
        }
        if style.italic {
            layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, range)?;
        }
        if style.underline {
            layout.SetUnderline(true, range)?;
        }
        if style.strike {
            layout.SetStrikethrough(true, range)?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Wraps(Vec<(usize, usize)>);

impl Wraps {
    fn start(&self, offset: usize) -> usize {
        self.offset(offset, |at| at <= offset)
    }

    fn offset(&self, offset: usize, before: impl Fn(usize) -> bool) -> usize {
        let index = self.0.partition_point(|&(at, _)| before(at));
        offset
            + self
                .0
                .get(index.wrapping_sub(1))
                .map_or(0, |&(_, extra)| extra)
    }

    fn display(&self, source: Range<usize>) -> Range<usize> {
        self.start(source.start)..self.offset(source.end, |at| at < source.end)
    }

    fn source(&self, display: usize) -> usize {
        let index = self.0.partition_point(|&(at, extra)| at + extra <= display);
        let extra = self
            .0
            .get(index.wrapping_sub(1))
            .map_or(0, |&(_, extra)| extra);
        let at = display - extra;
        self.0.get(index).map_or(at, |&(next, _)| at.min(next))
    }

    fn code(source: &[u16], width: f32) -> (Vec<u16>, Self) {
        let columns = ((width + 0.01) / CODE_ADVANCE) as usize;
        let columns = columns.max(1);
        let mut output = Vec::with_capacity(source.len());
        let mut wraps = Vec::new();
        let mut line_start = 0;
        for line in source.split_inclusive(|&unit| unit == u16::from(b'\n')) {
            let prefix = line
                .iter()
                .take_while(|&&unit| matches!(unit, 9 | 32))
                .fold(0, |column, &unit| {
                    if unit == 9 {
                        (column / TAB + 1) * TAB
                    } else {
                        column + 1
                    }
                });
            let hanging = (prefix + TAB).min(columns.saturating_sub(TAB));
            let (mut start, mut indent) = (0, 0);
            while start < line.len() {
                let mut cut = start;
                let mut column = indent;
                let mut space = None;
                while cut < line.len() {
                    let unit = line[cut];
                    let pair = (0xD800..=0xDBFF).contains(&unit)
                        && line
                            .get(cut + 1)
                            .is_some_and(|next| (0xDC00..=0xDFFF).contains(next));
                    let next = match unit {
                        9 => (column / TAB + 1) * TAB,
                        10 => column,
                        _ => column + 1,
                    };
                    if next > columns && cut > start {
                        cut = space.unwrap_or(cut);
                        break;
                    }
                    cut += 1 + usize::from(pair);
                    column = next;
                    if matches!(unit, 9 | 32) && cut > prefix {
                        space = Some(cut);
                    }
                }
                output.extend_from_slice(&line[start..cut]);
                if cut < line.len() {
                    output.push(10);
                    output.resize(output.len() + hanging, 32);
                    let at = line_start + cut;
                    wraps.push((at, output.len() - at));
                }
                start = cut;
                indent = hanging;
            }
            line_start += line.len();
        }
        (output, Self(wraps))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::document::flow::Format;

    use super::{
        super::selection::{Point, Selection},
        *,
    };

    #[test]
    fn contents_handles_documents_without_level_one_and_skipped_levels() {
        let mut entries: Vec<_> = [
            ("First chapter", 1),
            ("Early details", 3),
            ("Later details", 2),
            ("More details", 4),
            ("Second chapter", 1),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (title, depth))| OutlineEntry {
            title: title.into(),
            depth,
            page: Some(index),
        })
        .collect();
        nest_outline(&mut entries);
        assert_eq!(
            entries.iter().map(|entry| entry.depth).collect::<Vec<_>>(),
            [0, 1, 1, 2, 0]
        );
        let tree = crate::outline::Outline::new(entries);
        let roots = tree.rows(None, Some);
        assert_eq!(
            roots
                .iter()
                .map(|row| row.title.as_str())
                .collect::<Vec<_>>(),
            ["First chapter", "Second chapter"]
        );
        assert!(
            tree.rows(Some(3), Some)
                .iter()
                .any(|row| row.title == "More details")
        );
    }

    #[test]
    fn a_code_wrap_keeps_original_utf16_offsets() {
        let source: Vec<_> = "  let a = 🌿🌿🌿🌿🌿🌿🌿;".encode_utf16().collect();
        let (display, map) = Wraps::code(&source, 12.0 * CODE_ADVANCE);
        assert_eq!(
            String::from_utf16(&display).unwrap(),
            "  let a = \n      🌿🌿🌿🌿🌿🌿\n      🌿;"
        );
        for offset in 0..=source.len() {
            assert_eq!(map.source(map.start(offset)), offset);
        }
        let gap = map.display(9..10).end..map.display(10..12).start;
        assert!(gap.clone().all(|at| map.source(at) == 10));
        assert_eq!(map.display(10..12).len(), 2);
    }

    #[test]
    fn names_and_copy_use_source_positions_not_visual_wraps() {
        let factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap() };
        let font = CodeFont::new(&factory).unwrap();
        let file =
            std::env::temp_dir().join(format!("griffo-code-layout-{}.rs", std::process::id()));
        let source = format!(
            "struct Reader;\r\nimpl Reader {{\r\n\tfn nested() {{}}\r\n}}\r\n// {}\r\nfn end() {{}}\r\n",
            "long".repeat(550)
        );
        std::fs::write(&file, &source).unwrap();
        let doc = FlowDoc::open(
            &file,
            Format::for_path(Path::new("lexer.RS")).unwrap(),
            None,
        );
        std::fs::remove_file(file).unwrap();
        let rendered = layout(&factory, &doc.unwrap(), 200.0, Some(&font), Kind::Text).unwrap();
        assert_eq!(rendered.paragraphs[0].offset_y(0).unwrap(), 0.0);
        assert_eq!(rendered.names.len(), 4);
        assert_eq!(rendered.names[2].0.title, "nested");
        assert_eq!(rendered.names[2].0.depth, 1);
        assert!(rendered.names[2].1 > rendered.names[1].1);
        assert!(rendered.names[3].1 > 1000.0);
        let last = rendered.paragraphs.len() - 1;
        let mut selection = Selection::new(Point::Flow(0, 0));
        selection.extend(Point::Flow(last, rendered.paragraphs[last].text.len()));
        let copied = String::from_utf16(&selection.payload(Some(&rendered)).unwrap()).unwrap();
        assert_eq!(copied, source.replace("\r\n", "\n"));
    }

    #[test]
    fn markdown_math_wraps_without_losing_source_or_inline_baseline() {
        let factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap() };
        let font = CodeFont::new(&factory).unwrap();
        let file =
            std::env::temp_dir().join(format!("griffo-math-layout-{}.md", std::process::id()));
        let source = "# Heat\n\nBefore $\\frac{1}{x^2}$ after.\n\n$$\na+b+c+d+e=f+g+h+i+j\n$$\n\n$\\ce{H2O}$\n";
        std::fs::write(&file, source).unwrap();
        let doc = FlowDoc::open(&file, Format::Markdown, None);
        std::fs::remove_file(file).unwrap();
        let doc = doc.unwrap();
        let wide = layout(&factory, &doc, 576.0, Some(&font), Kind::Markdown).unwrap();
        let narrow = layout(&factory, &doc, 110.0, Some(&font), Kind::Markdown).unwrap();
        assert_eq!(wide.paragraphs[0].height, 38.0);
        let p = &wide.paragraphs[1];
        let inline = &p.formulas[0];
        assert!(inline.x > 0.0 && inline.baseline >= 18.0);
        assert_eq!(
            String::from_utf16(&p.text[inline.source.clone()]).unwrap(),
            "$\\frac{1}{x^2}$"
        );
        let rects = p.rects(inline.source.clone(), 0.0, 0.0);
        assert!((rects[0].width - inline.drawing.width as f32).abs() < 0.1);
        assert!(wide.paragraphs[2].formulas[0].x > 0.0);
        assert!(narrow.paragraphs[2].formulas[0].drawing.width <= 110.1);
        assert!(wide.paragraphs[3].formulas.is_empty() && !wide.paragraphs[3].muted.is_empty());
    }

    #[test]
    fn book_contents_order_is_independent_of_link_destinations() {
        use crate::document::flow::{Contents, Paragraph, Run};

        let factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap() };
        let entry = |title: &str, level, order| Contents {
            title: title.into(),
            level,
            order,
        };
        let blocks = vec![
            Block::Paragraph(Paragraph {
                heading: Some(1),
                contents: Some(vec![]),
                runs: vec![Run {
                    content: Inline::Text("Read the last section".into()),
                    style: RunStyle::default(),
                    link: Some(Link::Anchor("last".into())),
                }],
                ..Paragraph::default()
            }),
            Block::Paragraph(Paragraph {
                heading: Some(1),
                contents: Some(vec![entry("First in the text", 2, 1)]),
                anchors: vec!["first".into()],
                ..Paragraph::default()
            }),
            Block::Paragraph(Paragraph {
                heading: Some(1),
                contents: Some(vec![entry("First in Contents", 1, 0)]),
                anchors: vec!["last".into()],
                ..Paragraph::default()
            }),
        ];
        let doc = FlowDoc {
            blocks,
            ..FlowDoc::default()
        };
        let book = layout(&factory, &doc, 400.0, None, Kind::Book).unwrap();
        let entries: Vec<_> = book
            .book_contents()
            .map(|entry| (entry.title.as_str(), entry.page, entry.depth))
            .collect();
        assert_eq!(
            entries,
            [
                ("First in Contents", Some(2), 0),
                ("First in the text", Some(1), 1)
            ]
        );
        assert_eq!(book.paragraphs[0].link(3.0, 6.0), Some("last"));
        assert_eq!(book.destination("last"), Some(2));
        assert_eq!(book.destination("first"), Some(1));
    }

    #[test]
    fn book_table_keeps_merged_geometry_and_text_order_at_both_widths() {
        let factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap() };
        let file =
            std::env::temp_dir().join(format!("griffo-book-table-{}.html", std::process::id()));
        std::fs::write(
            &file,
            "<table><tr><td rowspan=2>Alpha<td colspan=2>Beta</tr>\
             <tr><td>Gamma<td>Delta</tr></table><p>Omega</p>",
        )
        .unwrap();
        let doc = FlowDoc::open(&file, Format::Html, None);
        std::fs::remove_file(file).unwrap();
        let doc = doc.unwrap();
        for width in [210.0, 540.0] {
            let book = layout(&factory, &doc, width, None, Kind::Book).unwrap();
            let [a, b, c, d] = &book.cells[..] else {
                panic!("expected four cell frames");
            };
            assert_eq!((a.x, a.y, b.y, c.y), (0.0, 0.0, 0.0, d.y));
            assert!(a.height > b.height && c.y > b.y);
            assert!((a.width + b.width - width).abs() < 0.01);
            assert!((c.width + d.width - b.width).abs() < 0.01);
            let text: Vec<_> = book
                .paragraphs
                .iter()
                .map(|p| String::from_utf16(&p.text).unwrap())
                .collect();
            assert_eq!(text, ["Alpha", "Beta", "Gamma", "Delta", "Omega"]);
            for index in 0..4 {
                let paragraph = &book.paragraphs[index];
                assert_eq!(
                    book.paragraph_at(paragraph.x + 2.0, paragraph.y + 2.0),
                    Some(index)
                );
            }
            assert!(book.paragraphs[4].y > a.y + a.height);
        }
    }

    #[test]
    fn picture_layout_reserves_the_inline_box_without_reading_image_data() {
        use crate::document::flow::{Image, Paragraph, Run};

        let factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap() };
        let doc = FlowDoc {
            blocks: vec![Block::Paragraph(Paragraph {
                runs: vec![Run {
                    content: Inline::Image(Image {
                        data: Picture::Memory(Arc::from(&[][..])),
                        width: 300.0,
                        height: 150.0,
                        alt: Some("Illustration".into()),
                    }),
                    style: RunStyle::default(),
                    link: None,
                }],
                ..Paragraph::default()
            })],
            ..FlowDoc::default()
        };
        let book = layout(&factory, &doc, 180.0, None, Kind::Book).unwrap();
        let p = &book.paragraphs[0];
        let image = &p.pictures[0];
        assert_eq!(String::from_utf16(&p.text).unwrap(), "Illustration");
        assert!((image.width - 180.0).abs() < 0.1);
        assert!((image.height - 90.0).abs() < 0.1);
        let rect = p.rects(1..2, 0.0, 0.0)[0];
        assert!((rect.width - image.width).abs() < 0.1);
        assert!((rect.height - image.height).abs() < 0.1);
        assert!(p.height >= image.y + image.height - 0.1);
    }
}
