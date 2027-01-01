use std::borrow::Cow;

use windows::{
    Win32::Graphics::DirectWrite::*,
    core::{PCWSTR, Result, w},
};

use crate::document::flow::{Alignment, Block, FlowDoc, Inline, RunStyle};

const DIP_PER_POINT: f32 = 4.0 / 3.0;

pub(super) struct Paragraph {
    pub layout: IDWriteTextLayout,
    pub text: Vec<u16>,
    pub heading: Option<u8>,
    pub x: f32,
    pub y: f32,
    pub height: f32,
}

pub(super) struct FlowLayout {
    pub paragraphs: Vec<Paragraph>,
    pub height: f32,
}

pub(super) fn layout(factory: &IDWriteFactory, doc: &FlowDoc, width: f32) -> Result<FlowLayout> {
    let format = unsafe {
        factory.CreateTextFormat(
            w!("Times New Roman"),
            None::<&IDWriteFontCollection>,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            16.0,
            w!("en-us"),
        )?
    };
    let mut output = FlowLayout {
        paragraphs: Vec::new(),
        height: 0.0,
    };
    append(factory, &format, &doc.blocks, width, &mut output)?;
    Ok(output)
}

fn append(
    factory: &IDWriteFactory,
    format: &IDWriteTextFormat,
    blocks: &[Block],
    width: f32,
    output: &mut FlowLayout,
) -> Result<()> {
    for block in blocks {
        let paragraph = match block {
            Block::Paragraph(paragraph) => paragraph,
            Block::Table(table) => {
                for cell in &table.cells {
                    append(factory, format, &cell.blocks, width, output)?;
                }
                continue;
            }
        };
        let style = &paragraph.style;
        let mut align = style.align;
        let x = style.left.max(0.0) as f32 * DIP_PER_POINT;
        let available = (width - x - style.right.max(0.0) as f32 * DIP_PER_POINT).max(1.0);
        let mut text = Vec::new();
        let mut runs = Vec::new();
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
                    if math.display {
                        align = Alignment::Left;
                    }
                    let fallback = run_style.to_mut();
                    fallback.monospace = true;
                    fallback.size = if math.display { 9.75 } else { 10.5 };
                    text.extend(math.source.encode_utf16());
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
        if text.is_empty() {
            text.push(u16::from(b' '));
        }
        let paragraph_layout = unsafe {
            let layout = factory.CreateTextLayout(&text, format, available, 1_000_000.0)?;
            layout.SetTextAlignment(match align {
                Alignment::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Alignment::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Alignment::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
                Alignment::Justified => DWRITE_TEXT_ALIGNMENT_JUSTIFIED,
            })?;
            for (range, style) in runs {
                apply_style(&layout, &style, range)?;
            }
            layout
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            paragraph_layout.GetMetrics(&mut metrics)?;
        }
        output.height += style.before.max(0.0) as f32 * DIP_PER_POINT;
        output.paragraphs.push(Paragraph {
            layout: paragraph_layout,
            text,
            heading: paragraph.heading,
            x,
            y: output.height,
            height: metrics.height,
        });
        output.height += metrics.height + style.after.max(0.0) as f32 * DIP_PER_POINT;
    }
    Ok(())
}

fn apply_style(
    layout: &IDWriteTextLayout,
    style: &RunStyle,
    range: DWRITE_TEXT_RANGE,
) -> Result<()> {
    unsafe {
        layout.SetFontSize((style.size as f32 * DIP_PER_POINT).clamp(1.0, 400.0), range)?;
        if let Some(family) = style.font.as_deref() {
            let family: Vec<u16> = family.encode_utf16().chain([0]).collect();
            layout.SetFontFamilyName(PCWSTR(family.as_ptr()), range)?;
        } else if style.monospace {
            layout.SetFontFamilyName(w!("Consolas"), range)?;
        }
        if style.bold {
            layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range)?;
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
