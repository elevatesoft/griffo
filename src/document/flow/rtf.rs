use std::{collections::HashMap, sync::Arc};

use super::{
    Alignment, Block, Cell, FlowDoc, Inline, Link, MAX_BLOCKS, MAX_DEPTH, OpenError, Paragraph,
    ParagraphStyle, Run, RunStyle, Table, image, points, text,
};

#[derive(Clone, Copy)]
enum Token<'a> {
    Group(usize),
    Word(&'a [u8], Option<i32>),
    Bytes(&'a [u8]),
    Binary(&'a [u8]),
    Hex(u8),
    Symbol(u8),
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|n| n as u8)
}

fn lex(mut input: &[u8]) -> Result<Vec<Token<'_>>, OpenError> {
    let mut out = Vec::new();
    let mut stack = Vec::new();
    while let Some((&b, rest)) = input.split_first() {
        let full = input;
        input = rest;
        if out.len() >= 600_000 || stack.len() >= MAX_DEPTH {
            return Err(OpenError::TooLarge);
        }
        let token = match b {
            b'{' => {
                stack.push(out.len());
                Token::Group(0)
            }
            b'}' => {
                let i = stack.pop().ok_or(OpenError::Damaged)?;
                out[i] = Token::Group(out.len() - i);
                if stack.is_empty() {
                    if !input.iter().all(u8::is_ascii_whitespace) {
                        return Err(OpenError::Damaged);
                    }
                    return Ok(out);
                }
                continue;
            }
            b'\\' => {
                let (&head, rest) = input.split_first().ok_or(OpenError::Damaged)?;
                input = rest;
                if head.is_ascii_alphabetic() {
                    let count = rest.iter().take_while(|b| b.is_ascii_alphabetic()).count();
                    let signed = rest.get(count) == Some(&b'-');
                    let start = count + usize::from(signed);
                    let digits = rest
                        .get(start..)
                        .ok_or(OpenError::Damaged)?
                        .iter()
                        .take_while(|b| b.is_ascii_digit())
                        .count();
                    let value = (digits > 0).then(|| {
                        let number = rest[start..start + digits].iter().fold(0i32, |n, b| {
                            n.saturating_mul(10).saturating_add(i32::from(b - b'0'))
                        });
                        if signed { -number } else { number }
                    });
                    input = &rest[if digits > 0 { start + digits } else { count }..];
                    if let Some(tail) = input.strip_prefix(b" ") {
                        input = tail;
                    }
                    let full_word = &full[1..2 + count];
                    if full_word == b"bin" {
                        let size = value
                            .and_then(|n| usize::try_from(n).ok())
                            .ok_or(OpenError::Damaged)?;
                        let (bytes, tail) =
                            input.split_at_checked(size).ok_or(OpenError::Damaged)?;
                        input = tail;
                        Token::Binary(bytes)
                    } else {
                        Token::Word(full_word, value)
                    }
                } else if head == b'\'' {
                    let digits = input.get(..2).ok_or(OpenError::Damaged)?;
                    let a = hex(digits[0]).ok_or(OpenError::Damaged)?;
                    let b = hex(digits[1]).ok_or(OpenError::Damaged)?;
                    input = &input[2..];
                    Token::Hex(a * 16 + b)
                } else {
                    Token::Symbol(head)
                }
            }
            b'\r' | b'\n' => continue,
            _ => {
                let count = rest
                    .iter()
                    .take_while(|b| !matches!(b, b'{' | b'}' | b'\\' | b'\r' | b'\n'))
                    .count();
                input = &rest[count..];
                Token::Bytes(&full[..count + 1])
            }
        };
        out.push(token);
    }
    Err(OpenError::Damaged)
}

#[derive(Clone, Default)]
struct State {
    run: RunStyle,
    para: ParagraphStyle,
    font: Option<i32>,
    codepage: Option<i32>,
    uc: usize,
    level: usize,
    list: Option<i32>,
    heading: Option<u8>,
    legacy: bool,
    in_table: bool,
    embedded: bool,
    link: Option<Link>,
}

#[derive(Default)]
struct Fonts {
    fonts: HashMap<i32, (Arc<str>, Option<i32>)>,
    default: Option<i32>,
    ansi: i32,
}

#[derive(Clone, Copy)]
struct Level {
    style: &'static str,
    start: i32,
}

#[derive(Default)]
struct Meta {
    fonts: Fonts,
    colors: Vec<Option<u32>>,
    lists: HashMap<i32, Vec<Level>>,
    overrides: HashMap<i32, i32>,
    width: Option<f64>,
}

type Group<'a, 'b> = (&'a [u8], &'b [Token<'a>]);

fn destination<'a, 'b>(g: &'b [Token<'a>]) -> Option<Group<'a, 'b>> {
    match g {
        [Token::Symbol(b'*'), Token::Word(name, _), rest @ ..]
        | [Token::Word(name, _), rest @ ..] => Some((name, rest)),
        _ => None,
    }
}

fn groups<'a, 'b>(
    t: &'b [Token<'a>],
    start: usize,
    end: usize,
) -> impl Iterator<Item = Group<'a, 'b>> {
    let mut i = start;
    std::iter::from_fn(move || {
        while i < end {
            let index = i;
            i += 1;
            if let Token::Group(length) = t[index] {
                let next = index + length;
                i = next;
                if let Some(group) = destination(&t[index + 1..next]) {
                    return Some(group);
                }
            }
        }
        None
    })
}

fn shape_text<'a, 'b>(tokens: &'b [Token<'a>], name: &[u8]) -> Option<&'b [Token<'a>]> {
    groups(tokens, 0, tokens.len()).find_map(|(kind, group)| {
        if kind == name {
            Some(group)
        } else if matches!(kind, b"shpinst" | b"shprslt" | b"do" | b"shp") {
            shape_text(group, name)
        } else {
            None
        }
    })
}

fn words(t: &[Token<'_>], name: &[u8]) -> Option<i32> {
    t.iter().find_map(|token| match token {
        Token::Word(word, v) if *word == name => *v,
        _ => None,
    })
}

fn charset(n: i32) -> Option<i32> {
    Some(match n {
        77 => 10000,
        128 => 932,
        129 => 949,
        130 => 1361,
        134 => 936,
        136 => 950,
        161 => 1253,
        162 => 1254,
        163 => 1258,
        177 => 1255,
        178 => 1256,
        186 => 1257,
        204 => 1251,
        222 => 874,
        238 => 1250,
        254 => 437,
        255 => 850,
        _ => return None,
    })
}

impl Meta {
    fn read(t: &[Token<'_>]) -> Self {
        let mut m = Self::default();
        m.fonts.ansi = 1252;
        let mut width: i32 = 12_240;
        let (mut left, mut right) = (1800, 1800);
        let mut i = 1;
        while i < t.len() {
            match t[i] {
                Token::Group(length) => i += length,
                Token::Word(w, arg) => {
                    match (w, arg) {
                        (b"ansicpg", Some(cp)) => m.fonts.ansi = cp,
                        (b"mac", _) => m.fonts.ansi = 10000,
                        (b"pc", _) => m.fonts.ansi = 437,
                        (b"pca", _) => m.fonts.ansi = 850,
                        (b"deff", v) => m.fonts.default = v,
                        (b"paperw", Some(n)) => width = n,
                        (b"margl", Some(n)) => left = n,
                        (b"margr", Some(n)) => right = n,
                        (b"pard" | b"plain", _) => break,
                        _ => {}
                    }
                    i += 1;
                }
                Token::Bytes(b) if b.iter().any(|b| !b.is_ascii_whitespace()) => break,
                _ => i += 1,
            }
        }
        m.width =
            Some(points(width.saturating_sub(left).saturating_sub(right)).clamp(120.0, 1600.0));
        let mut i = 1;
        while i < t.len() {
            let index = i;
            i += 1;
            let Token::Group(length) = t[index] else {
                continue;
            };
            let end = index + length;
            i = end;
            let Some((name, content)) = destination(&t[index + 1..end]) else {
                continue;
            };
            match name {
                b"fonttbl" => m.read_fonts(content),
                b"colortbl" => m.read_colors(content),
                b"listtable" => {
                    for (_, list) in groups(content, 0, content.len())
                        .filter(|(n, _)| *n == b"list")
                        .take(4096)
                    {
                        if let Some(id) = words(list, b"listid") {
                            let levels = groups(list, 0, list.len())
                                .filter(|(n, _)| *n == b"listlevel")
                                .take(9)
                                .map(|(_, level)| Level {
                                    style: match words(level, b"levelnfc")
                                        .or_else(|| words(level, b"levelnfcn"))
                                    {
                                        Some(1) => "upperRoman",
                                        Some(2) => "lowerRoman",
                                        Some(3) => "upperLetter",
                                        Some(4) => "lowerLetter",
                                        Some(23) => "bullet",
                                        Some(255) => "none",
                                        _ => "decimal",
                                    },
                                    start: words(level, b"levelstartat").unwrap_or(1),
                                })
                                .collect();
                            m.lists.insert(id, levels);
                        }
                    }
                }
                b"listoverridetable" => {
                    for (_, list) in groups(content, 0, content.len())
                        .filter(|(n, _)| *n == b"listoverride")
                        .take(4096)
                    {
                        if let (Some(list_id), Some(alias)) =
                            (words(list, b"listid"), words(list, b"ls"))
                        {
                            m.overrides.insert(alias, list_id);
                        }
                    }
                }
                _ => {}
            }
        }
        m
    }

    fn read_fonts(&mut self, t: &[Token<'_>]) {
        let mut id = None;
        let mut cp = None;
        let mut name = Vec::new();
        let mut i = 0;
        while i < t.len() {
            let token = t[i];
            i += 1;
            match token {
                Token::Group(length) => {
                    let end = i - 1 + length;
                    if matches!(t.get(i), Some(Token::Word(b"f", _))) {
                        self.read_fonts(&t[i..end]);
                    }
                    i = end;
                }
                Token::Word(b"f", n) => {
                    id = n;
                    cp = None;
                    name.clear();
                }
                Token::Word(b"fcharset", Some(n)) => cp = cp.or_else(|| charset(n)),
                Token::Word(b"cpg", n) => cp = n,
                Token::Bytes(bytes) if id.is_some() => {
                    let stop = bytes.iter().position(|b| *b == b';');
                    let font_name = &bytes[..stop.unwrap_or(bytes.len()).min(128)];
                    name.extend_from_slice(font_name);
                    if stop.is_some() {
                        if let Some(id) = id.take().filter(|_| self.fonts.fonts.len() < 2048) {
                            let name = decode(&name, cp.unwrap_or(self.fonts.ansi));
                            self.fonts.fonts.insert(id, (name.trim().into(), cp));
                        }
                        name.clear();
                    }
                    name.truncate(128);
                }
                Token::Hex(b) if name.len() < 128 => name.push(b),
                _ => {}
            }
        }
    }

    fn read_colors(&mut self, t: &[Token<'_>]) {
        let mut rgb = None;
        for token in t {
            match token {
                Token::Word(w, Some(n)) => {
                    let shift = match *w {
                        b"red" => 16,
                        b"green" => 8,
                        b"blue" => 0,
                        _ => continue,
                    };
                    let value = rgb.get_or_insert(0);
                    *value = (*value & !(255 << shift)) | ((*n).clamp(0, 255) as u32) << shift;
                }
                Token::Bytes(b) => {
                    for _ in b.iter().filter(|&&x| x == b';') {
                        if self.colors.len() == 4096 {
                            return;
                        }
                        self.colors.push(rgb.take());
                    }
                }
                _ => {}
            }
        }
    }
}

pub(super) fn parse(data: &[u8]) -> Result<FlowDoc, OpenError> {
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    if !data.starts_with(b"{\\rtf") {
        return Err(OpenError::Damaged);
    }
    let tokens = lex(data)?;
    if !matches!(tokens.get(1), Some(Token::Word(b"rtf", Some(1)))) {
        return Err(OpenError::Unsupported);
    }
    let meta = Meta::read(&tokens);
    let mut state = State {
        uc: 1,
        ..State::default()
    };
    set_font(&meta, &mut state, meta.fonts.default);
    let mut reader = Reader::new(meta);
    reader.walk(&tokens[2..], &mut state)?;
    reader.flush(&state);
    if !reader.paragraph.runs.is_empty() {
        reader.paragraph(&state)?;
    }
    if reader.row_active {
        reader.end_row(&state)?;
    }
    reader.commit_table();
    Ok(FlowDoc {
        blocks: reader.blocks,
        width: reader.meta.width,
        ..FlowDoc::default()
    })
}

struct Reader {
    meta: Meta,
    blocks: Vec<Block>,
    paragraph: Paragraph,
    row: Vec<Vec<Block>>,
    cell: Vec<Block>,
    table: Table,
    row_index: usize,
    row_active: bool,
    count: usize,
    bytes: Vec<u8>,
    fallback: usize,
    surrogate: Option<u16>,
    pixels: u64,
    counters: HashMap<(i32, usize), i32>,
}

impl Reader {
    fn new(meta: Meta) -> Self {
        Self {
            meta,
            blocks: Vec::new(),
            paragraph: Paragraph::default(),
            row: Vec::new(),
            cell: Vec::new(),
            table: Table::default(),
            row_index: 0,
            row_active: false,
            count: 0,
            bytes: Vec::new(),
            fallback: 0,
            surrogate: None,
            pixels: 0,
            counters: HashMap::new(),
        }
    }

    fn walk(&mut self, t: &[Token<'_>], s: &mut State) -> Result<(), OpenError> {
        let mut i = 0;
        while i < t.len() {
            let token = t[i];
            i += 1;
            match token {
                Token::Group(length) => {
                    let end = i - 1 + length;
                    self.flush(s);
                    self.fallback = 0;
                    let mut child = s.clone();
                    let g = &t[i..end];
                    match destination(g) {
                        Some((b"pict", content)) => self.picture(content, s),
                        Some((b"listtext" | b"pntext", content)) => {
                            let marker = plain(content, self.codepage(s), 128);
                            if !marker.trim().is_empty() && self.paragraph.marker.is_none() {
                                self.paragraph.marker = Some(marker);
                            }
                        }
                        Some((b"pn", _)) => s.legacy = true,
                        Some((b"field", content)) => self.field(content, s)?,
                        Some((b"footnote", content)) => {
                            self.embedded(content, s, " [", "]")?;
                        }
                        Some((b"shp" | b"do", content)) => {
                            if let Some(text) = shape_text(content, b"shptxt")
                                .or_else(|| shape_text(content, b"dptxbxtext"))
                            {
                                self.embedded(text, s, "\u{2028}", "\u{2028}")?;
                            }
                        }
                        Some((b"shptxt" | b"dptxbxtext", content)) => {
                            self.embedded(content, s, "\u{2028}", "\u{2028}")?;
                        }
                        Some((
                            b"fonttbl" | b"colortbl" | b"stylesheet" | b"info" | b"listtable"
                            | b"listoverridetable" | b"generator" | b"object" | b"objdata"
                            | b"nonshppict" | b"filetbl" | b"datastore" | b"themedata"
                            | b"xmlnstbl" | b"header" | b"headerl" | b"headerr" | b"headerf"
                            | b"footer" | b"footerl" | b"footerr" | b"footerf" | b"annotation"
                            | b"fldinst",
                            _,
                        )) => {}
                        Some((b"shppict" | b"fldrslt", content)) => {
                            self.walk(content, &mut child)?
                        }
                        _ if matches!(g.first(), Some(Token::Symbol(b'*'))) => {}
                        _ => self.walk(g, &mut child)?,
                    }
                    self.flush(&child);
                    self.fallback = 0;
                    i = end;
                }
                Token::Bytes(bytes) => {
                    let skip = self.fallback.min(bytes.len());
                    self.fallback -= skip;
                    self.bytes.extend_from_slice(&bytes[skip..]);
                }
                Token::Hex(b) => self.byte(b),
                Token::Symbol(b'\\' | b'{' | b'}') => {
                    if let Token::Symbol(b) = token {
                        self.byte(b);
                    }
                }
                Token::Symbol(symbol @ (b'~' | b'_' | b'-')) => {
                    if self.fallback != 0 {
                        self.fallback -= 1;
                    } else {
                        self.flush(s);
                        self.write(
                            match symbol {
                                b'~' => "\u{a0}",
                                b'_' => "\u{2011}",
                                _ => "\u{ad}",
                            },
                            s,
                        );
                    }
                }
                Token::Word(b"u", Some(n)) => {
                    self.flush_bytes(s);
                    let unit = n as u16;
                    if let Some(high) = self.surrogate.take() {
                        if (0xdc00..=0xdfff).contains(&unit) {
                            let cp = 0x10000 + ((u32::from(high) - 0xd800) << 10) + u32::from(unit)
                                - 0xdc00;
                            if let Some(c) = char::from_u32(cp) {
                                self.write(c.encode_utf8(&mut [0; 4]), s);
                            }
                            self.fallback = s.uc;
                            continue;
                        }
                        self.write("�", s);
                    }
                    if (0xd800..=0xdbff).contains(&unit) {
                        self.surrogate = Some(unit);
                    } else {
                        self.write(
                            char::from_u32(u32::from(unit))
                                .unwrap_or('�')
                                .encode_utf8(&mut [0; 4]),
                            s,
                        );
                    }
                    self.fallback = s.uc;
                }
                Token::Word(word, arg) => {
                    self.flush(s);
                    self.control(word, arg, s)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn byte(&mut self, b: u8) {
        if self.fallback == 0 {
            self.bytes.push(b);
        } else {
            self.fallback -= 1;
        }
    }

    fn codepage(&self, s: &State) -> i32 {
        s.codepage
            .or_else(|| self.meta.fonts.fonts.get(&s.font?).and_then(|f| f.1))
            .unwrap_or(self.meta.fonts.ansi)
    }

    fn flush_bytes(&mut self, s: &State) {
        if !self.bytes.is_empty() {
            if self.surrogate.take().is_some() {
                self.write("�", s);
            }
            let decoded = decode(&self.bytes, self.codepage(s));
            self.write(&decoded, s);
            self.bytes.clear();
        }
    }

    fn flush(&mut self, s: &State) {
        self.flush_bytes(s);
        if self.surrogate.take().is_some() {
            self.write("�", s);
        }
    }

    fn write(&mut self, value: &str, s: &State) {
        self.paragraph.style = s.para.clone();
        self.paragraph.heading = s.heading;
        self.paragraph.push(value, &s.run, s.link.as_ref());
    }

    fn control(&mut self, word: &[u8], arg: Option<i32>, s: &mut State) -> Result<(), OpenError> {
        if s.embedded {
            match word {
                b"par" | b"row" | b"cell" => {
                    self.write(if word == b"cell" { "\t" } else { "\u{2028}" }, s);
                    return Ok(());
                }
                b"intbl" | b"trowd" => return Ok(()),
                _ => {}
            }
        }
        let n = arg.unwrap_or(0);
        let active = arg != Some(0);
        let color = |n: i32| {
            self.meta
                .colors
                .get(usize::try_from(n).ok()?)
                .copied()
                .flatten()
        };
        match word {
            b"pard" => {
                s.para = ParagraphStyle::default();
                s.heading = None;
                s.list = None;
                s.legacy = false;
                s.level = 0;
                s.in_table = false;
            }
            b"plain" => {
                s.run = RunStyle::default();
                set_font(&self.meta, s, self.meta.fonts.default);
            }
            b"par" => self.paragraph(s)?,
            b"line" => self.write("\u{2028}", s),
            b"tab" => self.write("\t", s),
            b"lquote" => self.write("‘", s),
            b"rquote" => self.write("’", s),
            b"ldblquote" => self.write("“", s),
            b"rdblquote" => self.write("”", s),
            b"emdash" => self.write("—", s),
            b"endash" => self.write("–", s),
            b"bullet" => self.write("•", s),
            b"b" => s.run.bold = active,
            b"i" => s.run.italic = active,
            b"ul" | b"ulw" | b"uldb" => s.run.underline = active,
            b"ulnone" => s.run.underline = false,
            b"strike" | b"striked" => s.run.strike = active,
            b"scaps" => s.run.small_caps = active,
            b"caps" => s.run.all_caps = active,
            b"super" => s.run.script = 1,
            b"sub" => s.run.script = -1,
            b"nosupersub" => s.run.script = 0,
            b"fs" => s.run.size = (f64::from(n) / 2.0).clamp(1.0, 180.0),
            b"cf" => s.run.color = color(n),
            b"highlight" | b"cb" => s.run.background = color(n),
            b"f" => set_font(&self.meta, s, arg),
            b"cpg" => s.codepage = arg,
            b"uc" => s.uc = n.clamp(0, 64) as usize,
            b"ql" => s.para.align = Alignment::Left,
            b"qc" => s.para.align = Alignment::Center,
            b"qr" => s.para.align = Alignment::Right,
            b"qj" => s.para.align = Alignment::Justified,
            b"li" | b"lin" => s.para.left = points(n),
            b"ri" | b"rin" => s.para.right = points(n),
            b"fi" => s.para.first = points(n),
            b"sb" => s.para.before = points(n).clamp(0.0, 360.0),
            b"sa" => s.para.after = points(n).clamp(0.0, 360.0),
            b"sl" => {
                s.para.line_height = (n != 0).then(|| points(n.saturating_abs()).clamp(1.0, 360.0));
                s.para.exact_line_height = n < 0;
            }
            b"slmult" if n == 1 => {
                s.para.line_multiple = s
                    .para
                    .line_height
                    .take()
                    .map(|p| (p / 12.0).clamp(0.25, 8.0));
            }
            b"outlinelevel" => s.heading = (0..9).contains(&n).then_some(n as u8 + 1),
            b"ls" => s.list = arg.filter(|&i| i > 0),
            b"ilvl" => s.level = n.clamp(0, 8) as usize,
            b"trowd" => {
                if self.row_active {
                    self.end_row(s)?;
                }
                self.row_active = true;
            }
            b"intbl" => {
                s.in_table = active;
                self.row_active |= active;
            }
            b"cell" => self.end_cell(s)?,
            b"row" => {
                self.end_row(s)?;
                s.in_table = false;
            }
            _ => {}
        }
        Ok(())
    }

    fn paragraph(&mut self, s: &State) -> Result<(), OpenError> {
        self.count += 1;
        if self.count > MAX_BLOCKS {
            return Err(OpenError::TooLarge);
        }
        let mut p = std::mem::take(&mut self.paragraph);
        if p.runs.is_empty() {
            p.style = s.para.clone();
            p.heading = s.heading;
        }
        if let Some(id) = s.list {
            let style = self
                .meta
                .overrides
                .get(&id)
                .and_then(|id| self.meta.lists.get(id))
                .and_then(|list| list.get(s.level))
                .copied()
                .unwrap_or(Level {
                    style: "bullet",
                    start: 1,
                });
            let count = self.counters.entry((id, s.level)).or_insert(style.start);
            if p.marker.is_none() && style.style != "none" {
                let label = if style.style == "bullet" {
                    "•".into()
                } else {
                    format!("{}.", super::docx::label(*count, style.style))
                };
                p.marker = Some(format!("{label}\t"));
            }
            *count = count.saturating_add(1);
            for level in s.level + 1..9 {
                self.counters.remove(&(id, level));
            }
        } else if p.marker.is_none() && s.legacy {
            p.marker = Some("•\t".into());
        }
        if p.marker.as_ref().is_some_and(|m| m.ends_with('\t')) && p.style.first >= 0.0 {
            p.style.left += 18.0;
            p.style.first = -18.0;
        }
        if s.in_table || self.row_active {
            self.cell.push(Block::Paragraph(p));
        } else {
            self.commit_table();
            self.blocks.push(Block::Paragraph(p));
        }
        Ok(())
    }

    fn end_cell(&mut self, s: &State) -> Result<(), OpenError> {
        if !self.paragraph.runs.is_empty() || self.cell.is_empty() {
            self.row_active = true;
            self.paragraph(s)?;
        }
        let cell = std::mem::take(&mut self.cell);
        if self.row.len() < 64 {
            self.row.push(cell);
        } else if let Some(last) = self.row.last_mut() {
            last.extend(cell);
        }
        Ok(())
    }

    fn end_row(&mut self, s: &State) -> Result<(), OpenError> {
        if !self.cell.is_empty() || !self.paragraph.runs.is_empty() {
            self.end_cell(s)?;
        }
        self.table.columns = self.table.columns.max(self.row.len());
        for (column, blocks) in self.row.drain(..).enumerate() {
            self.table.cells.push(Cell {
                row: self.row_index,
                column,
                rows: 1,
                columns: 1,
                blocks,
            });
        }
        self.row_index += 1;
        self.row_active = false;
        Ok(())
    }

    fn commit_table(&mut self) {
        if !self.table.cells.is_empty() {
            self.blocks
                .push(Block::Table(std::mem::take(&mut self.table)));
            self.row_index = 0;
        }
    }

    fn field(&mut self, t: &[Token<'_>], s: &State) -> Result<(), OpenError> {
        let mut link = None;
        let mut result = None;
        for (name, content) in groups(t, 0, t.len()) {
            if name == b"fldinst" {
                let inst = plain(content, self.codepage(s), 4096);
                let mut words = inst.splitn(2, char::is_whitespace);
                if words
                    .next()
                    .is_some_and(|w| w.eq_ignore_ascii_case("HYPERLINK"))
                    && let Some(target) = words.next().map(str::trim_start)
                {
                    link = target
                        .strip_prefix('"')
                        .and_then(|x| x.split('"').next())
                        .or_else(|| target.split_whitespace().next())
                        .and_then(Link::target);
                }
            }
            if name == b"fldrslt" {
                result = Some(content);
            }
        }
        if let Some(content) = result {
            let mut child = s.clone();
            child.link = link;
            self.walk(content, &mut child)?;
            self.flush(&child);
        }
        Ok(())
    }

    fn embedded(
        &mut self,
        content: &[Token<'_>],
        parent: &State,
        before: &str,
        after: &str,
    ) -> Result<(), OpenError> {
        let mut child = parent.clone();
        child.embedded = true;
        child.run.script = 0;
        if before != "\u{2028}" || !self.paragraph.runs.is_empty() {
            self.write(before, &child);
        }
        let original_end = self.paragraph.runs.last().map(|r| match &r.content {
            Inline::Text(text) => text.len(),
            Inline::Image(_) | Inline::Math(_) => 0,
        });
        let original_runs = self.paragraph.runs.len();
        self.walk(content, &mut child)?;
        self.flush(&child);
        let added_runs = self.paragraph.runs.len() > original_runs;
        if let Some(Run {
            content: Inline::Text(text),
            ..
        }) = self.paragraph.runs.last_mut()
            && text.ends_with('\u{2028}')
            && (added_runs || Some(text.len()) > original_end)
        {
            text.pop();
        }
        child.para = parent.para.clone();
        child.heading = parent.heading;
        child.run = parent.run.clone();
        child.run.script = 0;
        self.write(after, &child);
        Ok(())
    }

    fn picture(&mut self, t: &[Token<'_>], s: &State) {
        if !t
            .iter()
            .any(|n| matches!(n, Token::Word(b"pngblip" | b"jpegblip", _)))
        {
            return;
        }
        let mut bytes = Vec::new();
        let mut high = None;
        let mut i = 0;
        while i < t.len() {
            let token = t[i];
            i += 1;
            match token {
                Token::Group(length) => i = i - 1 + length,
                Token::Binary(b) => {
                    if bytes.len() + b.len() > 8 * 1024 * 1024 {
                        return;
                    }
                    bytes.extend_from_slice(b);
                }
                Token::Bytes(b) => {
                    for byte in b.iter().copied().filter(|b| !b.is_ascii_whitespace()) {
                        let Some(n) = hex(byte) else { return };
                        if let Some(h) = high.take() {
                            bytes.push(h * 16 + n);
                        } else {
                            high = Some(n);
                        }
                        if bytes.len() > 8 * 1024 * 1024 {
                            return;
                        }
                    }
                }
                Token::Hex(b) => bytes.push(b),
                _ => {}
            }
        }
        if high.is_some() {
            return;
        }
        if let Some((mut image, pixels)) = image::embedded(bytes) {
            self.pixels = self.pixels.saturating_add(pixels);
            if self.pixels > image::MAX_DOCUMENT_PIXELS {
                return;
            }
            if let Some(w) = words(t, b"picwgoal").filter(|&n| n > 0) {
                image.width = points(w);
            }
            if let Some(h) = words(t, b"pichgoal").filter(|&n| n > 0) {
                image.height = points(h);
            }
            self.paragraph.runs.push(Run {
                content: Inline::Image(image),
                style: s.run.clone(),
                link: None,
            });
        }
    }
}

fn set_font(meta: &Meta, s: &mut State, id: Option<i32>) {
    s.font = id;
    s.run.font = id
        .and_then(|f| meta.fonts.fonts.get(&f))
        .map(|f| f.0.clone());
}

fn plain(t: &[Token<'_>], cp: i32, limit: usize) -> String {
    let mut bytes = Vec::new();
    for n in t {
        match *n {
            Token::Bytes(b) => bytes.extend_from_slice(&b[..b.len().min(limit - bytes.len())]),
            Token::Hex(b) | Token::Symbol(b @ (b'\\' | b'{' | b'}')) => bytes.push(b),
            Token::Word(b"tab", _) => bytes.push(b'\t'),
            _ => {}
        }
        if bytes.len() >= limit {
            break;
        }
    }
    decode(&bytes, cp)
}

pub(super) fn decode(bytes: &[u8], cp: i32) -> String {
    if bytes.is_ascii() && cp != 1200 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    if cp == 65001 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    #[cfg(unix)]
    if cp != 1252
        && let Some(text) = iconv(bytes, cp)
    {
        return text;
    }
    #[cfg(windows)]
    if cp != 1252
        && let Some(text) = windows_decode(bytes, cp)
    {
        return text;
    }
    bytes.iter().copied().map(text::latin).collect()
}

#[cfg(windows)]
fn windows_decode(bytes: &[u8], cp: i32) -> Option<String> {
    use windows::Win32::Globalization::{MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};

    if cp == 1200 {
        let (pairs, tail) = bytes.as_chunks::<2>();
        let text = char::decode_utf16(pairs.iter().copied().map(u16::from_le_bytes))
            .map(|unit| unit.unwrap_or('\u{fffd}'))
            .chain((!tail.is_empty()).then_some('\u{fffd}'))
            .collect();
        return Some(text);
    }
    if !(1..=65535).contains(&cp) {
        return None;
    }
    let flags = MULTI_BYTE_TO_WIDE_CHAR_FLAGS::default();
    let length = unsafe { MultiByteToWideChar(cp as u32, flags, bytes, None) };
    if length <= 0 {
        return None;
    }
    let mut wide = vec![0; length as usize];
    let written = unsafe { MultiByteToWideChar(cp as u32, flags, bytes, Some(&mut wide)) };
    (written > 0).then(|| String::from_utf16_lossy(&wide[..written as usize]))
}

#[cfg(unix)]
fn iconv(bytes: &[u8], cp: i32) -> Option<String> {
    use std::ffi::{CString, c_char, c_int, c_void};
    #[cfg(target_os = "macos")]
    #[link(name = "iconv")]
    unsafe extern "C" {
        fn iconv_open(to: *const c_char, from: *const c_char) -> *mut c_void;
        fn iconv(
            cd: *mut c_void,
            input: *mut *const c_char,
            in_len: *mut usize,
            output: *mut *mut c_char,
            out_len: *mut usize,
        ) -> usize;
        fn iconv_close(cd: *mut c_void) -> c_int;
    }
    #[cfg(not(target_os = "macos"))]
    unsafe extern "C" {
        fn iconv_open(to: *const c_char, from: *const c_char) -> *mut c_void;
        fn iconv(
            cd: *mut c_void,
            input: *mut *const c_char,
            in_len: *mut usize,
            output: *mut *mut c_char,
            out_len: *mut usize,
        ) -> usize;
        fn iconv_close(cd: *mut c_void) -> c_int;
    }
    let name = match cp {
        10000 => "MACINTOSH".into(),
        1200 => "UTF-16LE".into(),
        932 => "SHIFT_JIS".into(),
        936 => "GBK".into(),
        949 => "CP949".into(),
        950 => "BIG5".into(),
        20866 => "KOI8-R".into(),
        20932 => "EUC-JP".into(),
        28592..=28597 => format!("ISO-8859-{}", cp - 28590),
        cp if (1..=65535).contains(&cp) => format!("CP{cp}"),
        _ => return None,
    };
    let from = CString::new(name).ok()?;
    let cd = unsafe { iconv_open(c"UTF-8".as_ptr(), from.as_ptr()) };
    if cd as usize == usize::MAX {
        return None;
    }
    let mut input = bytes.as_ptr().cast();
    let mut in_len = bytes.len();
    let mut output = vec![0u8; bytes.len().checked_mul(4)?];
    let mut target = output.as_mut_ptr().cast();
    let mut out_len = output.len();
    let mut result = String::new();
    while in_len != 0 {
        let before = in_len;
        let status = unsafe { iconv(cd, &mut input, &mut in_len, &mut target, &mut out_len) };
        let length = output.len() - out_len;
        result.push_str(&String::from_utf8_lossy(&output[..length]));
        if status == usize::MAX && in_len > 0 {
            result.push('�');
            input = unsafe { input.add(1) };
            in_len -= 1;
        } else if in_len == before {
            break;
        }
        target = output.as_mut_ptr().cast();
        out_len = output.len();
    }
    unsafe {
        iconv_close(cd);
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paragraph(doc: &FlowDoc, i: usize) -> &Paragraph {
        let Block::Paragraph(p) = &doc.blocks[i] else {
            panic!()
        };
        p
    }

    fn text(p: &Paragraph) -> String {
        p.runs
            .iter()
            .filter_map(|r| match &r.content {
                Inline::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn rich_group_scope_codepages_and_ignorable_destinations() {
        let doc = parse(br"{\rtf1\ansi\ansicpg1252\deff0{\fonttbl{\f0\fnil Arial;}{\f1\fnil\fcharset128 Osaka;}}{\colortbl;\red20\green32\blue44;}\pard Normal {\b\cf1 bold} {\f1\'82\'a0} \u-10179?\u-8704? {\*\unknown invisible} \par}").unwrap();
        let p = paragraph(&doc, 0);
        assert_eq!(text(p), "Normal bold あ 😀  ");
        assert_eq!(p.runs[0].style.font.as_deref(), Some("Arial"));
        assert!(p.runs[1].style.bold);
        assert_eq!(p.runs[1].style.color, Some(0x14202c));
        assert!(!p.runs[2].style.bold);
    }

    #[test]
    fn list_table_and_image_projection() {
        let doc = parse(br"{\rtf1{\*\listtable{\list{\listlevel\levelnfc0\levelstartat3}\listid2}}{\*\listoverridetable{\listoverride\listid2\ls1}}\pard\ls1 First\par Second\par\pard\trowd\intbl One\cell Two\cell\row\pard Before {\pict\pngblip\picwgoal200\pichgoal100 89504e470d0a1a0a0000000d49484452000000010000000108000000003a7e9b550000000a49444154789c636000000002000148afa4710000000049454e44ae426082} after\par}").unwrap();
        assert_eq!(paragraph(&doc, 0).marker.as_deref(), Some("3.\t"));
        assert_eq!(paragraph(&doc, 1).marker.as_deref(), Some("4.\t"));
        let Block::Table(t) = &doc.blocks[2] else {
            panic!()
        };
        assert_eq!(t.columns, 2);
        assert_eq!(t.cells.len(), 2);
        let p = paragraph(&doc, 3);
        assert_eq!(text(p), "Before  after");
        assert!(matches!(&p.runs[1].content, Inline::Image(i) if i.width == 10.0));
    }

    #[test]
    fn retains_footnotes_and_one_copy_of_shape_text_in_source_order() {
        let doc = parse(br"{\rtf1{\header ignored}Text{\super\chftn{\footnote \chftn note\par more}} after{\shp{\*\shpinst{\shptxt modern\par}}{\shprslt{\*\do{\dptxbxtext duplicate\par}}}} end\par{\*\do{\dptxbxtext legacy\par}}{\caps Caps} {\scaps Small}\par}").unwrap();
        let p = paragraph(&doc, 0);
        assert_eq!(
            text(p),
            "Text [note\u{2028}more] after\u{2028}modern\u{2028} end"
        );
        let p = paragraph(&doc, 1);
        assert_eq!(text(p), "legacy\u{2028}Caps Small");
        assert!(p.runs.iter().any(|r| r.style.all_caps));
        assert!(p.runs.iter().any(|r| r.style.small_caps));
    }

    #[test]
    fn rejects_bad_groups_and_truncated_controls() {
        for bad in [
            br"{\rtf1 missing".as_slice(),
            br"{\rtf1 \'zz}",
            br"{\rtf1\bin100 xx}",
            br"{\rtf1}}",
        ] {
            assert!(matches!(parse(bad), Err(OpenError::Damaged)));
        }
        let nested = format!("{{\\rtf1 {}x{}}}", "{".repeat(100), "}".repeat(100));
        assert!(matches!(parse(nested.as_bytes()), Err(OpenError::TooLarge)));
    }
}
