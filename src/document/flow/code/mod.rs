mod languages;

use std::path::Path;

use super::{Block, FlowDoc, MAX_FILE, OpenError, Paragraph, RunStyle, text};

pub(crate) use languages::Language;
use languages::{
    CHARS, CSS, HEREDOC, IGNORE_CASE, LOOSE, METHODS, MULTILINE, NESTED, OPEN, RAW, REGEX, SHELL,
    SPACED, Syntax,
};

pub(crate) const TAB: usize = 4;
const SIZE: f64 = 9.75;
const LINE_HEIGHT: f64 = 15.75;
const BLOCK_LINES: usize = 16;
const MAX_LINE: usize = 2048;
const PREVIEW_BLOCKS: usize = 24;
const MAX_HIGHLIGHT: usize = 4 * 1024 * 1024;
const MAX_REGEX: usize = 1024;
const MAX_UNCLOSED: usize = 1024;
const MAX_KEYWORD: usize = 32;
const MAX_SIGNATURE: usize = 1024;
const MAX_TITLE: usize = 200;
const MAX_NAMES: usize = 10_000;
const DECLARATIONS: &str = "class @implementation @interface @protocol concept def defmodule defprotocol defn enum extension fn fun func function interface message module namespace newtype object protocol record service struct trait type typealias union";
const TYPES_IN_C: &str = "class enum struct union";
const LITERALS: &str =
    "$false $null $true false inf missing nan nil none nothing null nullptr true undefined";
const SWITCHES: &str = "no off on yes";
const PRIMITIVES: &str = "any bigint blob bool boolean byte bytes char date decimal double f32 f64 float float32 float64 i128 i16 i32 i64 i8 int int16 int32 int64 int8 integer isize json jsonb long numeric real rune sbyte short smallint str string text timestamp u128 u16 u32 u64 u8 uint uint16 uint32 uint64 uint8 ulong unsigned usize ushort varchar void wchar_t";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Token {
    Text,
    Comment,
    String,
    Number,
    Keyword,
    Name,
}

pub(super) enum Piece<'s> {
    Text(Token, &'s str),
    Name(Name),
}

pub(crate) struct Name {
    pub title: String,
    pub level: u8,
    pub offset: usize,
}

pub(crate) fn for_path(path: &Path) -> Option<&'static Language> {
    let name = path.file_name()?.to_str()?;
    let listed = |list: &str, name: &str| {
        !name.is_empty() && list.split(' ').any(|n| n.eq_ignore_ascii_case(name))
    };
    languages::ALL
        .iter()
        .find(|l| listed(l.files, name))
        .or_else(|| {
            let extension = path.extension()?.to_str()?;
            languages::ALL
                .iter()
                .find(|l| listed(l.extensions, extension))
        })
}

pub(super) fn for_fence(info: &str) -> Option<&'static Language> {
    let info = info.trim_start().trim_start_matches(['{', '.']);
    let name = info
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '{' | '}' | ':'))
        .next()
        .filter(|name| !name.is_empty())?;
    languages::ALL.iter().find(|l| {
        [l.fences, l.extensions]
            .iter()
            .flat_map(|list| list.split(' '))
            .any(|n| n.eq_ignore_ascii_case(name))
    })
}

pub(super) fn read(
    data: &[u8],
    language: &Language,
    mut preview: Option<&mut dyn FnMut(FlowDoc)>,
) -> Result<FlowDoc, OpenError> {
    if data.len() > MAX_FILE {
        return Err(OpenError::TooLarge);
    }
    let decoded = text::decode(data);
    if decoded.chars().take(8192).any(|c| c == '\0') {
        return Err(OpenError::Unsupported);
    }
    let source = text::normalize(&decoded);
    let (source, newline) = match source.strip_suffix('\n') {
        Some(source) => (source, true),
        None => (&*source, false),
    };
    let mut doc = FlowDoc {
        code: true,
        ..FlowDoc::default()
    };
    let mut current = paragraph();
    let (mut lines, mut length, mut offset, mut names) = (0, 0, 0, 0);
    highlight(Some(language), source, &mut |piece| {
        let (style, mut text) = match piece {
            Piece::Text(token, text) => (style(token), text),
            Piece::Name(name) => {
                names += 1;
                if names <= MAX_NAMES {
                    current.names.push(Name { offset, ..name });
                }
                return;
            }
        };
        loop {
            let newline = text.find('\n').unwrap_or(text.len());
            let cut = text.floor_char_boundary(MAX_LINE.saturating_sub(length));
            current.continues = cut < newline;
            let end = if current.continues { cut } else { newline };
            if end == text.len() {
                current.push(text, &style, None);
                length += end;
                offset += end;
                return;
            }
            let next = end + usize::from(!current.continues);
            (lines, length) = (lines + 1, 0);
            if lines < BLOCK_LINES && !current.continues {
                current.push(&text[..next], &style, None);
                offset += next;
            } else {
                current.push(&text[..end], &style, None);
                let block = std::mem::replace(&mut current, paragraph());
                doc.blocks.push(Block::Paragraph(block));
                (lines, offset) = (0, 0);
                if doc.blocks.len() == PREVIEW_BLOCKS
                    && let Some(preview) = preview.take()
                {
                    let blocks = std::mem::take(&mut doc.blocks);
                    preview(FlowDoc {
                        blocks,
                        code: true,
                        ..FlowDoc::default()
                    });
                }
            }
            text = &text[next..];
        }
    });
    current.continues = !newline;
    doc.blocks.push(Block::Paragraph(current));
    Ok(doc)
}

pub(super) fn paragraph() -> Paragraph {
    let mut paragraph = Paragraph::default();
    paragraph.style.line_height = Some(LINE_HEIGHT);
    paragraph.style.exact_line_height = true;
    paragraph.style.centered_lines = true;
    paragraph
}

pub(super) fn style(token: Token) -> RunStyle {
    RunStyle {
        size: SIZE,
        monospace: true,
        token: Some(token),
        ..RunStyle::default()
    }
}

pub(crate) fn hanging_columns(line: &str) -> usize {
    indent(line) + TAB
}

fn indent(line: &str) -> usize {
    line.chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .fold(0, |column, c| match c {
            '\t' => (column / TAB + 1) * TAB,
            _ => column + 1,
        })
}

pub(super) fn highlight<'s>(
    language: Option<&Language>,
    source: &'s str,
    emit: &mut dyn FnMut(Piece<'s>),
) {
    match language.filter(|_| source.len() <= MAX_HIGHLIGHT) {
        Some(language) => tokenize(language, source, emit),
        None => emit(Piece::Text(Token::Text, source)),
    }
}

fn tokenize<'s>(language: &Language, source: &'s str, emit: &mut dyn FnMut(Piece<'s>)) {
    let mut lexer = Lexer {
        source,
        bytes: source.as_bytes(),
        at: 0,
        pending: 0,
        line: 0,
        emit,
    };
    match language.syntax {
        Syntax::Plain => {}
        Syntax::Code => {
            let mut keywords: Vec<_> = language.keywords.split(' ').collect();
            keywords.sort_unstable();
            lexer.code(language, &keywords);
        }
        Syntax::Markup => lexer.markup(),
        Syntax::Tex => lexer.tex(),
    }
    lexer.at = source.len();
    lexer.flush();
}

struct Lexer<'s, 'e> {
    source: &'s str,
    bytes: &'s [u8],
    at: usize,
    pending: usize,
    line: usize,
    emit: &'e mut dyn FnMut(Piece<'s>),
}

fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

fn type_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_uppercase()) && name.contains(char::is_lowercase)
}

impl<'s> Lexer<'s, '_> {
    fn flush(&mut self) {
        if self.pending < self.at {
            (self.emit)(Piece::Text(
                Token::Text,
                &self.source[self.pending..self.at],
            ));
        }
        self.pending = self.at;
    }

    fn token(&mut self, kind: Token, end: usize) {
        self.flush();
        if let Some(newline) = self.source[self.at..end].rfind('\n') {
            self.line = self.at + newline + 1;
        }
        (self.emit)(Piece::Text(kind, &self.source[self.at..end]));
        self.at = end;
        self.pending = end;
    }

    fn rest(&self) -> &'s [u8] {
        &self.bytes[self.at..]
    }

    fn previous(&self) -> Option<u8> {
        self.at.checked_sub(1).map(|i| self.bytes[i])
    }

    fn line_end(&self, from: usize) -> usize {
        self.bytes[from..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(self.bytes.len(), |n| from + n)
    }

    fn find(&self, text: &str, from: usize) -> usize {
        self.source[from..]
            .find(text)
            .map_or(self.bytes.len(), |n| from + n + text.len())
    }

    fn run(&self, from: usize, accept: impl Fn(u8) -> bool) -> usize {
        from + self.bytes[from..]
            .iter()
            .take_while(|&&b| accept(b))
            .count()
    }

    fn code(&mut self, language: &Language, keywords: &[&str]) {
        let has = |flag| language.flags & flag != 0;
        let mut heredocs = Vec::new();
        let mut closed = true;
        let mut operand = false;
        let mut declares = "";
        while let Some(&b) = self.bytes.get(self.at) {
            if b == b'\n' {
                self.at += 1;
                self.line = self.at;
                operand = false;
                for (name, indented) in std::mem::take(&mut heredocs) {
                    closed &= self.heredoc(name, indented);
                }
                continue;
            }
            if b.is_ascii_whitespace() {
                self.at += 1;
                continue;
            }
            if let Some(stop) = self.comment(language) {
                self.token(Token::Comment, stop);
                continue;
            }
            if has(SHELL) && b == b'\\' {
                self.at += 1;
                if self.bytes.get(self.at).is_some_and(u8::is_ascii_graphic) {
                    self.at += 1;
                }
                continue;
            }
            if has(HEREDOC)
                && closed
                && b == b'<'
                && let Some((name, indented, stop)) = self.heredoc_start(has(SHELL))
            {
                heredocs.push((name, indented));
                self.at = stop;
                continue;
            }
            if let Some(stop) = self.string(language, operand) {
                self.token(Token::String, stop);
                operand = true;
                continue;
            }
            if b.is_ascii_digit()
                || (b == b'.'
                    && self.bytes.get(self.at + 1).is_some_and(u8::is_ascii_digit)
                    && !self.previous().is_some_and(|p| word(p) || p == b'.'))
            {
                self.token(Token::Number, self.number(has(CSS)));
                operand = true;
                continue;
            }
            if has(CSS)
                && b == b'#'
                && operand
                && let stop = self.run(self.at + 1, word)
                && matches!(stop - self.at, 4 | 5 | 7 | 9)
                && self.bytes[self.at + 1..stop]
                    .iter()
                    .all(u8::is_ascii_hexdigit)
            {
                self.token(Token::Number, stop);
                continue;
            }
            if word(b) || language.word.as_bytes().contains(&b) {
                let stop = self.run(self.at + 1, |b| {
                    word(b) || language.word.as_bytes().contains(&b)
                });
                let before = &self.source[..self.at];
                let member = before.ends_with('.') && !before.ends_with("..")
                    || has(RAW) && before.ends_with("r#");
                let name = &self.source[self.at..stop];
                let keyword = !member && self.keyword(name, keywords, has(IGNORE_CASE));
                let listed = |list: &str| list.split(' ').any(|n| n.eq_ignore_ascii_case(name));
                if keyword && (listed(LITERALS) || has(LOOSE) && listed(SWITCHES)) {
                    self.token(Token::Number, stop);
                    declares = "";
                } else if keyword && !listed(PRIMITIVES) {
                    let near = self.at - self.line <= MAX_TITLE;
                    if near && name == "impl" {
                        self.implementation(stop);
                    }
                    let receiver = name == "self" && self.bytes.get(stop) == Some(&b'.');
                    self.token(Token::Keyword, stop);
                    if listed(DECLARATIONS) {
                        declares = name;
                    } else if !(receiver && !declares.is_empty()) {
                        declares = "";
                    }
                } else {
                    let near = self.at - self.line <= MAX_TITLE;
                    if near && !declares.is_empty() {
                        self.declaration(declares, stop, has(METHODS));
                    } else if near && has(METHODS) && !keyword && !member {
                        self.method(stop, has(OPEN));
                    }
                    let path = self.source[stop..].starts_with("::");
                    if keyword && !path
                        || !declares.is_empty()
                        || !has(IGNORE_CASE) && type_name(name)
                    {
                        self.token(Token::Name, stop);
                    } else {
                        self.at = stop;
                    }
                    declares = "";
                }
                operand = !keyword;
                continue;
            }
            if declares == "func" && b == b'(' && self.previous() == Some(b' ') {
                self.at = self.closing_parenthesis(self.at).unwrap_or(self.at + 1);
                continue;
            }
            if b != b'.' {
                declares = "";
            }
            operand = match b {
                b')' | b']' | b'}' => !has(CSS),
                b':' => has(CSS),
                b';' | b'{' => false,
                _ => operand && has(CSS),
            };
            self.at += 1;
        }
    }

    fn name(&mut self, title: String) {
        let level = indent(&self.source[self.line..self.at]).min(250) as u8 + 1;
        self.flush();
        (self.emit)(Piece::Name(Name {
            title,
            level,
            offset: 0,
        }));
    }

    fn implementation(&mut self, from: usize) {
        let lead = &self.source[self.line..self.at];
        if !lead.bytes().all(|b| word(b) || b.is_ascii_whitespace()) {
            return;
        }
        let limit = self
            .source
            .floor_char_boundary(self.bytes.len().min(from + MAX_TITLE));
        let head = &self.source[from..limit];
        let head = head.split(['{', ';']).next().unwrap_or(head);
        let head = head.split(" where").next().unwrap_or(head);
        let (mut title, mut depth) = (String::new(), 0_usize);
        for c in head.chars() {
            match c {
                '<' => depth += 1,
                '>' => depth = depth.saturating_sub(1),
                _ if depth > 0 => {}
                c if c.is_whitespace() => {
                    if !title.is_empty() && !title.ends_with(' ') {
                        title.push(' ');
                    }
                }
                c => title.push(c),
            }
        }
        title.truncate(title.trim_end().len());
        if !title.is_empty() {
            self.name(title);
        }
    }

    fn declaration(&mut self, keyword: &str, name_end: usize, strict: bool) {
        let alias = matches!(keyword, "type" | "typealias" | "newtype");
        if alias && !self.source[self.line..self.at].starts_with(|c: char| !c.is_whitespace()) {
            return;
        }
        if strict && TYPES_IN_C.split(' ').any(|k| k == keyword) {
            let next = self.run(name_end, |b| b.is_ascii_whitespace());
            let rest = &self.source[next..];
            let body = rest.starts_with(['{', ':', '<', '('])
                || ["extends", "implements", "final", "permits"]
                    .iter()
                    .any(|word| rest.starts_with(word));
            if !body {
                return;
            }
        }
        let end = self.run(name_end, |b| word(b) || matches!(b, b'.' | b':'));
        let title = self.source[self.at..end].trim_end_matches(['.', ':']);
        if title.len() <= MAX_TITLE {
            self.name(title.to_owned());
        }
    }

    fn method(&mut self, name_end: usize, bare: bool) {
        let open = name_end + usize::from(self.bytes.get(name_end) == Some(&b' '));
        if self.bytes.get(open) != Some(&b'(') {
            return;
        }
        let lead = self.source[self.line..self.at].trim_end();
        let word_before = lead
            .rsplit(|c: char| !(c.is_alphanumeric() || c == '_'))
            .next()
            .unwrap_or_default();
        let control = ["new", "return", "throw", "else", "case", "await"].contains(&word_before);
        let typed = !word_before.is_empty() || lead.ends_with(['*', '&', '>', ']', ':', '~']);
        if control
            || lead.contains(['=', '(', ','])
            || !(typed || lead.trim_start().is_empty())
            || lead.trim_start().is_empty() && !bare && self.line != self.at
        {
            return;
        }
        let Some(mut i) = self.closing_parenthesis(open) else {
            return;
        };
        let limit = self.bytes.len().min(i + MAX_SIGNATURE);
        let mut list = false;
        while i < limit {
            match self.bytes[i] {
                b'{' => break,
                b'\n' if !list => {
                    let next = self.run(i, |b| b.is_ascii_whitespace());
                    if !matches!(self.bytes.get(next), Some(b'{' | b':')) {
                        return;
                    }
                    i = next;
                    continue;
                }
                b':' => list = true,
                b';' | b'=' | b'"' | b'\'' | b'}' | b'#' => return,
                _ => {}
            }
            i += 1;
        }
        if i >= limit {
            return;
        }
        let qualified = self.source[self.line..self.at]
            .rfind(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | ':' | '~')))
            .map_or(self.line, |n| {
                self.source.ceil_char_boundary(self.line + n + 1)
            });
        let title = self.source[qualified..name_end].trim_start_matches(':');
        if title.len() <= MAX_TITLE {
            self.name(title.to_owned());
        }
    }

    fn closing_parenthesis(&self, open: usize) -> Option<usize> {
        let limit = self.bytes.len().min(open + MAX_SIGNATURE);
        let mut depth = 0;
        for (i, b) in self.bytes[open..limit].iter().enumerate() {
            match b {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(open + i + 1);
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn keyword(&self, name: &str, keywords: &[&str], ignore_case: bool) -> bool {
        if name.len() > MAX_KEYWORD {
            return false;
        }
        if !ignore_case {
            return keywords.binary_search(&name).is_ok();
        }
        let mut lower = [0; MAX_KEYWORD];
        let lower = &mut lower[..name.len()];
        lower.copy_from_slice(name.as_bytes());
        lower.make_ascii_lowercase();
        keywords
            .binary_search_by(|k| k.as_bytes().cmp(lower))
            .is_ok()
    }

    fn comment(&self, language: &Language) -> Option<usize> {
        let rest = self.rest();
        for &(open, close) in language.block {
            if !rest.starts_with(open.as_bytes()) {
                continue;
            }
            let from = self.at + open.len();
            if language.flags & NESTED == 0 {
                return Some(self.find(close, from));
            }
            let (open, close) = (open.as_bytes(), close.as_bytes());
            let (mut depth, mut i) = (1, from);
            while i < self.bytes.len() {
                if self.bytes[i..].starts_with(close) {
                    i += close.len();
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                } else if self.bytes[i..].starts_with(open) {
                    i += open.len();
                    depth += 1;
                } else {
                    i += 1;
                }
            }
            return Some(i);
        }
        let starts = language.line.split(' ').any(|open| {
            !open.is_empty()
                && rest
                    .get(..open.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(open.as_bytes()))
                && !(open.ends_with(|c: char| c.is_ascii_alphabetic())
                    && rest.get(open.len()).copied().is_some_and(word))
        });
        let allowed = match self.previous() {
            Some(b) if language.flags & SPACED != 0 => b.is_ascii_whitespace(),
            Some(b':') => language.flags & CSS == 0,
            _ => true,
        };
        (starts && allowed).then(|| self.line_end(self.at))
    }

    fn string(&self, language: &Language, operand: bool) -> Option<usize> {
        let has = |flag| language.flags & flag != 0;
        let b = self.bytes[self.at];
        if has(RAW)
            && let Some(stop) = self.raw_string()
        {
            return Some(stop);
        }
        if has(CHARS) && b == b'\'' {
            return self.character();
        }
        if has(REGEX) && b == b'/' && !operand {
            return self.regex();
        }
        if has(LOOSE) && self.previous().is_some_and(word) {
            return None;
        }
        let &(open, close, escape, flags) = language
            .strings
            .iter()
            .find(|(open, ..)| self.rest().starts_with(open.as_bytes()))?;
        let mut i = self.at + open.len();
        while i < self.bytes.len() {
            let b = self.bytes[i];
            if b == b'\n' && flags & MULTILINE == 0 {
                return (i - self.at > MAX_UNCLOSED).then_some(i);
            }
            if b == escape && b != 0 {
                i += 2;
                continue;
            }
            if self.bytes[i..].starts_with(close.as_bytes()) {
                return Some(i + close.len());
            }
            i += 1;
        }
        Some(self.bytes.len())
    }

    fn character(&self) -> Option<usize> {
        let inside = self.source.get(self.at + 1..)?;
        let first = inside.chars().next()?;
        if first == '\\' {
            let line = &inside.as_bytes()[..inside.len().min(16)];
            let close = line.iter().skip(2).position(|&b| b == b'\'')?;
            let stop = self.at + close + 4;
            return (!self.bytes[self.at..stop].contains(&b'\n')).then_some(stop);
        }
        let close = self.at + 1 + first.len_utf8();
        (first != '\'' && self.bytes.get(close) == Some(&b'\'')).then_some(close + 1)
    }

    fn raw_string(&self) -> Option<usize> {
        if self.previous().is_some_and(word) {
            return None;
        }
        let rest = self.rest();
        let prefix = self.run(self.at, |b| b.is_ascii_alphabetic()) - self.at;
        if prefix > 3 {
            return None;
        }
        let name = &rest[..prefix];
        let hashes = self.run(self.at + prefix, |b| b == b'#') - self.at - prefix;
        let quote = prefix + hashes;
        if rest.get(quote) != Some(&b'"') {
            return None;
        }
        if name.ends_with(b"R") && hashes == 0 {
            let open = self.run(self.at + quote + 1, |b| {
                !matches!(b, b'(' | b')' | b'\\' | b'"') && !b.is_ascii_whitespace()
            });
            let delimiter = &self.source[self.at + quote + 1..open];
            return (self.bytes.get(open) == Some(&b'(') && delimiter.len() <= 16)
                .then(|| self.find(&format!("){delimiter}\""), open));
        }
        let raw = name.ends_with(b"r") || (name.is_empty() && hashes > 0);
        (raw && hashes <= 255)
            .then(|| self.find(&format!("\"{}", "#".repeat(hashes)), self.at + quote + 1))
    }

    fn regex(&self) -> Option<usize> {
        let mut set = false;
        let mut i = self.at + 1;
        if matches!(self.bytes.get(i), None | Some(b' ' | b'=' | b'/' | b'*')) {
            return None;
        }
        let limit = self.bytes.len().min(i + MAX_REGEX);
        while i < limit {
            match self.bytes[i] {
                b'\n' => return None,
                b'\\' => i += 1,
                b'[' => set = true,
                b']' => set = false,
                b'/' if !set => return Some(self.run(i + 1, |b| b.is_ascii_alphabetic())),
                _ => {}
            }
            i += 1;
        }
        None
    }

    fn number(&self, percent: bool) -> usize {
        let hex =
            self.bytes[self.at] == b'0' && matches!(self.bytes.get(self.at + 1), Some(b'x' | b'X'));
        let mut i = self.at + 1;
        while let Some(&b) = self.bytes.get(i) {
            let next = self.bytes.get(i + 1).copied();
            let more = b.is_ascii_alphanumeric()
                || b == b'_'
                || (b == b'.' && next.is_some_and(|n| n.is_ascii_digit()))
                || (b == b'%' && percent && !next.is_some_and(word))
                || (b == b'\''
                    && self.bytes[i - 1].is_ascii_hexdigit()
                    && next.is_some_and(|n| n.is_ascii_hexdigit())
                    && self.bytes.get(i + 2) != Some(&b'\''))
                || (matches!(b, b'+' | b'-')
                    && !hex
                    && matches!(self.bytes[i - 1], b'e' | b'E')
                    && next.is_some_and(|n| n.is_ascii_digit()));
            if !more {
                break;
            }
            i += 1;
        }
        i
    }

    fn heredoc_start(&self, shell: bool) -> Option<(&'s str, bool, usize)> {
        let rest = self.rest();
        if !rest.starts_with(b"<<") || rest.get(2) == Some(&b'<') || self.previous() == Some(b'<') {
            return None;
        }
        let mut i = self.at + 2;
        let indented = matches!(self.bytes.get(i), Some(b'-' | b'~'));
        i += usize::from(indented);
        if shell {
            i = self.run(i, |b| b == b' ');
        }
        let quote = self
            .bytes
            .get(i)
            .copied()
            .filter(|b| matches!(b, b'\'' | b'"' | b'\\'));
        i += usize::from(quote.is_some());
        let stop = self.run(i, word);
        let name = &self.source[i..stop];
        let plausible = name.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && (shell || quote.is_some() || name.starts_with(|c: char| c.is_ascii_uppercase()));
        let closed = quote.is_none_or(|q| q == b'\\' || self.bytes.get(stop) == Some(&q));
        (plausible && closed).then(|| {
            let quoted = quote.is_some_and(|q| q != b'\\');
            (name, indented, stop + usize::from(quoted))
        })
    }

    fn heredoc(&mut self, name: &str, indented: bool) -> bool {
        let mut i = self.at;
        while i < self.bytes.len() {
            let stop = self.line_end(i);
            let line = &self.source[i..stop];
            if (if indented { line.trim_start() } else { line }) == name {
                if i > self.at {
                    self.token(Token::String, i);
                }
                self.at = stop;
                return true;
            }
            i = stop + 1;
        }
        false
    }

    fn markup(&mut self) {
        while let Some(next) = self.rest().iter().position(|&b| b == b'<') {
            self.at += next;
            let rest = self.rest();
            if rest.starts_with(b"<!--") {
                self.token(Token::Comment, self.find("-->", self.at + 4));
                continue;
            }
            if rest.starts_with(b"<![CDATA[") {
                self.at = self.find("]]>", self.at);
                continue;
            }
            let name = self.run(self.at + 1, |b| matches!(b, b'/' | b'?' | b'!'));
            if !self.bytes.get(name).is_some_and(u8::is_ascii_alphabetic) {
                self.at += 1;
                continue;
            }
            self.at = name;
            let stop = self.run(name, |b| word(b) || matches!(b, b'-' | b':' | b'.'));
            let element = &self.source[name..stop];
            let opening = self.bytes[name - 1] == b'<';
            self.token(Token::Keyword, stop);
            while let Some(&b) = self.bytes.get(self.at) {
                match b {
                    b'>' | b'<' => break,
                    b'"' | b'\'' => {
                        let close = if b == b'"' { "\"" } else { "'" };
                        self.token(Token::String, self.find(close, self.at + 1));
                    }
                    _ => self.at += 1,
                }
            }
            let inner = [("script", "js"), ("style", "css")]
                .into_iter()
                .find(|(tag, _)| opening && element.eq_ignore_ascii_case(tag));
            if let Some((tag, language)) = inner
                && self.previous() != Some(b'/')
                && let Some(language) = for_fence(language)
            {
                let end = self.closing_tag(tag);
                let source = &self.source[self.at..end];
                self.flush();
                tokenize(language, source, self.emit);
                self.at = end;
                self.pending = end;
            }
        }
    }

    fn closing_tag(&self, tag: &str) -> usize {
        let mut from = self.at;
        while let Some(n) = self.source[from..].find("</") {
            from += n;
            if self.bytes[from + 2..]
                .get(..tag.len())
                .is_some_and(|name| name.eq_ignore_ascii_case(tag.as_bytes()))
            {
                return from;
            }
            from += 2;
        }
        self.bytes.len()
    }

    fn tex(&mut self) {
        while let Some(&b) = self.bytes.get(self.at) {
            match b {
                b'%' => self.token(Token::Comment, self.line_end(self.at)),
                b'\\' => {
                    let stop = self.run(self.at + 1, |b| b.is_ascii_alphabetic() || b == b'@');
                    if stop > self.at + 1 {
                        self.token(Token::Keyword, stop);
                    } else {
                        self.at += 1;
                        self.at +=
                            usize::from(self.bytes.get(self.at).is_some_and(u8::is_ascii_graphic));
                    }
                }
                _ => self.at += 1,
            }
        }
    }
}

#[cfg(test)]
mod tests;
