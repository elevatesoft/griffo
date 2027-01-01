use std::{borrow::Cow, cell::Cell, collections::HashMap};

use super::super::Alignment;

const MAX_RULES: usize = 8192;
const MAX_COMPOUNDS: usize = 8;
const MAX_CLASSES: usize = 32;
pub(super) const MAX_STEPS: u64 = 40_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Display {
    None,
    Inline,
    Block,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Declarations {
    pub display: Option<Display>,
    pub invisible: Option<bool>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub small_caps: Option<bool>,
    pub all_caps: Option<bool>,
    pub pre: Option<bool>,
    pub script: Option<i8>,
    pub align: Option<Alignment>,
    pub list: Option<&'static str>,
}

impl Declarations {
    pub(super) fn set(&mut self, next: Self) {
        self.display = next.display.or(self.display);
        self.invisible = next.invisible.or(self.invisible);
        self.bold = next.bold.or(self.bold);
        self.italic = next.italic.or(self.italic);
        self.underline = next.underline.or(self.underline);
        self.strike = next.strike.or(self.strike);
        self.small_caps = next.small_caps.or(self.small_caps);
        self.all_caps = next.all_caps.or(self.all_caps);
        self.pre = next.pre.or(self.pre);
        self.script = next.script.or(self.script);
        self.align = next.align.or(self.align);
        self.list = next.list.or(self.list);
    }

    fn declare(&mut self, name: &str, value: &str) {
        let first = value.split_ascii_whitespace().next().unwrap_or("");
        let has = |word| value.split_ascii_whitespace().any(|part| part == word);
        match name {
            "display" => {
                self.display = match first {
                    "none" => Some(Display::None),
                    "inline" | "inline-block" | "inline-flex" | "inline-grid" | "contents" => {
                        Some(Display::Inline)
                    }
                    "block" | "flex" | "grid" | "flow-root" | "list-item" => Some(Display::Block),
                    _ => self.display,
                }
            }
            "visibility" => {
                self.invisible = match first {
                    "hidden" | "collapse" => Some(true),
                    "visible" => Some(false),
                    _ => self.invisible,
                }
            }
            "font-weight" => {
                self.bold = match first {
                    "bold" | "bolder" => Some(true),
                    "normal" | "lighter" => Some(false),
                    number => number.parse::<f32>().ok().map(|n| n >= 600.0).or(self.bold),
                }
            }
            "font-style" => {
                self.italic = match first {
                    "italic" | "oblique" => Some(true),
                    "normal" => Some(false),
                    _ => self.italic,
                }
            }
            "font-variant" | "font-variant-caps" => {
                self.small_caps = match first {
                    "small-caps" | "all-small-caps" => Some(true),
                    "normal" | "none" => Some(false),
                    _ => self.small_caps,
                }
            }
            "font" => {
                let head = value.split(['"', '\'', ',']).next().unwrap_or("");
                let any =
                    |words: &[&str]| head.split_ascii_whitespace().any(|w| words.contains(&w));
                self.bold = Some(any(&["bold", "bolder", "600", "700", "800", "900"]));
                self.italic = Some(any(&["italic", "oblique"]));
                self.small_caps = Some(any(&["small-caps"]));
            }
            "text-decoration" | "text-decoration-line" => {
                self.underline = Some(has("underline"));
                self.strike = Some(has("line-through"));
            }
            "text-transform" => {
                self.all_caps = match first {
                    "uppercase" => Some(true),
                    "none" | "lowercase" | "capitalize" => Some(false),
                    _ => self.all_caps,
                }
            }
            "text-align" => self.align = alignment(first).or(self.align),
            "vertical-align" => {
                self.script = match first {
                    "super" | "text-top" => Some(1),
                    "sub" | "text-bottom" => Some(-1),
                    "baseline" => Some(0),
                    _ => self.script,
                }
            }
            "white-space" => {
                self.pre = match first {
                    "pre" | "pre-wrap" | "break-spaces" | "pre-line" => Some(true),
                    "normal" | "nowrap" => Some(false),
                    _ => self.pre,
                }
            }
            "list-style" | "list-style-type" => {
                self.list = value
                    .split_ascii_whitespace()
                    .find_map(list_kind)
                    .or(self.list);
            }
            _ => {}
        }
    }
}

pub(super) fn alignment(value: &str) -> Option<Alignment> {
    Some(match value {
        "left" | "start" | "-webkit-auto" => Alignment::Left,
        "center" | "-webkit-center" | "middle" => Alignment::Center,
        "right" | "end" => Alignment::Right,
        "justify" => Alignment::Justified,
        _ => return None,
    })
}

fn list_kind(value: &str) -> Option<&'static str> {
    Some(match value {
        "none" => "none",
        "disc" | "circle" | "square" => "bullet",
        "decimal" => "decimal",
        "decimal-leading-zero" => "decimalZero",
        "lower-alpha" | "lower-latin" => "lowerLetter",
        "upper-alpha" | "upper-latin" => "upperLetter",
        "lower-roman" => "lowerRoman",
        "upper-roman" => "upperRoman",
        _ => return None,
    })
}

pub(super) fn inline(source: &str) -> Declarations {
    let (mut normal, important) = declarations(source);
    normal.set(important);
    normal
}

fn declarations(source: &str) -> (Declarations, Declarations) {
    let (mut normal, mut important) = Default::default();
    for (name, value) in source.split(';').filter_map(|part| part.split_once(':')) {
        let (name, value) = (name.trim(), value.trim());
        if name.len() > 32 || value.len() > 1024 {
            continue;
        }
        let value = value.to_ascii_lowercase();
        let (target, value) = match value.split_once('!') {
            Some((value, flag)) if flag.trim() == "important" => (&mut important, value),
            Some(_) => continue,
            None => (&mut normal, value.as_str()),
        };
        Declarations::declare(target, &name.to_ascii_lowercase(), value);
    }
    (normal, important)
}

#[derive(Default)]
struct Compound {
    tag: Option<Box<str>>,
    id: Option<Box<str>>,
    classes: Vec<Box<str>>,
}

struct Rule {
    compounds: Vec<(Compound, bool)>,
    specificity: (u8, u8, u8),
    normal: Declarations,
    important: Declarations,
}

#[derive(Default)]
pub(crate) struct Sheet {
    rules: Vec<Rule>,
    index: HashMap<Box<str>, Vec<u32>>,
}

pub(super) struct Element<'a> {
    pub tag: Cow<'a, str>,
    pub id: Option<Cow<'a, str>>,
    pub class: Option<Cow<'a, str>>,
}

impl Element<'_> {
    fn classes(&self) -> impl Iterator<Item = &str> {
        self.class
            .as_deref()
            .unwrap_or("")
            .split_ascii_whitespace()
            .take(MAX_CLASSES)
    }
}

impl Compound {
    fn parse(source: &str) -> Option<Self> {
        let split = source.find(['.', '#']).unwrap_or(source.len());
        let (tag, mut rest) = source.split_at(split);
        let mut compound = Self::default();
        if !tag.is_empty() && tag != "*" {
            compound.tag = Some(name(tag)?.to_ascii_lowercase().into());
        }
        while let Some(kind) = rest.chars().next() {
            let part = &rest[1..];
            let end = part.find(['.', '#']).unwrap_or(part.len());
            let value = name(&part[..end])?.into();
            if kind == '#' {
                compound.id = Some(value);
            } else if compound.classes.len() < MAX_COMPOUNDS {
                compound.classes.push(value);
            } else {
                return None;
            }
            rest = &part[end..];
        }
        Some(compound)
    }

    fn key(&self) -> Box<str> {
        match (&self.id, self.classes.first(), &self.tag) {
            (Some(id), _, _) => format!("#{id}").into(),
            (_, Some(class), _) => format!(".{class}").into(),
            (_, _, Some(tag)) => tag.clone(),
            _ => "*".into(),
        }
    }

    fn matches(&self, element: &Element<'_>) -> bool {
        self.tag.as_deref().is_none_or(|tag| tag == element.tag)
            && self
                .id
                .as_deref()
                .is_none_or(|id| element.id.as_deref() == Some(id))
            && self
                .classes
                .iter()
                .all(|class| element.classes().any(|c| c == &**class))
    }
}

fn name(source: &str) -> Option<&str> {
    (!source.is_empty()
        && source.len() <= 128
        && source
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_') || !c.is_ascii()))
    .then_some(source)
}

impl Sheet {
    pub(in crate::document::flow) fn parse(source: &str) -> Self {
        let mut sheet = Self::default();
        let mut clean = String::with_capacity(source.len());
        let mut rest = source;
        while let Some((before, comment)) = rest.split_once("/*") {
            clean.push_str(before);
            clean.push(' ');
            rest = comment.split_once("*/").map_or("", |(_, after)| after);
        }
        clean.push_str(rest);
        sheet.read(&clean, 0);
        sheet
    }

    fn read(&mut self, mut rest: &str, depth: usize) {
        while let Some(open) = rest.find(['{', ';']) {
            let prelude = rest[..open].trim();
            if rest.as_bytes()[open] == b';' {
                rest = &rest[open + 1..];
                continue;
            }
            let body = &rest[open + 1..];
            let close = block_end(body);
            let inside = &body[..close];
            rest = body.get(close + 1..).unwrap_or("");
            if let Some(query) = prelude.strip_prefix('@') {
                if depth < 4 && applies(query) {
                    self.read(inside, depth + 1);
                }
                continue;
            }
            let (normal, important) = declarations(inside);
            if normal == Declarations::default() && important == Declarations::default() {
                continue;
            }
            for selector in prelude.split(',') {
                if self.rules.len() >= MAX_RULES {
                    return;
                }
                if let Some(rule) = selector_parts(selector) {
                    let (key, specificity) = (rule[0].0.key(), specificity(&rule));
                    self.index
                        .entry(key)
                        .or_default()
                        .push(self.rules.len() as u32);
                    self.rules.push(Rule {
                        compounds: rule,
                        specificity,
                        normal,
                        important,
                    });
                }
            }
        }
    }
}

fn block_end(source: &str) -> usize {
    let bytes = source.as_bytes();
    let (mut at, mut depth) = (0, 0usize);
    while let Some(&b) = bytes.get(at) {
        match b {
            b'{' => depth += 1,
            b'}' if depth == 0 => return at,
            b'}' => depth -= 1,
            b'"' | b'\'' => {
                let line = bytes[at + 1..]
                    .iter()
                    .position(|&c| c == b || c == b'\n')
                    .unwrap_or(bytes.len());
                at += line + 1;
            }
            _ => {}
        }
        at += 1;
    }
    source.len()
}

fn applies(query: &str) -> bool {
    let mut words = query.split_ascii_whitespace();
    match words.next() {
        Some("media") => query["media".len()..]
            .split(',')
            .any(|part| matches!(part.trim(), "screen" | "all" | "only screen" | "")),
        Some("layer") => true,
        _ => false,
    }
}

fn selector_parts(source: &str) -> Option<Vec<(Compound, bool)>> {
    let source = source.trim();
    if source.is_empty() || source.contains(['[', ':', '+', '~', '(', '\\', '|']) {
        return None;
    }
    let spaced;
    let source = if source.contains('>') {
        spaced = source.replace('>', " > ");
        &spaced
    } else {
        source
    };
    let mut parts = Vec::new();
    let mut child = false;
    for part in source.split_ascii_whitespace() {
        if part == ">" {
            if child || parts.is_empty() {
                return None;
            }
            child = true;
            continue;
        }
        if parts.len() == MAX_COMPOUNDS {
            return None;
        }
        parts.push((Compound::parse(part)?, std::mem::take(&mut child)));
    }
    parts.reverse();
    (!child && !parts.is_empty()).then_some(parts)
}

fn specificity(rule: &[(Compound, bool)]) -> (u8, u8, u8) {
    rule.iter().fold((0, 0, 0), |(ids, classes, tags), (c, _)| {
        (
            ids + u8::from(c.id.is_some()),
            classes + c.classes.len() as u8,
            tags + u8::from(c.tag.is_some()),
        )
    })
}

impl Rule {
    fn matches<'e>(
        &self,
        element: &Element<'_>,
        ancestors: impl DoubleEndedIterator<Item = &'e Element<'e>>,
        steps: &Cell<u64>,
    ) -> bool {
        let Some(((last, mut child), mut rest)) =
            self.compounds.split_first().map(|(c, r)| ((&c.0, c.1), r))
        else {
            return false;
        };
        if !last.matches(element) {
            return false;
        }
        let mut ancestors = ancestors.rev();
        while let Some(((next, next_child), tail)) =
            rest.split_first().map(|(c, r)| ((&c.0, c.1), r))
        {
            loop {
                let Some(ancestor) = ancestors.next() else {
                    return false;
                };
                steps.set(steps.get() + 1);
                if next.matches(ancestor) {
                    break;
                }
                if child {
                    return false;
                }
            }
            child = next_child;
            rest = tail;
        }
        true
    }
}

pub(super) fn cascade<'e, A>(
    sheets: &[std::sync::Arc<Sheet>],
    element: &Element<'_>,
    ancestors: impl Fn() -> A,
    steps: &Cell<u64>,
) -> (Declarations, Declarations)
where
    A: DoubleEndedIterator<Item = &'e Element<'e>>,
{
    let mut found = Vec::new();
    for (order, sheet) in sheets.iter().enumerate() {
        let mut look = |key: &str| {
            for &i in sheet.index.get(key).into_iter().flatten() {
                if steps.get() > MAX_STEPS {
                    return;
                }
                steps.set(steps.get() + 1);
                let rule = &sheet.rules[i as usize];
                if rule.matches(element, ancestors(), steps) {
                    found.push((rule.specificity, order, i, rule));
                }
            }
        };
        look("*");
        look(&element.tag);
        if let Some(id) = &element.id {
            look(&format!("#{id}"));
        }
        for class in element.classes() {
            look(&format!(".{class}"));
        }
    }
    found.sort_by_key(|&(specificity, order, i, _)| (specificity, order, i));
    let (mut normal, mut important) = <(Declarations, Declarations)>::default();
    for (_, _, _, rule) in found {
        normal.set(rule.normal);
        important.set(rule.important);
    }
    (normal, important)
}
