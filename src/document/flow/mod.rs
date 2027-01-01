mod code;
mod docx;
mod epub;
mod html;
mod image;
mod markdown;
mod odt;
mod rtf;
mod text;

use std::{fs::File, io::Read, path::Path, sync::Arc};

use super::OpenError;
pub(crate) use code::{Name, TAB, Token, hanging_columns};

const MAX_FILE: usize = 32 * 1024 * 1024;
const MAX_BLOCKS: usize = 100_000;
const MAX_DEPTH: usize = 64;
const PREVIEW_ABOVE: usize = 1000;
const PREVIEW_BLOCKS: usize = 40;

#[derive(Clone, Copy)]
pub(crate) enum Format {
    Docx,
    Rtf,
    Text,
    Markdown,
    Code(&'static code::Language),
    Html,
    Epub,
    Odt,
}

impl Format {
    pub(crate) fn for_path(path: &Path) -> Option<Self> {
        if let Some(language) = code::for_path(path) {
            return Some(Self::Code(language));
        }
        let extension = path.extension()?.to_str()?;
        [
            ("docx", Self::Docx),
            ("rtf", Self::Rtf),
            ("txt", Self::Text),
            ("md", Self::Markdown),
            ("markdown", Self::Markdown),
            ("html", Self::Html),
            ("htm", Self::Html),
            ("xhtml", Self::Html),
            ("epub", Self::Epub),
            ("odt", Self::Odt),
        ]
        .into_iter()
        .find_map(|(ext, format)| extension.eq_ignore_ascii_case(ext).then_some(format))
    }
}

#[derive(Default)]
pub(crate) struct FlowDoc {
    pub blocks: Vec<Block>,
    pub width: Option<f64>,
    pub code: bool,
}

impl FlowDoc {
    pub(crate) fn open(
        path: &Path,
        format: Format,
        preview: Option<&mut dyn FnMut(FlowDoc)>,
    ) -> Result<Self, OpenError> {
        if matches!(format, Format::Epub) {
            return epub::open(path, preview);
        }
        let mut data = Vec::new();
        File::open(path)
            .map_err(OpenError::Io)?
            .take(MAX_FILE as u64 + 1)
            .read_to_end(&mut data)
            .map_err(OpenError::Io)?;
        if matches!(format, Format::Docx) && preview.is_some() {
            if data.len() > MAX_FILE {
                return Err(OpenError::TooLarge);
            }
            return docx::read(&data, preview);
        }
        if let Format::Code(language) = format {
            return code::read(&data, language, preview);
        }
        let mut doc = Self::parse(format, &data, Some(path))?;
        if matches!(format, Format::Html | Format::Odt)
            && doc.blocks.len() > PREVIEW_ABOVE
            && let Some(preview) = preview
        {
            let rest = doc.blocks.split_off(PREVIEW_BLOCKS);
            let width = doc.width;
            preview(std::mem::replace(
                &mut doc,
                Self {
                    blocks: rest,
                    width,
                    ..Self::default()
                },
            ));
        }
        Ok(doc)
    }

    fn parse(format: Format, data: &[u8], file: Option<&Path>) -> Result<Self, OpenError> {
        if data.len() > MAX_FILE {
            return Err(OpenError::TooLarge);
        }
        match format {
            Format::Docx => docx::parse(data),
            Format::Rtf => rtf::parse(data),
            Format::Text => text::parse(data),
            Format::Markdown => markdown::parse(data),
            Format::Code(language) => code::read(data, language, None),
            Format::Html => html::parse(data, file),
            Format::Odt => odt::parse(data),
            Format::Epub => Err(OpenError::Unsupported),
        }
    }
}

pub(crate) enum Block {
    Paragraph(Paragraph),
    Table(Table),
}

#[derive(Default)]
pub(crate) struct Paragraph {
    pub style: ParagraphStyle,
    pub runs: Vec<Run>,
    pub heading: Option<u8>,
    pub contents: Option<Vec<Contents>>,
    pub marker: Option<String>,
    pub continues: bool,
    pub names: Vec<Name>,
    pub anchors: Vec<String>,
}

pub(crate) struct Contents {
    pub title: String,
    pub level: u8,
    pub order: usize,
}

impl Paragraph {
    fn push(&mut self, text: &str, style: &RunStyle, link: Option<&Link>) {
        if text.is_empty() {
            return;
        }
        if let Some(Run {
            content: Inline::Text(previous),
            style: previous_style,
            link: previous_link,
        }) = self.runs.last_mut()
            && previous_style == style
            && previous_link.as_ref() == link
        {
            previous.push_str(text);
            return;
        }
        self.runs.push(Run {
            content: Inline::Text(text.into()),
            style: style.clone(),
            link: link.cloned(),
        });
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Alignment {
    #[default]
    Left,
    Center,
    Right,
    Justified,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ParagraphStyle {
    pub align: Alignment,
    pub before: f64,
    pub after: f64,
    pub left: f64,
    pub right: f64,
    pub first: f64,
    pub line_height: Option<f64>,
    pub exact_line_height: bool,
    pub line_multiple: Option<f64>,
    pub centered_lines: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RunStyle {
    pub font: Option<Arc<str>>,
    pub size: f64,
    pub bold: bool,
    pub semibold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub small_caps: bool,
    pub all_caps: bool,
    pub color: Option<u32>,
    pub background: Option<u32>,
    pub script: i8,
    pub tracking: f64,
    pub monospace: bool,
    pub muted: bool,
    pub token: Option<Token>,
}

impl Default for RunStyle {
    fn default() -> Self {
        Self {
            font: None,
            size: 12.0,
            bold: false,
            semibold: false,
            italic: false,
            underline: false,
            strike: false,
            small_caps: false,
            all_caps: false,
            color: None,
            background: None,
            script: 0,
            tracking: 0.0,
            monospace: false,
            muted: false,
            token: None,
        }
    }
}

pub(crate) struct Run {
    pub content: Inline,
    pub style: RunStyle,
    pub link: Option<Link>,
}

pub(crate) enum Inline {
    Text(String),
    Image(Image),
    Math(Math),
}

pub(crate) struct Math {
    pub source: String,
    pub formula: crate::math::Formula,
    pub display: bool,
}

impl Math {
    pub(crate) fn source_style(base: &RunStyle, display: bool) -> RunStyle {
        RunStyle {
            monospace: true,
            muted: true,
            token: None,
            size: if display { 9.75 } else { 10.5 },
            ..base.clone()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Link {
    Anchor(Arc<str>),
    External(Arc<str>),
}

impl Link {
    fn target(target: &str) -> Option<Self> {
        if target.is_empty() || target.len() > 4096 || target.chars().any(char::is_control) {
            return None;
        }
        if let Some(anchor) = target.strip_prefix('#') {
            (!anchor.is_empty()).then(|| Self::Anchor(anchor.into()))
        } else {
            Some(Self::External(target.into()))
        }
    }
}

#[derive(Clone)]
pub(crate) enum Picture {
    Memory(Arc<[u8]>),
    Archived(epub::Archive, usize),
}

#[derive(Clone)]
pub(crate) struct Image {
    pub data: Picture,
    pub width: f64,
    pub height: f64,
    pub alt: Option<String>,
}

#[derive(Default)]
pub(crate) struct Table {
    pub columns: usize,
    pub grid: Vec<f64>,
    pub width: Option<TableWidth>,
    pub cells: Vec<Cell>,
}

pub(crate) enum TableWidth {
    Points(f64),
    Fraction(f64),
}

pub(crate) struct Cell {
    pub row: usize,
    pub column: usize,
    pub rows: usize,
    pub columns: usize,
    pub blocks: Vec<Block>,
}

fn points(twips: i32) -> f64 {
    f64::from(twips.clamp(-40_000, 40_000)) / 20.0
}
