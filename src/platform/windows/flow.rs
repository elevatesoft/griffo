use std::{borrow::Cow, ops::Range};

use windows::{
    Win32::Graphics::DirectWrite::*,
    core::{IUnknown, Interface, PCWSTR, Result, w},
};

use crate::document::{
    OutlineEntry,
    flow::{Alignment, Block, FlowDoc, Inline, RunStyle, TAB, Token},
};

use super::text_hit;

mod math;
pub(super) use math::Formula;

const DIP_PER_POINT: f32 = 4.0 / 3.0;
const CODE_ADVANCE: f32 = 7.8;
const CODE_LINE: f32 = 21.0;
pub(super) const CODE_MARGIN: f32 = 44.0;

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
                factory
                    .CreateFontCollectionFromFontSet(&set, DWRITE_FONT_FAMILY_MODEL_TYPOGRAPHIC)?
                    .cast()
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
    pub code: bool,
    wraps: Wraps,
    pub x: f32,
    pub y: f32,
    pub height: f32,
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
        for formula in &self.formulas {
            if source.start < formula.source.end && formula.source.start < source.end {
                source.start = source.start.min(formula.source.start);
                source.end = source.end.max(formula.source.end);
            }
        }
        text_hit::rects(&self.layout, self.wraps.display(source), x, y)
    }

    pub fn display_length(&self) -> u32 {
        self.wraps.start(self.text.len()).max(1) as u32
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
        Ok(self.y + y)
    }
}

pub(super) struct FlowLayout {
    pub code: bool,
    pub markdown: bool,
    pub names: Vec<(OutlineEntry, f32)>,
    pub paragraphs: Vec<Paragraph>,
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
}

pub(super) fn layout(
    factory: &IDWriteFactory,
    doc: &FlowDoc,
    width: f32,
    code_font: Option<&CodeFont>,
    markdown: bool,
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
            } else if markdown {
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
        markdown,
        names: Vec::new(),
        paragraphs: Vec::new(),
        height: 0.0,
    };
    append(factory, &format, code_font, &doc.blocks, width, &mut output)?;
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
                for cell in &table.cells {
                    append(factory, format, code_font, &cell.blocks, width, output)?;
                }
                continue;
            }
        };
        let style = &paragraph.style;
        let code = output.code
            || output.markdown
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
                    text.extend(image.alt.as_deref().unwrap_or("[Image]").encode_utf16());
                }
            }
            if text.len() != start {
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
        } else if !formulas.is_empty() {
            let mut display = text.clone();
            for formula in &formulas {
                display[formula.source.clone()].fill(0xfffc);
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
            } else if output.markdown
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
                        if output.markdown { code_font } else { None },
                    )?;
                }
                if let Some(token) = style.token {
                    tokens.push((range, token));
                }
                if style.muted {
                    muted.push(range);
                }
            }
            math::place(&layout, &mut formulas)?;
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
            code,
            wraps,
            x,
            y: output.height,
            height: metrics.height,
        };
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
        let rendered = layout(&factory, &doc.unwrap(), 200.0, Some(&font), false).unwrap();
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
        let wide = layout(&factory, &doc, 576.0, Some(&font), true).unwrap();
        let narrow = layout(&factory, &doc, 110.0, Some(&font), true).unwrap();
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
}
