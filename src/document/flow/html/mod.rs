mod style;
mod token;

use std::{
    borrow::Cow,
    cell::Cell as Counter,
    collections::HashMap,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

use super::{
    Alignment, Block, Cell, FlowDoc, Image, Inline, Link, MAX_BLOCKS, OpenError, Paragraph, Run,
    RunStyle, Table, code,
    docx::{label, relative},
    image,
    markdown::heading_style,
    rtf, text,
};
use style::{Declarations, Display, Element, cascade};
use token::{Attributes, Tag};

pub(super) use style::Sheet;
pub(super) use token::{Token, Tokens, decode};

const MAX_FRAMES: usize = 256;
const MAX_TEXTS: usize = 1_000_000;
const MAX_TABLES: usize = 8;
const MAX_COLUMNS: usize = 64;
const MAX_SHEETS: usize = 64;
const MAX_SHEET: u64 = 1024 * 1024;
const MAX_IMAGE: u64 = 8 * 1024 * 1024;
const MAX_IMAGES: usize = 64 * 1024 * 1024;
const LINE: char = '\u{2028}';
const AFTER: f64 = 8.0;
const BULLET: f64 = 18.0;
const NUMBER: f64 = 24.0;

pub(super) trait Host {
    fn link(&self, href: &str) -> Option<Link>;
    fn anchor(&self, id: &str) -> String;
    fn sheet(&mut self, href: &str) -> Option<Arc<Sheet>>;
    fn image(&mut self, src: &str) -> Option<Image>;
}

pub(super) fn parse(data: &[u8], file: Option<&Path>) -> Result<FlowDoc, OpenError> {
    let source = source(data);
    let mut host = Folder {
        root: file
            .and_then(|file| file.canonicalize().ok())
            .and_then(|file| file.parent().map(Path::to_owned)),
        images: HashMap::new(),
        pixels: 0,
        bytes: 0,
    };
    let start = source.trim_start_matches('\u{feff}').trim_ascii_start();
    Ok(FlowDoc {
        blocks: read(&source, start.starts_with("<?xml"), &mut host, MAX_BLOCKS)?,
        ..FlowDoc::default()
    })
}

pub(super) fn read(
    source: &str,
    xml: bool,
    host: &mut dyn Host,
    limit: usize,
) -> Result<Vec<Block>, OpenError> {
    let mut reader = Reader {
        host,
        xml,
        sheets: Vec::new(),
        steps: Counter::new(0),
        frames: vec![Frame::default()],
        outputs: vec![Vec::new()],
        tables: Vec::new(),
        paragraph: None,
        space: None,
        marker: None,
        anchors: Vec::new(),
        first_line: false,
        after_table: false,
        skip_style: false,
        texts: 0,
        count: 0,
        limit,
    };
    for token in Tokens::new(source, xml) {
        match token {
            Token::Text(source) => reader.text(&decode(source))?,
            Token::Literal(source) => reader.text(source)?,
            Token::Style(source) => {
                if reader.sheets.len() < MAX_SHEETS && !reader.skip_style {
                    reader.sheets.push(Arc::new(Sheet::parse(source)));
                }
            }
            Token::Start(tag) => reader.start(tag)?,
            Token::End(name) => reader.end(&name)?,
        }
    }
    while reader.frames.len() > 1 {
        reader.close()?;
    }
    reader.flush()?;
    let mut blocks = reader.outputs.pop().unwrap_or_default();
    if let Some(last) = last_paragraph(&mut blocks) {
        last.anchors.append(&mut reader.anchors);
    }
    Ok(blocks)
}

pub(super) fn source(data: &[u8]) -> Cow<'_, str> {
    if std::str::from_utf8(data).is_ok()
        || data.starts_with(b"\xff\xfe")
        || data.starts_with(b"\xfe\xff")
    {
        return text::decode(data);
    }
    let head = String::from_utf8_lossy(&data[..data.len().min(4096)]).to_ascii_lowercase();
    let label = ["charset", "encoding"].iter().find_map(|key| {
        head.match_indices(key).find_map(|(i, _)| {
            let value = head[i + key.len()..].trim_start().strip_prefix('=')?;
            value
                .trim_start_matches([' ', '"', '\''])
                .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
                .next()
        })
    });
    let codepage = match label.unwrap_or("") {
        "utf-8" | "utf8" => 65001,
        "shift_jis" | "shift-jis" | "sjis" | "x-sjis" | "windows-31j" => 932,
        "gb2312" | "gbk" | "gb18030" | "x-gbk" => 936,
        "euc-kr" | "ks_c_5601-1987" | "windows-949" => 949,
        "big5" | "big5-hkscs" => 950,
        "euc-jp" | "x-euc-jp" => 20932,
        "koi8-r" => 20866,
        "iso-8859-2" | "latin2" => 28592,
        "iso-8859-5" => 28595,
        "iso-8859-7" => 28597,
        "iso-8859-9" | "latin5" => 1254,
        label => label
            .strip_prefix("windows-")
            .or_else(|| label.strip_prefix("cp"))
            .and_then(|n| n.parse().ok())
            .filter(|n| (1250..=1258).contains(n))
            .unwrap_or(0),
    };
    if codepage == 0 {
        text::decode(data)
    } else {
        Cow::Owned(rtf::decode(data, codepage))
    }
}

struct Folder {
    root: Option<PathBuf>,
    images: HashMap<PathBuf, Option<(Image, u64)>>,
    pixels: u64,
    bytes: usize,
}

impl Folder {
    fn path(&self, reference: &str) -> Option<PathBuf> {
        let root = self.root.as_ref()?;
        let reference = reference.split(['?', '#']).next()?;
        if reference.starts_with('/') {
            return None;
        }
        let path = root.join(relative("", reference)?).canonicalize().ok()?;
        (path.starts_with(root) && path.is_file()).then_some(path)
    }
}

fn bytes(path: &Path, max: u64) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    File::open(path)
        .ok()?
        .take(max + 1)
        .read_to_end(&mut data)
        .ok()?;
    (data.len() as u64 <= max).then_some(data)
}

impl Host for Folder {
    fn link(&self, href: &str) -> Option<Link> {
        match href.strip_prefix('#') {
            Some(id) => Link::target(&format!("#{}", percent(id))),
            None => Link::target(href),
        }
    }

    fn anchor(&self, id: &str) -> String {
        id.into()
    }

    fn sheet(&mut self, href: &str) -> Option<Arc<Sheet>> {
        let data = bytes(&self.path(href)?, MAX_SHEET)?;
        Some(Arc::new(Sheet::parse(&text::decode(&data))))
    }

    fn image(&mut self, src: &str) -> Option<Image> {
        let (image, pixels) = if is_data(src) {
            image::embedded(data_url(src)?)?
        } else {
            let path = self.path(src)?;
            match self.images.get(&path) {
                Some(cached) => cached.clone()?,
                None => {
                    let found = bytes(&path, MAX_IMAGE).and_then(image::embedded);
                    self.images.insert(path, found.clone());
                    found?
                }
            }
        };
        let (pixels, bytes) = (self.pixels + pixels, self.bytes + image.data.held());
        if pixels > image::MAX_DOCUMENT_PIXELS || bytes > MAX_IMAGES {
            return None;
        }
        (self.pixels, self.bytes) = (pixels, bytes);
        Some(image)
    }
}

pub(super) fn percent(source: &str) -> Cow<'_, str> {
    if !source.contains('%') {
        return Cow::Borrowed(source);
    }
    let mut bytes = Vec::with_capacity(source.len());
    let mut rest = source.as_bytes();
    while let Some((&b, tail)) = rest.split_first() {
        let code = tail
            .get(..2)
            .filter(|_| b == b'%')
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        bytes.push(code.unwrap_or(b));
        rest = if code.is_some() { &tail[2..] } else { tail };
    }
    Cow::Owned(String::from_utf8_lossy(&bytes).into_owned())
}

pub(super) fn is_data(source: &str) -> bool {
    source
        .get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"))
}

pub(super) fn data_url(source: &str) -> Option<Vec<u8>> {
    let (kind, body) = source.split_once(',')?;
    if !kind.trim_end().to_ascii_lowercase().ends_with(";base64")
        || body.len() as u64 > MAX_IMAGE * 2
    {
        return None;
    }
    let body = percent(body);
    let mut out = Vec::with_capacity(body.len() / 4 * 3);
    let (mut bits, mut count) = (0u32, 0);
    for b in body.bytes() {
        let value = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b if b.is_ascii_whitespace() => continue,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        count += 1;
        if count == 4 {
            out.extend_from_slice(&bits.to_be_bytes()[1..]);
            (bits, count) = (0, 0);
        }
    }
    match count {
        2 => out.push((bits >> 4) as u8),
        3 => out.extend_from_slice(&((bits >> 2) as u16).to_be_bytes()),
        _ => {}
    }
    Some(out)
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Inline,
    Block,
    Heading(u8),
    Pre,
    List,
    Item,
    Table,
    Row,
    Cell,
}

#[derive(Clone, Copy, Default)]
struct Look {
    hidden: bool,
    drawing: bool,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    small_caps: bool,
    all_caps: bool,
    monospace: bool,
    marked: bool,
    pre: bool,
    script: i8,
    align: Alignment,
    list: Option<&'static str>,
}

impl Look {
    fn inherit(mut self, tag: &str, own: Declarations) -> Self {
        self.hidden |= own.display == Some(Display::None) || own.invisible == Some(true);
        self.drawing |= tag == "svg";
        self.bold = own.bold.unwrap_or(self.bold);
        self.italic = own.italic.unwrap_or(self.italic);
        self.underline |= own.underline == Some(true);
        self.strike |= own.strike == Some(true);
        self.small_caps = own.small_caps.unwrap_or(self.small_caps);
        self.all_caps = own.all_caps.unwrap_or(self.all_caps);
        self.monospace |= matches!(tag, "pre" | "listing" | "code" | "kbd" | "samp" | "tt");
        self.marked |= tag == "mark";
        self.pre = own.pre.unwrap_or(self.pre);
        self.script = own.script.unwrap_or(self.script);
        self.align = own.align.unwrap_or(self.align);
        self.list = own.list.or(self.list);
        self
    }

    fn numbered(&self) -> bool {
        self.list
            .is_some_and(|kind| !matches!(kind, "none" | "bullet"))
    }
}

struct Frame<'a> {
    element: Element<'a>,
    kind: Kind,
    own: Declarations,
    look: Look,
    language: Option<&'static code::Language>,
    link: Option<Link>,
    left: f64,
    next: i32,
    step: i32,
}

impl Default for Frame<'_> {
    fn default() -> Self {
        Self {
            element: Element {
                tag: Cow::Borrowed(""),
                id: None,
                class: None,
            },
            kind: Kind::Block,
            own: Declarations::default(),
            look: Look::default(),
            language: None,
            link: None,
            left: 0.0,
            next: 1,
            step: 1,
        }
    }
}

struct Open {
    table: Table,
    row: usize,
    started: bool,
    in_row: bool,
    headed: bool,
    layout: bool,
    taken: [usize; MAX_COLUMNS],
}

struct Reader<'a, 'h> {
    host: &'h mut dyn Host,
    xml: bool,
    sheets: Vec<Arc<Sheet>>,
    steps: Counter<u64>,
    frames: Vec<Frame<'a>>,
    outputs: Vec<Vec<Block>>,
    tables: Vec<Open>,
    paragraph: Option<Paragraph>,
    space: Option<(RunStyle, Option<Link>)>,
    marker: Option<(String, f64)>,
    anchors: Vec<String>,
    first_line: bool,
    after_table: bool,
    skip_style: bool,
    texts: usize,
    count: usize,
    limit: usize,
}

fn defaults(tag: &str) -> (Kind, Declarations) {
    let mut own = Declarations::default();
    let kind = match tag {
        "html" | "body" | "div" | "p" | "dl" | "dt" | "dd" | "blockquote" | "article" | "aside"
        | "section" | "nav" | "header" | "footer" | "main" | "figure" | "figcaption" | "form"
        | "fieldset" | "legend" | "details" | "summary" | "dialog" | "hgroup" | "search"
        | "center" | "caption" | "address" => Kind::Block,
        "h1" => Kind::Heading(1),
        "h2" => Kind::Heading(2),
        "h3" => Kind::Heading(3),
        "h4" => Kind::Heading(4),
        "h5" => Kind::Heading(5),
        "h6" => Kind::Heading(6),
        "pre" | "listing" => Kind::Pre,
        "ul" | "ol" | "menu" | "dir" => Kind::List,
        "li" => Kind::Item,
        "table" => Kind::Table,
        "tr" => Kind::Row,
        "td" | "th" => Kind::Cell,
        _ => Kind::Inline,
    };
    match tag {
        "head" | "template" | "select" | "button" | "datalist" | "audio" | "video" | "canvas"
        | "annotation" | "annotation-xml" => own.display = Some(Display::None),
        "b" | "strong" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => own.bold = Some(true),
        "th" => {
            own.bold = Some(true);
            own.align = Some(Alignment::Left);
        }
        "i" | "em" | "cite" | "dfn" | "var" | "address" => own.italic = Some(true),
        "u" | "ins" => own.underline = Some(true),
        "s" | "strike" | "del" => own.strike = Some(true),
        "sup" => own.script = Some(1),
        "sub" => own.script = Some(-1),
        "pre" | "listing" => own.pre = Some(true),
        "center" | "caption" => own.align = Some(Alignment::Center),
        "ul" | "menu" | "dir" => own.list = Some("bullet"),
        "ol" => own.list = Some("decimal"),
        _ => {}
    }
    (kind, own)
}

fn hints(tag: &str, attributes: Attributes<'_>, own: &mut Declarations) {
    if attributes.get("hidden").is_some() || tag == "dialog" && attributes.get("open").is_none() {
        own.display = Some(Display::None);
    }
    if attributes
        .get("dir")
        .is_some_and(|dir| dir.eq_ignore_ascii_case("rtl"))
    {
        own.align = Some(Alignment::Right);
    }
    if !matches!(tag, "table" | "img")
        && let Some(align) = attributes.get("align")
    {
        own.align = style::alignment(&align.to_ascii_lowercase()).or(own.align);
    }
    if matches!(tag, "ol" | "li") {
        own.list = match attributes.get("type").as_deref() {
            Some("1") => Some("decimal"),
            Some("a") => Some("lowerLetter"),
            Some("A") => Some("upperLetter"),
            Some("i") => Some("lowerRoman"),
            Some("I") => Some("upperRoman"),
            _ => own.list,
        };
    }
    if attributes
        .get("epub:type")
        .is_some_and(|kind| kind.split_ascii_whitespace().any(|k| k == "noteref"))
    {
        own.script = Some(1);
    }
}

fn is_void(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "basefont"
            | "bgsound"
            | "br"
            | "col"
            | "colgroup"
            | "embed"
            | "frame"
            | "hr"
            | "image"
            | "img"
            | "input"
            | "keygen"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "tbody"
            | "tfoot"
            | "thead"
            | "track"
            | "wbr"
    )
}

fn number(attributes: Attributes<'_>, name: &str) -> Option<i32> {
    let value = attributes.get(name)?;
    let value = value.trim();
    value.strip_suffix("px").unwrap_or(value).parse().ok()
}

fn screen(attributes: Attributes<'_>) -> bool {
    attributes.get("media").is_none_or(|media| {
        let media = media.to_ascii_lowercase();
        media.trim().is_empty() || media.contains("screen") || media.contains("all")
    })
}

impl<'a> Reader<'a, '_> {
    fn top(&self) -> &Frame<'a> {
        self.frames.last().expect("the root frame stays open")
    }

    fn scope(&self) -> impl Iterator<Item = &Frame<'a>> {
        self.frames
            .iter()
            .rev()
            .take_while(|frame| frame.kind != Kind::Cell)
    }

    fn start(&mut self, tag: Tag<'a>) -> Result<(), OpenError> {
        let attributes = tag.attributes;
        if is_void(&tag.name) {
            return self.void(&tag.name, attributes);
        }
        if self.top().look.drawing && tag.name != "svg" {
            return Ok(());
        }
        if tag.name == "style" {
            self.skip_style = !screen(attributes);
        }
        let empty = tag.slash && (self.xml || tag.name == "svg");
        let (kind, mut own) = defaults(&tag.name);
        self.close_implied(&tag.name, kind)?;
        if self.frames.len() >= MAX_FRAMES {
            return Ok(());
        }
        let element = Element {
            id: attributes.get("id"),
            class: attributes.get("class"),
            tag: tag.name,
        };
        if !self.top().look.hidden {
            hints(&element.tag, attributes, &mut own);
            let (normal, important) = cascade(
                &self.sheets,
                &element,
                || self.frames[1..].iter().map(|frame| &frame.element),
                &self.steps,
            );
            own.set(normal);
            if let Some(source) = attributes.get("style") {
                own.set(style::inline(&source));
            }
            own.set(important);
        }
        let kind = match (own.display, kind) {
            (Some(Display::Block), Kind::Inline) => Kind::Block,
            (Some(Display::Inline), Kind::Block | Kind::Item) => Kind::Inline,
            (_, Kind::Table) if self.tables.len() >= MAX_TABLES => Kind::Block,
            (_, Kind::Row | Kind::Cell) if !self.in_table() => Kind::Block,
            _ => kind,
        };
        let parent = self.top();
        let look = parent.look.inherit(&element.tag, own);
        let language = if kind == Kind::Pre || element.tag == "code" {
            attributes
                .get("data-language")
                .as_deref()
                .and_then(code::for_fence)
                .or_else(|| {
                    element
                        .class
                        .as_deref()?
                        .split_ascii_whitespace()
                        .find_map(|class| {
                            code::for_fence(
                                class
                                    .strip_prefix("language-")
                                    .or_else(|| class.strip_prefix("lang-"))?,
                            )
                        })
                })
        } else {
            None
        };
        let indent = match kind {
            Kind::List if look.list == Some("none") => 0.0,
            Kind::List if look.numbered() => NUMBER,
            Kind::List => BULLET,
            Kind::Item if !self.scope().any(|f| f.kind == Kind::List) => BULLET,
            Kind::Block if element.tag == "dd" => BULLET,
            Kind::Block if element.tag == "blockquote" => 16.0,
            _ => 0.0,
        };
        let mut frame = Frame {
            kind,
            own,
            look,
            language,
            link: None,
            left: if kind == Kind::Cell {
                0.0
            } else {
                parent.left + indent
            },
            next: 1,
            step: 1,
            element,
        };
        if look.hidden {
            if !empty {
                self.frames.push(frame);
            }
            return Ok(());
        }
        if kind != Kind::Inline {
            self.flush()?;
        }
        match kind {
            Kind::List => {
                frame.next = number(attributes, "start").unwrap_or(1);
                if attributes.get("reversed").is_some() {
                    frame.step = -1;
                }
            }
            Kind::Item => self.item(number(attributes, "value"), look),
            Kind::Pre => self.first_line = true,
            Kind::Table => self.tables.push(Open {
                table: Table::default(),
                row: 0,
                started: false,
                in_row: false,
                headed: false,
                layout: attributes
                    .get("role")
                    .is_some_and(|role| matches!(&*role, "presentation" | "none")),
                taken: [0; MAX_COLUMNS],
            }),
            Kind::Row => self.row(),
            Kind::Cell => self.cell(attributes, frame.element.tag == "th")?,
            _ => {}
        }
        self.mark(&frame.element.tag, attributes);
        if frame.element.tag == "a"
            && let Some(href) = attributes.get("href")
        {
            frame.link = self.target(href.trim());
        }
        let quote = frame.element.tag == "q";
        self.frames.push(frame);
        if quote {
            self.text("“")?;
        }
        if empty {
            self.close()?;
        }
        Ok(())
    }

    fn void(&mut self, name: &str, attributes: Attributes<'a>) -> Result<(), OpenError> {
        if name == "link" {
            let sheet = attributes.get("rel").is_some_and(|rel| {
                let rel = rel.to_ascii_lowercase();
                rel.contains("stylesheet") && !rel.contains("alternate")
            });
            if sheet
                && screen(attributes)
                && self.sheets.len() < MAX_SHEETS
                && let Some(href) = attributes.get("href")
            {
                self.sheets.extend(self.host.sheet(href.trim()));
            }
            return Ok(());
        }
        let look = self.top().look;
        if look.hidden || look.drawing && name != "image" {
            return Ok(());
        }
        match name {
            "br" => {
                if let Some(mut p) = self.paragraph.take() {
                    self.space = None;
                    p.push(&LINE.to_string(), &self.run_style(), None);
                    self.paragraph = Some(p);
                }
            }
            "hr" => {
                self.close_implied(name, Kind::Block)?;
                self.flush()?;
                self.mark(name, attributes);
                let mut rule = Paragraph {
                    anchors: std::mem::take(&mut self.anchors),
                    ..Paragraph::default()
                };
                rule.style.after = AFTER;
                self.push(Block::Paragraph(rule))?;
            }
            "img" | "image" => {
                self.mark(name, attributes);
                self.image(attributes, look)?;
            }
            "input"
                if attributes
                    .get("type")
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("checkbox")) =>
            {
                let checked = attributes.get("checked").is_some();
                self.text(if checked { "☑ " } else { "☐ " })?;
            }
            _ => {}
        }
        Ok(())
    }

    fn end(&mut self, name: &str) -> Result<(), OpenError> {
        if matches!(name, "html" | "body") || is_void(name) {
            return Ok(());
        }
        let structural = matches!(name, "table" | "tr" | "td" | "th");
        let mut found = None;
        for (i, frame) in self.frames.iter().enumerate().skip(1).rev() {
            if frame.element.tag == name {
                found = Some(i);
                break;
            }
            match frame.kind {
                Kind::Table if name != "table" => break,
                Kind::Cell if !structural => break,
                _ => {}
            }
        }
        let Some(index) = found else {
            return Ok(());
        };
        if self.frames[index].kind == Kind::Inline
            && self.frames[index + 1..]
                .iter()
                .any(|frame| frame.kind != Kind::Inline)
        {
            self.frames.remove(index);
            for i in index..self.frames.len() {
                let look = self.frames[i - 1].look;
                let frame = &mut self.frames[i];
                frame.look = look.inherit(&frame.element.tag, frame.own);
            }
            return Ok(());
        }
        while self.frames.len() > index {
            self.close()?;
        }
        Ok(())
    }

    fn close_implied(&mut self, name: &str, kind: Kind) -> Result<(), OpenError> {
        let (ends, stops): (&[&str], &[&str]) = match name {
            "li" => (&["li"], &["ul", "ol", "menu", "dir"]),
            "dt" | "dd" => (&["dt", "dd"], &["dl"]),
            "tr" => (&["tr", "td", "th"], &[]),
            "td" | "th" => (&["td", "th"], &["tr"]),
            "a" => (&["a"], &[]),
            _ if kind != Kind::Inline => (&["p"], &[]),
            _ => return Ok(()),
        };
        let cells = matches!(name, "tr" | "td" | "th");
        let mut target = None;
        for (i, frame) in self.frames.iter().enumerate().skip(1).rev() {
            let tag = &*frame.element.tag;
            if ends.contains(&tag) {
                target = Some(i);
                if name != "tr" {
                    break;
                }
            }
            if tag == "table" || stops.contains(&tag) || !cells && matches!(tag, "td" | "th") {
                break;
            }
        }
        if let Some(index) = target {
            while self.frames.len() > index {
                self.close()?;
            }
        }
        if kind != Kind::Inline && matches!(name, "li" | "dt" | "dd") {
            return self.close_implied("p", kind);
        }
        Ok(())
    }

    fn close(&mut self) -> Result<(), OpenError> {
        if !self.top().look.hidden && self.top().element.tag == "q" {
            self.text("”")?;
        }
        let Some(frame) = self.frames.pop() else {
            return Ok(());
        };
        if frame.look.hidden || frame.kind == Kind::Inline {
            return Ok(());
        }
        self.flush()?;
        match frame.kind {
            Kind::Pre => self.space_last(AFTER),
            Kind::List if !self.scope().any(|f| f.kind == Kind::List) => self.space_last(AFTER),
            Kind::Item => self.marker = None,
            Kind::Row => {
                if let Some(open) = self.tables.last_mut() {
                    open.in_row = false;
                }
            }
            Kind::Cell => {
                if self.outputs.len() > 1
                    && let Some(blocks) = self.outputs.pop()
                    && let Some(cell) = self
                        .tables
                        .last_mut()
                        .and_then(|open| open.table.cells.last_mut())
                {
                    cell.blocks.extend(blocks);
                }
            }
            Kind::Table => self.end_table()?,
            _ => {}
        }
        Ok(())
    }

    fn space_last(&mut self, after: f64) {
        if let Some(Block::Paragraph(p)) = self.outputs.last_mut().and_then(|o| o.last_mut()) {
            p.style.after = after;
        }
    }

    fn in_table(&self) -> bool {
        self.frames
            .iter()
            .rev()
            .find(|frame| matches!(frame.kind, Kind::Table | Kind::Cell))
            .is_some_and(|frame| frame.kind == Kind::Table)
    }

    fn row(&mut self) {
        if let Some(open) = self.tables.last_mut() {
            open.row += usize::from(open.started);
            open.started = true;
            open.in_row = true;
        }
    }

    fn cell(&mut self, attributes: Attributes<'_>, head: bool) -> Result<(), OpenError> {
        if self.tables.last().is_some_and(|open| !open.in_row) {
            self.row();
        }
        self.outputs.push(Vec::new());
        let Some(open) = self.tables.last_mut() else {
            return Ok(());
        };
        open.headed |= head;
        let row = open.row;
        let Some(column) = open.taken.iter().position(|&until| until <= row) else {
            return Ok(());
        };
        let span = number(attributes, "colspan").unwrap_or(1).clamp(1, 64) as usize;
        let columns = open.taken[column..]
            .iter()
            .take(span)
            .take_while(|&&until| until <= row)
            .count();
        let rows = match number(attributes, "rowspan") {
            Some(0) => 65_534,
            rows => rows.unwrap_or(1).clamp(1, 65_534) as usize,
        };
        open.taken[column..column + columns].fill(row + rows);
        open.table.cells.push(Cell {
            row,
            column,
            rows,
            columns,
            blocks: Vec::new(),
        });
        self.count()
    }

    fn end_table(&mut self) -> Result<(), OpenError> {
        let Some(Open {
            mut table,
            row,
            headed,
            layout,
            ..
        }) = self.tables.pop()
        else {
            return Ok(());
        };
        table.columns = table.cells.iter().map(|c| c.column + 1).max().unwrap_or(0);
        let nested = |cell: &Cell| cell.blocks.iter().any(|b| matches!(b, Block::Table(_)));
        if layout || table.columns <= 1 && !headed || table.cells.iter().any(nested) {
            if let Some(output) = self.outputs.last_mut() {
                output.extend(table.cells.into_iter().flat_map(|cell| cell.blocks));
            }
            return Ok(());
        }
        let mut grid = vec![4.0_f64; table.columns];
        for cell in &mut table.cells {
            cell.rows = cell.rows.min(row + 1 - cell.row);
            cell.columns = cell.columns.min(table.columns - cell.column);
            if cell.columns == 1 {
                grid[cell.column] = grid[cell.column].max(extent(&cell.blocks));
            }
            if let Some(Block::Paragraph(last)) = cell.blocks.last_mut() {
                last.style.after = 0.0;
            }
        }
        table.grid = grid;
        self.push(Block::Table(table))?;
        self.after_table = true;
        Ok(())
    }

    fn item(&mut self, value: Option<i32>, look: Look) {
        let list = self
            .frames
            .iter_mut()
            .rev()
            .take_while(|frame| frame.kind != Kind::Cell)
            .find(|frame| frame.kind == Kind::List);
        let mut n = value.unwrap_or(1);
        if let Some(list) = list {
            n = value.unwrap_or(list.next);
            list.next = n.saturating_add(list.step);
        }
        self.marker = match look.list.unwrap_or("bullet") {
            "none" => None,
            "bullet" => Some(("•\t".into(), BULLET)),
            kind => Some((format!("{}.\t", label(n, kind)), NUMBER)),
        };
    }

    fn mark(&mut self, tag: &str, attributes: Attributes<'_>) {
        let name = (tag == "a").then(|| attributes.get("name")).flatten();
        for id in [attributes.get("id"), name].into_iter().flatten() {
            if id.is_empty() || id.len() > 512 {
                continue;
            }
            let anchor = self.host.anchor(&id);
            match &mut self.paragraph {
                Some(p) => p.anchors.push(anchor),
                None => self.anchors.push(anchor),
            }
        }
    }

    fn target(&self, href: &str) -> Option<Link> {
        let scheme = href.split(':').next().unwrap_or("").trim();
        if ["javascript", "vbscript", "data"]
            .iter()
            .any(|unsafe_scheme| scheme.eq_ignore_ascii_case(unsafe_scheme))
        {
            return None;
        }
        self.host.link(href)
    }

    fn link(&self) -> Option<Link> {
        self.frames
            .iter()
            .rev()
            .find_map(|frame| frame.link.clone())
    }

    fn heading(&self) -> Option<u8> {
        self.scope().find_map(|frame| match frame.kind {
            Kind::Heading(level) => Some(level),
            _ => None,
        })
    }

    fn run_style(&self) -> RunStyle {
        let look = self.top().look;
        RunStyle {
            bold: look.bold,
            italic: look.italic,
            underline: look.underline,
            strike: look.strike,
            small_caps: look.small_caps,
            all_caps: look.all_caps,
            background: look.marked.then_some(0xe6e6e6),
            script: look.script,
            monospace: look.monospace,
            ..self.heading().map(heading_style).unwrap_or_default()
        }
    }

    fn open(&mut self) -> Paragraph {
        if let Some(p) = self.paragraph.take() {
            return p;
        }
        let mut p = Paragraph {
            heading: self.heading(),
            anchors: std::mem::take(&mut self.anchors),
            ..Paragraph::default()
        };
        if let Some(block) = self.scope().find(|frame| frame.kind != Kind::Inline) {
            p.style.left = block.left;
        }
        p.style.align = self
            .frames
            .iter()
            .rev()
            .find(|frame| frame.kind != Kind::Inline)
            .map_or(Alignment::Left, |frame| frame.look.align);
        if let Some((marker, width)) = self.marker.take() {
            p.marker = Some(marker);
            p.style.first = -width;
        }
        let first = self.outputs.last().is_none_or(Vec::is_empty);
        (p.style.before, p.style.after) = if p.heading.is_some() {
            (if first { 0.0 } else { 10.0 }, 6.0)
        } else if self.scope().any(|frame| frame.kind == Kind::Pre) {
            (0.0, 0.0)
        } else if self.scope().any(|frame| frame.kind == Kind::Item) {
            (0.0, 2.0)
        } else {
            (0.0, AFTER)
        };
        if std::mem::take(&mut self.after_table) {
            p.style.before = p.style.before.max(AFTER);
        }
        p
    }

    fn text(&mut self, source: &str) -> Result<(), OpenError> {
        let look = self.top().look;
        if look.hidden || look.drawing || source.is_empty() {
            return Ok(());
        }
        if look.pre {
            return self.preformatted(source);
        }
        let space = |c: char| c.is_ascii_whitespace();
        let style = self.run_style();
        let link = self.link();
        if source.starts_with(space) && self.paragraph.is_some() && self.space.is_none() {
            self.space = Some((style.clone(), link.clone()));
        }
        let mut words = source.split_ascii_whitespace();
        let Some(word) = words.next() else {
            return Ok(());
        };
        let mut joined = String::with_capacity(source.len());
        joined.push_str(word);
        for word in words {
            joined.push(' ');
            joined.push_str(word);
        }
        let mut p = self.open();
        self.settle(&mut p);
        p.push(&joined, &style, link.as_ref());
        self.paragraph = Some(p);
        if source.ends_with(space) {
            self.space = Some((style, link));
        }
        self.texts()
    }

    fn settle(&mut self, p: &mut Paragraph) {
        if let Some((style, link)) = self.space.take()
            && p.runs.last().is_some_and(
                |run| !matches!(&run.content, Inline::Text(text) if text.ends_with(LINE)),
            )
        {
            p.push(" ", &style, link.as_ref());
        }
    }

    fn preformatted(&mut self, source: &str) -> Result<(), OpenError> {
        let source = source.replace("\r\n", "\n").replace('\r', "\n");
        let mut source = source.as_str();
        if std::mem::take(&mut self.first_line) {
            source = source.strip_prefix('\n').unwrap_or(source);
        }
        let style = self.run_style();
        let link = self.link();
        let (mut lines, mut listing, mut language) = (false, false, None);
        for frame in self.scope() {
            language = language.or(frame.language);
            listing |= frame.element.tag == "code" || frame.language.is_some();
            if frame.kind == Kind::Pre {
                lines = true;
                break;
            }
        }
        if lines && listing {
            let mut result = Ok(());
            code::highlight(language, source, &mut |piece| {
                if result.is_ok()
                    && let code::Piece::Text(token, text) = piece
                {
                    let code_style = code::style(token);
                    let style = RunStyle {
                        size: code_style.size,
                        token: code_style.token,
                        monospace: true,
                        ..style.clone()
                    };
                    result = self
                        .texts()
                        .and_then(|()| self.pre_runs(text, &style, link.as_ref(), true));
                }
            });
            result?;
        } else {
            self.pre_runs(source, &style, link.as_ref(), lines)?;
        }
        self.texts()
    }

    fn pre_runs(
        &mut self,
        source: &str,
        style: &RunStyle,
        link: Option<&Link>,
        lines: bool,
    ) -> Result<(), OpenError> {
        for (i, line) in source.split('\n').enumerate() {
            if i > 0 {
                if lines {
                    let p = self.open();
                    self.push(Block::Paragraph(p))?;
                } else if let Some(p) = &mut self.paragraph {
                    p.push(&LINE.to_string(), style, None);
                }
            }
            if !line.is_empty() && (lines || self.paragraph.is_some() || !line.trim().is_empty()) {
                let mut p = self.open();
                self.settle(&mut p);
                p.push(line, style, link);
                self.paragraph = Some(p);
            }
        }
        Ok(())
    }

    fn image(&mut self, attributes: Attributes<'_>, look: Look) -> Result<(), OpenError> {
        let source = ["src", "xlink:href", "href"]
            .iter()
            .find_map(|name| attributes.get(name));
        let Some(mut image) = source.and_then(|source| self.host.image(source.trim())) else {
            return match attributes.get("alt") {
                Some(alt) if alt.len() <= 4096 => self.text(&alt),
                _ => Ok(()),
            };
        };
        if image.width.max(image.height) < 2.0 {
            return Ok(());
        }
        if !look.drawing {
            let size = |name| {
                number(attributes, name)
                    .filter(|n| (1..=8192).contains(n))
                    .map(|n| f64::from(n) * 0.75)
            };
            let ratio = image.height / image.width;
            (image.width, image.height) = match (size("width"), size("height")) {
                (Some(width), Some(height)) => (width, height),
                (Some(width), None) => (width, width * ratio),
                (None, Some(height)) => (height / ratio, height),
                (None, None) => (image.width, image.height),
            };
        }
        image.alt = attributes.get("alt").map(Cow::into_owned);
        let style = self.run_style();
        let mut p = self.open();
        self.settle(&mut p);
        p.runs.push(Run {
            content: Inline::Image(image),
            style,
            link: None,
        });
        self.paragraph = Some(p);
        self.texts()
    }

    fn flush(&mut self) -> Result<(), OpenError> {
        self.space = None;
        let Some(mut p) = self.paragraph.take() else {
            return Ok(());
        };
        while let Some(run) = p.runs.last_mut() {
            if run.style.token.is_some() {
                break;
            }
            if let Inline::Text(text) = &mut run.content {
                text.truncate(text.trim_end_matches([LINE, ' ']).len());
                if text.is_empty() {
                    p.runs.pop();
                    continue;
                }
            }
            break;
        }
        if p.runs.is_empty() {
            self.anchors.append(&mut p.anchors);
            return Ok(());
        }
        self.push(Block::Paragraph(p))
    }

    fn push(&mut self, block: Block) -> Result<(), OpenError> {
        if let Some(output) = self.outputs.last_mut() {
            output.push(block);
        }
        self.count()
    }

    fn count(&mut self) -> Result<(), OpenError> {
        self.count += 1;
        if self.count > self.limit {
            return Err(OpenError::TooLarge);
        }
        Ok(())
    }

    fn texts(&mut self) -> Result<(), OpenError> {
        self.texts += 1;
        if self.texts > MAX_TEXTS {
            return Err(OpenError::TooLarge);
        }
        Ok(())
    }
}

fn last_paragraph(blocks: &mut [Block]) -> Option<&mut Paragraph> {
    blocks.iter_mut().rev().find_map(|block| match block {
        Block::Paragraph(p) => Some(p),
        Block::Table(_) => None,
    })
}

fn extent(blocks: &[Block]) -> f64 {
    let longest = blocks.iter().filter_map(|block| match block {
        Block::Paragraph(p) => Some(p),
        Block::Table(_) => None,
    });
    let longest = longest.map(|p| {
        p.runs
            .iter()
            .map(|run| match &run.content {
                Inline::Text(text) => text.chars().take(40).count(),
                Inline::Image(_) => 20,
                Inline::Math(math) => math.source.chars().take(40).count(),
            })
            .sum::<usize>()
    });
    (longest.max().unwrap_or(0) as f64 + 2.0).min(40.0)
}

#[cfg(test)]
mod tests;
