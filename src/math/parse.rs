use std::{collections::HashMap, rc::Rc, sync::OnceLock};

use super::{
    font::font,
    symbols::{self, Class},
};

const MAX_DEPTH: usize = 64;
const MAX_EXPANSIONS: usize = 1000;
const MAX_TOKENS: usize = 4096;
const MAX_DOCUMENT_TOKENS: usize = 256 * 1024;
const MAX_SOURCE: usize = 32 * 1024;
const MAX_OPTION: usize = 2048;
const MAX_ROWS: usize = 128;
const MAX_COLUMNS: usize = 32;
const MAX_LENGTH: f64 = 100.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Style {
    Display,
    Text,
    Script,
    Tiny,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Limits {
    Display,
    Always,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Change {
    Color(u32),
    Size(f64),
    Style(Style),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Frame {
    Box,
    Cancel,
    BackCancel,
    Cross,
    Strike,
    Angle,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Node {
    Glyph(char, Class),
    Space(f64),
    Group(Class, List),
    Change(Change, List),
    Big(char, Limits),
    Operator(List, Limits),
    Scripts {
        base: List,
        primes: usize,
        above: List,
        below: List,
    },
    Fraction {
        above: List,
        below: List,
        bar: Option<f64>,
        fences: [Option<char>; 2],
        style: Option<Style>,
    },
    Root(List, List),
    Fence {
        fences: Vec<Option<char>>,
        parts: Vec<List>,
    },
    Delimiter(Option<char>, f64, Class),
    Accent {
        mark: char,
        wide: bool,
        body: List,
    },
    Line {
        under: bool,
        body: List,
    },
    Stretch {
        mark: char,
        under: bool,
        body: List,
    },
    Arrow {
        arrow: char,
        above: List,
        below: List,
    },
    Stack {
        base: List,
        above: List,
        below: List,
    },
    Grid(Grid),
    Frame {
        frame: Frame,
        border: Option<u32>,
        fill: Option<u32>,
        body: List,
    },
    Phantom {
        body: List,
        shown: bool,
        width: bool,
        ascent: bool,
        descent: bool,
    },
    VCenter(List),
    Raise(f64, List),
    Lap(f64, List),
    Rule {
        width: f64,
        height: f64,
        raise: f64,
    },
    Negated(List),
    Choice([List; 4]),
}

pub(super) type List = Vec<Node>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Grid {
    pub rows: Vec<Row>,
    pub last_lines: Vec<bool>,
    pub columns: Vec<Align>,
    pub bars: Vec<(usize, bool)>,
    pub gaps: Vec<f64>,
    pub style: Option<Style>,
    pub leading: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Row {
    pub cells: Vec<List>,
    pub lines: Vec<bool>,
    pub gap: f64,
    pub tag: Option<List>,
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Char(char),
    Command(Rc<str>),
}

#[derive(Debug)]
struct Macro {
    arguments: usize,
    default: Option<Vec<Token>>,
    body: Vec<Token>,
}

type Definitions = HashMap<Rc<str>, Rc<Macro>>;

pub(crate) struct Macros {
    definitions: Definitions,
    equation: usize,
    tokens: usize,
}

impl Default for Macros {
    fn default() -> Self {
        let definitions = symbols::MACROS
            .iter()
            .filter_map(|line| {
                let mut parts = line.splitn(3, ' ');
                let (name, count, body) = (parts.next()?, parts.next()?, parts.next()?);
                let body = Macro {
                    arguments: count.parse().ok()?,
                    default: None,
                    body: tokens(body),
                };
                Some((name.into(), Rc::new(body)))
            })
            .collect();
        Self {
            definitions,
            equation: 0,
            tokens: 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Face {
    Normal,
    Roman,
    Bold,
    Italic,
    BoldItalic,
    Double,
    Script,
    Fraktur,
    Sans,
    Mono,
}

impl Face {
    fn command(name: &str) -> Option<Self> {
        Some(match name {
            "mathnormal" => Self::Normal,
            "mathrm" | "rm" | "textrm" | "textnormal" | "textup" | "textmd" | "text" => Self::Roman,
            "mathbf" | "bf" | "bold" | "textbf" => Self::Bold,
            "mathit" | "it" | "textit" | "emph" => Self::Italic,
            "boldsymbol" | "bm" | "pmb" => Self::BoldItalic,
            "mathbb" | "Bbb" => Self::Double,
            "mathcal" | "mathscr" | "cal" => Self::Script,
            "mathfrak" | "frak" => Self::Fraktur,
            "mathsf" | "sf" | "textsf" | "mathsfit" => Self::Sans,
            "mathtt" | "tt" | "texttt" => Self::Mono,
            _ => return None,
        })
    }

    fn letter(self, c: char) -> char {
        let (upper, lower, digit, greek) = match self {
            Self::Normal => (0x1d434, 0x1d44e, 0, 0x1d6e2),
            Self::Roman => return c,
            Self::Bold => (0x1d400, 0x1d41a, 0x1d7ce, 0x1d6a8),
            Self::Italic => (0x1d434, 0x1d44e, 0, 0x1d6e2),
            Self::BoldItalic => (0x1d468, 0x1d482, 0x1d7ce, 0x1d71c),
            Self::Double => (0x1d538, 0x1d552, 0x1d7d8, 0),
            Self::Script => (0x1d49c, 0x1d4b6, 0, 0),
            Self::Fraktur => (0x1d504, 0x1d51e, 0, 0),
            Self::Sans => (0x1d5a0, 0x1d5ba, 0x1d7e2, 0),
            Self::Mono => (0x1d670, 0x1d68a, 0x1d7f6, 0),
        };
        let special = match (self, c) {
            (Self::Normal | Self::Italic, 'h') => Some('ℎ'),
            (Self::Double, _) => swap(c, "CℂHℍNℕPℙQℚRℝZℤ"),
            (Self::Script, _) => swap(c, "BℬEℰFℱHℋIℐLℒMℳRℛeℯgℊoℴ"),
            (Self::Fraktur, _) => swap(c, "CℭHℌIℑRℜZℨ"),
            _ => None,
        };
        if special.is_some() {
            return special.unwrap_or(c);
        }
        let from = |base: u32, offset: u32| {
            (base != 0)
                .then(|| char::from_u32(base + offset))
                .flatten()
                .unwrap_or(c)
        };
        let code = u32::from(c);
        match c {
            'A'..='Z' => from(upper, code - 0x41),
            'a'..='z' => from(lower, code - 0x61),
            '0'..='9' => from(digit, code - 0x30),
            'Α'..='Ω' if self != Self::Normal => from(greek, code - 0x391),
            'α'..='ω' => from(greek, code - 0x3b1 + 26),
            '∇' if self != Self::Normal => from(greek, 25),
            _ => match "∂ϵϑϰϕϱϖ".chars().position(|v| v == c) {
                Some(at) => from(greek, 51 + at as u32),
                None => c,
            },
        }
    }
}

fn swap(c: char, pairs: &str) -> Option<char> {
    let mut pairs = pairs.chars().filter(|c| !c.is_whitespace());
    while let (Some(from), Some(to)) = (pairs.next(), pairs.next()) {
        if from == c {
            return Some(to);
        }
    }
    None
}

fn unicode_script(c: char) -> Option<(bool, char)> {
    if c.is_ascii() {
        return None;
    }
    const SUPER: &str = "⁰0 ¹1 ²2 ³3 ⁴4 ⁵5 ⁶6 ⁷7 ⁸8 ⁹9 ⁺+ ⁻- ⁼= ⁽( ⁾) \
        ᵃa ᵇb ᶜc ᵈd ᵉe ᵍg ʰh ⁱi ʲj ᵏk ˡl ᵐm ⁿn ᵒo ᵖp ʳr ˢs ᵗt ᵘu ᵛv ʷw ˣx ʸy ᶻz \
        ᵝβ ᵞγ ᵟδ ᶿθ ᵠϕ ᵡχ";
    const SUB: &str = "₀0 ₁1 ₂2 ₃3 ₄4 ₅5 ₆6 ₇7 ₈8 ₉9 ₊+ ₋- ₌= ₍( ₎) \
        ₐa ₑe ₕh ᵢi ⱼj ₖk ₗl ₘm ₙn ₒo ₚp ᵣr ₛs ₜt ᵤu ᵥv ₓx ᵦβ ᵧγ ᵨρ ᵩϕ ᵪχ";
    swap(c, SUPER)
        .map(|plain| (true, plain))
        .or_else(|| swap(c, SUB).map(|plain| (false, plain)))
}

enum Known {
    Symbol(char, Class),
    Big(char, Limits),
    Accent(char),
}

fn known(name: &str) -> Option<&'static Known> {
    static KNOWN: OnceLock<HashMap<&str, Known>> = OnceLock::new();
    KNOWN
        .get_or_init(|| {
            let mut all = HashMap::new();
            let mut add = |table: &'static str, make: &dyn Fn(char) -> Known| {
                for entry in table.split(' ') {
                    if let Some(c) = entry.chars().next_back() {
                        all.insert(&entry[..entry.len() - c.len_utf8()], make(c));
                    }
                }
            };
            for (table, class) in classes() {
                add(table, &|c| Known::Symbol(c, class));
            }
            add(symbols::BIG, &|c| Known::Big(c, Limits::Display));
            add(symbols::INTEGRAL, &|c| Known::Big(c, Limits::Never));
            add(symbols::ACCENTS, &Known::Accent);
            all
        })
        .get(name)
}

fn classes() -> [(&'static str, Class); 7] {
    [
        (symbols::ORD, Class::Ord),
        (symbols::BIN, Class::Bin),
        (symbols::REL, Class::Rel),
        (symbols::OPEN, Class::Open),
        (symbols::CLOSE, Class::Close),
        (symbols::PUNCT, Class::Punct),
        (symbols::INNER, Class::Inner),
    ]
}

fn typed(c: char) -> Option<Known> {
    static TYPED: OnceLock<HashMap<char, Class>> = OnceLock::new();
    let class = match c {
        '(' | '[' => Class::Open,
        ')' | ']' | '!' | '?' => Class::Close,
        '+' => Class::Bin,
        '-' => return Some(Known::Symbol('−', Class::Bin)),
        '*' => return Some(Known::Symbol('∗', Class::Bin)),
        ':' => return Some(Known::Symbol('∶', Class::Rel)),
        '=' | '<' | '>' => Class::Rel,
        ',' | ';' => Class::Punct,
        '"' | '#' | '%' | '&' | '$' | '\\' | '^' | '_' | '{' | '}' | '~' => return None,
        '!'..='~' => Class::Ord,
        _ => {
            let ends = |table: &str| table.split(' ').any(|entry| entry.ends_with(c));
            if ends(symbols::BIG) {
                return Some(Known::Big(c, Limits::Display));
            }
            if ends(symbols::INTEGRAL) {
                return Some(Known::Big(c, Limits::Never));
            }
            *TYPED
                .get_or_init(|| {
                    let mut all = HashMap::new();
                    for (table, class) in classes() {
                        for c in table
                            .split(' ')
                            .filter_map(|entry| entry.chars().next_back())
                        {
                            all.entry(c).or_insert(class);
                        }
                    }
                    all
                })
                .get(&c)
                .unwrap_or(&Class::Ord)
        }
    };
    Some(Known::Symbol(c, class))
}

fn tokens(source: &str) -> Vec<Token> {
    let mut all = Vec::new();
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '%' => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '\\' => {
                let mut name = String::new();
                while let Some(c) = chars.next_if(|c| c.is_ascii_alphabetic()) {
                    name.push(c);
                }
                if name.is_empty() {
                    name.extend(
                        chars
                            .next()
                            .map(|c| if c.is_whitespace() { ' ' } else { c }),
                    );
                } else {
                    while chars.next_if(|c| c.is_whitespace()).is_some() {}
                }
                all.push(Token::Command(name.into()));
            }
            c if c.is_whitespace() => {
                if all.last() != Some(&Token::Char(' ')) {
                    all.push(Token::Char(' '));
                }
            }
            c => all.push(Token::Char(c)),
        }
    }
    all
}

pub(super) struct Parsed {
    pub nodes: List,
    pub tag: Option<List>,
}

pub(super) fn parse(source: &str, macros: &mut Macros) -> Option<Parsed> {
    if source.len() > MAX_SOURCE {
        return None;
    }
    let mut input = tokens(source);
    if input.len() > MAX_TOKENS {
        return None;
    }
    let equation = macros.equation;
    let pushed = input.len();
    input.reverse();
    let mut parser = Parser {
        input,
        macros,
        undo: Vec::new(),
        expansions: 0,
        pushed,
        depth: 0,
        lists: 0,
        face: Face::Normal,
        tag: None,
        plain: false,
    };
    let nodes = parser.rows();
    parser.macros.tokens += parser.pushed;
    if nodes.is_none() || parser.macros.tokens > MAX_DOCUMENT_TOKENS {
        parser.restore(0);
        parser.macros.equation = equation;
        return None;
    }
    Some(Parsed {
        nodes: nodes?,
        tag: parser.tag.take(),
    })
}

struct Parser<'a> {
    input: Vec<Token>,
    macros: &'a mut Macros,
    undo: Vec<(Rc<str>, Option<Rc<Macro>>)>,
    expansions: usize,
    pushed: usize,
    depth: usize,
    lists: usize,
    face: Face,
    tag: Option<List>,
    plain: bool,
}

impl Parser<'_> {
    fn rows(&mut self) -> Option<List> {
        let mut rows = Vec::new();
        loop {
            let nodes = self.list()?;
            let Some(token) = self.input.pop() else {
                if rows.is_empty() {
                    return Some(nodes);
                }
                if !nodes.is_empty() {
                    rows.push(nodes);
                }
                break;
            };
            if !matches!(&token, Token::Command(name) if matches!(&**name, "\\" | "newline")) {
                return None;
            }
            rows.push(nodes);
            if rows.len() >= MAX_ROWS {
                return self.fail();
            }
        }
        let rows = rows.into_iter().map(|nodes| Row {
            cells: vec![nodes],
            ..Row::default()
        });
        Some(vec![Node::Grid(Grid {
            rows: rows.collect(),
            columns: vec![Align::Center],
            leading: 1.64,
            ..Grid::default()
        })])
    }

    fn restore(&mut self, mark: usize) {
        for (name, old) in self.undo.drain(mark..).rev() {
            match old {
                Some(old) => self.macros.definitions.insert(name, old),
                None => self.macros.definitions.remove(&name),
            };
        }
    }

    fn fail<T>(&mut self) -> Option<T> {
        self.input.clear();
        self.input.push(Token::Command("".into()));
        None
    }

    fn push(&mut self, body: &[Token]) -> Option<()> {
        self.pushed += body.len();
        if self.pushed > MAX_TOKENS || self.macros.tokens + self.pushed > MAX_DOCUMENT_TOKENS {
            return self.fail();
        }
        self.input.extend(body.iter().rev().cloned());
        Some(())
    }

    fn peek(&mut self) -> Option<Token> {
        loop {
            let token = self.input.last()?;
            let Token::Command(name) = token else {
                return Some(token.clone());
            };
            let Some(found) = self.macros.definitions.get(name).cloned() else {
                return Some(token.clone());
            };
            self.input.pop();
            self.expansions += 1;
            if self.expansions > MAX_EXPANSIONS {
                return self.fail();
            }
            let mut arguments = Vec::new();
            if let Some(default) = &found.default {
                arguments.push(self.optional().unwrap_or_else(|| default.clone()));
            }
            while arguments.len() < found.arguments {
                let argument = self.raw();
                let Some(argument) = argument else {
                    return self.fail();
                };
                arguments.push(argument);
            }
            let mut body = Vec::new();
            let mut source = found.body.iter().peekable();
            while let Some(token) = source.next() {
                if *token == Token::Char('#')
                    && let Some(Token::Char(c)) = source.peek()
                {
                    let c = *c;
                    source.next();
                    if c == '#' {
                        body.push(Token::Char('#'));
                    } else if let Some(argument) = c
                        .to_digit(10)
                        .and_then(|n| arguments.get((n as usize).checked_sub(1)?))
                    {
                        body.extend_from_slice(argument);
                    } else {
                        return self.fail();
                    }
                    if body.len() > MAX_TOKENS {
                        return self.fail();
                    }
                } else {
                    body.push(token.clone());
                }
            }
            self.push(&body)?;
        }
    }

    fn skip_spaces(&mut self) {
        while self.input.last() == Some(&Token::Char(' ')) {
            self.input.pop();
        }
    }

    fn next(&mut self) -> Option<Token> {
        loop {
            self.skip_spaces();
            let token = self.peek()?;
            if token != Token::Char(' ') {
                return Some(token);
            }
        }
    }

    fn take(&mut self, c: char) -> bool {
        let found = self.next() == Some(Token::Char(c));
        if found {
            self.input.pop();
        }
        found
    }

    fn raw(&mut self) -> Option<Vec<Token>> {
        self.skip_spaces();
        let first = self.input.pop()?;
        if first == Token::Char('}') {
            return None;
        }
        if first != Token::Char('{') {
            return Some(vec![first]);
        }
        let mut all = Vec::new();
        let mut open = 1;
        loop {
            let token = self.input.pop()?;
            match token {
                Token::Char('{') => open += 1,
                Token::Char('}') => open -= 1,
                _ => {}
            }
            if open == 0 {
                return Some(all);
            }
            all.push(token);
        }
    }

    fn optional(&mut self) -> Option<Vec<Token>> {
        self.skip_spaces();
        if self.input.last() != Some(&Token::Char('[')) {
            return None;
        }
        let mut open = 0;
        let mut end = None;
        for (at, token) in self.input.iter().rev().take(MAX_OPTION).enumerate() {
            match token {
                Token::Char('{') => open += 1,
                Token::Char('}') => open -= 1,
                Token::Char(']') if open == 0 => end = Some(at),
                _ => {}
            }
            if open < 0 || end.is_some() {
                break;
            }
        }
        let Some(end) = end else { return self.fail() };
        let mut all = self.input.split_off(self.input.len() - end);
        self.input.pop();
        all.pop();
        all.reverse();
        Some(all)
    }

    fn word(&mut self) -> Option<String> {
        let tokens = self.raw()?;
        text_of(&tokens)
    }

    fn part(&mut self, tokens: &[Token]) -> Option<List> {
        self.push(&[Token::Char('}')])?;
        self.push(tokens)?;
        self.inside()
    }

    fn inside(&mut self) -> Option<List> {
        let nodes = self.list()?;
        if self.input.pop() != Some(Token::Char('}')) {
            return self.fail();
        }
        Some(nodes)
    }

    fn argument(&mut self) -> Option<List> {
        if self.take('{') {
            return self.inside();
        }
        self.atom()
    }

    fn optional_list(&mut self) -> Option<List> {
        match self.optional() {
            Some(tokens) => self.part(&tokens),
            None => Some(Vec::new()),
        }
    }

    fn faced(&mut self, face: Face) -> Option<List> {
        let old = std::mem::replace(&mut self.face, face);
        let nodes = self.argument();
        self.face = old;
        nodes
    }

    fn list(&mut self) -> Option<List> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return self.fail();
        }
        let mark = self.undo.len();
        let face = self.face;
        self.lists += 1;
        let nodes = self.items();
        if self.lists > 1 {
            self.restore(mark);
        }
        self.lists -= 1;
        self.face = face;
        self.depth -= 1;
        nodes
    }

    fn items(&mut self) -> Option<List> {
        let mut nodes = Vec::new();
        while let Some(token) = self.next() {
            let Token::Command(name) = &token else {
                if matches!(token, Token::Char('}' | '&')) {
                    break;
                }
                let atom = self.scripted()?;
                nodes.extend(atom);
                continue;
            };
            match name.as_ref() {
                "right" | "middle" | "end" | "\\" | "cr" | "newline" => break,
                "over" | "choose" | "atop" | "brace" | "brack" | "above" => {
                    self.input.pop();
                    let bar = match name.as_ref() {
                        "over" => None,
                        "above" => Some(self.dimension()?),
                        _ => Some(0.0),
                    };
                    let fences = match name.as_ref() {
                        "choose" => [Some('('), Some(')')],
                        "brace" => [Some('{'), Some('}')],
                        "brack" => [Some('['), Some(']')],
                        _ => [None, None],
                    };
                    return Some(vec![Node::Fraction {
                        above: nodes,
                        below: self.list()?,
                        bar,
                        fences,
                        style: None,
                    }]);
                }
                _ => {
                    if let Some(change) = self.change(name)? {
                        let rest = self.list()?;
                        nodes.push(Node::Change(change, rest));
                        break;
                    }
                    nodes.extend(self.scripted()?);
                }
            }
        }
        Some(nodes)
    }

    fn change(&mut self, name: &str) -> Option<Option<Change>> {
        let style = |style| Some(Some(Change::Style(style)));
        let size = |size| Some(Some(Change::Size(size)));
        let change = match name {
            "displaystyle" => style(Style::Display),
            "textstyle" => style(Style::Text),
            "scriptstyle" => style(Style::Script),
            "scriptscriptstyle" => style(Style::Tiny),
            "tiny" => size(0.5),
            "sixptsize" => size(0.6),
            "scriptsize" => size(0.7),
            "footnotesize" => size(0.8),
            "small" => size(0.9),
            "normalsize" => size(1.0),
            "large" => size(1.2),
            "Large" => size(1.44),
            "LARGE" => size(1.728),
            "huge" => size(2.074),
            "Huge" => size(2.488),
            "color" => {
                self.input.pop();
                return Some(Some(Change::Color(self.color()?)));
            }
            _ => return Some(None),
        };
        self.input.pop();
        change
    }

    fn color(&mut self) -> Option<u32> {
        let model = self.optional();
        let name = self.word()?;
        let name = name.trim();
        if let Some(model) = model {
            return color_in(text_of(&model)?.trim(), name);
        }
        color(name)
    }

    fn scripted(&mut self) -> Option<List> {
        let starts = match self.next()? {
            Token::Char('^' | '_' | '\'' | '’') => true,
            Token::Char(c) => unicode_script(c).is_some(),
            Token::Command(_) => false,
        };
        let mut base = if starts { Vec::new() } else { self.atom()? };
        let (mut primes, mut above, mut below) = (0, None, None);
        loop {
            match self.next() {
                Some(Token::Char('\'' | '’')) if above.is_none() => {
                    self.input.pop();
                    primes += 1;
                    if primes > 8 {
                        return self.fail();
                    }
                }
                Some(Token::Char('^')) if above.is_none() => {
                    self.input.pop();
                    above = Some(self.argument()?);
                    if let Some(nodes) = &mut above {
                        let prime = |node: &Node| matches!(node, Node::Glyph('′', _));
                        let count = nodes.iter().take_while(|node| prime(node)).count();
                        nodes.drain(..count);
                        primes += count;
                        if primes > 8 {
                            return self.fail();
                        }
                        if count > 0 && nodes.is_empty() {
                            above = None;
                        }
                    }
                }
                Some(Token::Char('_')) if below.is_none() => {
                    self.input.pop();
                    below = Some(self.argument()?);
                }
                Some(Token::Char('^' | '_' | '\'' | '’')) => return self.fail(),
                Some(Token::Char(c)) => {
                    let Some((super_script, _)) = unicode_script(c) else {
                        break;
                    };
                    let target = if super_script { &mut above } else { &mut below };
                    if target.is_some() {
                        return self.fail();
                    }
                    let mut script = Vec::new();
                    while let Some(Token::Char(c)) = self.next()
                        && let Some((side, plain)) = unicode_script(c)
                        && side == super_script
                    {
                        self.input.pop();
                        script.extend(self.known(&typed(plain)?)?);
                    }
                    *target = Some(script);
                }
                Some(Token::Command(name))
                    if matches!(&*name, "limits" | "nolimits" | "displaylimits") =>
                {
                    self.input.pop();
                    let (Some(Node::Big(_, limits) | Node::Operator(_, limits)), None, None) =
                        (base.last_mut(), &above, &below)
                    else {
                        return self.fail();
                    };
                    *limits = match &*name {
                        "limits" => Limits::Always,
                        "nolimits" => Limits::Never,
                        _ => Limits::Display,
                    };
                }
                _ => break,
            }
        }
        if primes == 0 && above.is_none() && below.is_none() {
            return Some(base);
        }
        Some(vec![Node::Scripts {
            base,
            primes,
            above: above.unwrap_or_default(),
            below: below.unwrap_or_default(),
        }])
    }

    fn known(&mut self, known: &Known) -> Option<List> {
        match *known {
            Known::Big(c, limits) => Some(vec![Node::Big(c, limits)]),
            Known::Symbol(c, class) => self.glyph(c, class),
            Known::Accent(mark) => Some(vec![Node::Accent {
                mark,
                wide: false,
                body: self.argument()?,
            }]),
        }
    }

    fn glyph(&mut self, c: char, class: Class) -> Option<List> {
        let styled = self.face.letter(c);
        let c = if font().find(styled).is_some() {
            styled
        } else {
            c
        };
        if font().find(c).is_none() {
            return self.fail();
        }
        Some(vec![Node::Glyph(c, class)])
    }

    fn atom(&mut self) -> Option<List> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return self.fail();
        }
        let nodes = self.single();
        self.depth -= 1;
        nodes
    }

    fn single(&mut self) -> Option<List> {
        let Some(token) = self.next() else {
            return self.fail();
        };
        self.input.pop();
        let name = match token {
            Token::Char('{') => {
                let nodes = self.inside()?;
                return Some(vec![Node::Group(Class::Ord, nodes)]);
            }
            Token::Char('~') => return Some(vec![Node::Space(0.25)]),
            Token::Char(c) => {
                return match typed(c) {
                    Some(known) => self.known(&known),
                    None => self.fail(),
                };
            }
            Token::Command(name) => name,
        };
        if let Some(known) = known(&name) {
            return self.known(known);
        }
        if let Some(nodes) = self.command(&name)? {
            return Some(nodes);
        }
        self.fail()
    }

    fn command(&mut self, name: &str) -> Option<Option<List>> {
        let one = |node| Some(Some(vec![node]));
        if let Some(face) = Face::command(name) {
            if name.starts_with("text") || name == "emph" {
                let nodes = self.text(face)?;
                return one(Node::Group(Class::Ord, nodes));
            }
            if matches!(name, "rm" | "bf" | "it" | "sf" | "tt" | "cal" | "frak") {
                self.face = face;
                return Some(Some(Vec::new()));
            }
            let nodes = self.faced(face)?;
            return match nodes.as_slice() {
                [_] => Some(Some(nodes)),
                _ => one(Node::Group(Class::Ord, nodes)),
            };
        }
        let space = match name {
            "," | "thinspace" => 3.0,
            ":" | ">" | "medspace" => 4.0,
            ";" | "thickspace" => 5.0,
            "!" | "negthinspace" => -3.0,
            "negmedspace" => -4.0,
            "negthickspace" => -5.0,
            " " | "space" | "nobreakspace" => 4.5,
            "enspace" | "enskip" => 9.0,
            "quad" => 18.0,
            "qquad" => 36.0,
            "/" | "relax" | "allowbreak" | "nobreak" | "displaylimits" => 0.0,
            _ => f64::NAN,
        };
        if !space.is_nan() {
            return one(Node::Space(space / 18.0));
        }
        if let Some(character) = name.chars().next().filter(|_| name.len() == 1) {
            match character {
                '{' => return self.glyph('{', Class::Open).map(Some),
                '}' => return self.glyph('}', Class::Close).map(Some),
                '$' | '%' | '#' | '&' | '_' => return self.glyph(character, Class::Ord).map(Some),
                _ => {}
            }
        }
        if let Some((mark, wide)) = match name {
            "widehat" => Some(('\u{302}', true)),
            "widetilde" => Some(('\u{303}', true)),
            "widecheck" => Some(('\u{30c}', true)),
            _ => None,
        } {
            let body = self.argument()?;
            return one(Node::Accent { mark, wide, body });
        }
        if let Some((mark, under)) = match name {
            "overbrace" => Some(('⏞', false)),
            "underbrace" => Some(('⏟', true)),
            "overbracket" => Some(('⎴', false)),
            "underbracket" => Some(('⎵', true)),
            "overgroup" => Some(('⏠', false)),
            "undergroup" => Some(('⏡', true)),
            "overrightarrow" => Some(('\u{20d7}', false)),
            "overleftarrow" => Some(('\u{20d6}', false)),
            "overleftrightarrow" => Some(('\u{20e1}', false)),
            "overrightharpoon" => Some(('\u{20d1}', false)),
            "overleftharpoon" => Some(('\u{20d0}', false)),
            "underrightarrow" => Some(('\u{20ef}', true)),
            "underleftarrow" => Some(('\u{20ee}', true)),
            _ => None,
        } {
            let body = self.argument()?;
            return one(Node::Stretch { mark, under, body });
        }
        if let Some(arrow) = match name {
            "xrightarrow" => Some('→'),
            "xleftarrow" => Some('←'),
            "xleftrightarrow" => Some('↔'),
            "xRightarrow" => Some('⇒'),
            "xLeftarrow" => Some('⇐'),
            "xLeftrightarrow" => Some('⇔'),
            "xmapsto" => Some('↦'),
            "xhookrightarrow" => Some('↪'),
            "xhookleftarrow" => Some('↩'),
            "xrightharpoonup" => Some('⇀'),
            "xrightharpoondown" => Some('⇁'),
            "xleftharpoonup" => Some('↼'),
            "xleftharpoondown" => Some('↽'),
            _ => None,
        } {
            let below = self.optional_list()?;
            let above = self.argument()?;
            return one(Node::Arrow {
                arrow,
                above,
                below,
            });
        }
        let functions = |list: &str| list.split(' ').any(|function| function == name);
        let limited = functions(symbols::LIMIT_FUNCTIONS);
        if limited || functions(symbols::FUNCTIONS) {
            let letters = name.chars().map(|c| Node::Glyph(c, Class::Ord)).collect();
            let limits = if limited {
                Limits::Display
            } else {
                Limits::Never
            };
            return one(Node::Operator(letters, limits));
        }
        if let Some((size, class)) = sized(name) {
            let delimiter = self.delimiter()?;
            return one(Node::Delimiter(delimiter, size, class));
        }
        match name {
            "frac" | "dfrac" | "tfrac" | "cfrac" | "binom" | "dbinom" | "tbinom" => {
                if name == "cfrac" {
                    self.optional();
                }
                let (above, below) = (self.argument()?, self.argument()?);
                let binomial = name.ends_with("binom");
                let wrap = |list| match name {
                    "cfrac" => vec![Node::Change(Change::Style(Style::Display), list)],
                    _ => list,
                };
                one(Node::Fraction {
                    above: wrap(above),
                    below: wrap(below),
                    bar: binomial.then_some(0.0),
                    fences: if binomial {
                        [Some('('), Some(')')]
                    } else {
                        [None, None]
                    },
                    style: match &name[..1] {
                        "d" | "c" => Some(Style::Display),
                        "t" => Some(Style::Text),
                        _ => None,
                    },
                })
            }
            "genfrac" => {
                let mut fences = [None, None];
                for fence in &mut fences {
                    let tokens = self.raw()?;
                    if !tokens.is_empty() {
                        self.push(&tokens)?;
                        *fence = self.delimiter()?;
                    }
                }
                let bar = self.word()?;
                let bar = match bar.trim() {
                    "" => None,
                    bar => Some(length(bar)?),
                };
                let style = match self.word()?.trim() {
                    "" => None,
                    "0" => Some(Style::Display),
                    "1" => Some(Style::Text),
                    "2" => Some(Style::Script),
                    "3" => Some(Style::Tiny),
                    _ => return self.fail(),
                };
                one(Node::Fraction {
                    above: self.argument()?,
                    below: self.argument()?,
                    bar,
                    fences,
                    style,
                })
            }
            "sqrt" => {
                let index = self.optional_list()?;
                one(Node::Root(self.argument()?, index))
            }
            "left" => self.fence().map(Some),
            "begin" => self.environment().map(Some),
            "overline" | "underline" | "underbar" => one(Node::Line {
                under: name != "overline",
                body: self.argument()?,
            }),
            "mathord" | "mathop" | "mathbin" | "mathrel" | "mathopen" | "mathclose"
            | "mathpunct" | "mathinner" => {
                let body = self.argument()?;
                one(match name {
                    "mathop" => Node::Operator(body, Limits::Display),
                    "mathbin" => Node::Group(Class::Bin, body),
                    "mathrel" => Node::Group(Class::Rel, body),
                    "mathopen" => Node::Group(Class::Open, body),
                    "mathclose" => Node::Group(Class::Close, body),
                    "mathpunct" => Node::Group(Class::Punct, body),
                    "mathinner" => Node::Group(Class::Inner, body),
                    _ => Node::Group(Class::Ord, body),
                })
            }
            "operatorname" | "operatornamewithlimits" => {
                let limits = self.take('*') || name.len() > 12;
                let body = self.text(Face::Roman)?;
                one(Node::Operator(
                    body,
                    if limits {
                        Limits::Display
                    } else {
                        Limits::Never
                    },
                ))
            }
            "overset" | "stackrel" | "underset" => {
                let mark = self.argument()?;
                let base = self.argument()?;
                let (above, below) = if name == "underset" {
                    (Vec::new(), mark)
                } else {
                    (mark, Vec::new())
                };
                let stack = Node::Stack { base, above, below };
                one(if name == "stackrel" {
                    Node::Group(Class::Rel, vec![stack])
                } else {
                    stack
                })
            }
            "textcolor" => {
                let change = Change::Color(self.color()?);
                one(Node::Change(change, self.argument()?))
            }
            "colorbox" | "fcolorbox" | "fbox" => {
                let border = if name == "fcolorbox" {
                    Some(self.color()?)
                } else {
                    None
                };
                let fill = if name == "fbox" {
                    None
                } else {
                    Some(self.color()?)
                };
                one(Node::Frame {
                    frame: Frame::Box,
                    border,
                    fill,
                    body: self.text(Face::Roman)?,
                })
            }
            "cancel" | "bcancel" | "xcancel" | "sout" | "angl" => one(Node::Frame {
                frame: match name {
                    "cancel" => Frame::Cancel,
                    "bcancel" => Frame::BackCancel,
                    "xcancel" => Frame::Cross,
                    "sout" => Frame::Strike,
                    _ => Frame::Angle,
                },
                border: None,
                fill: None,
                body: self.argument()?,
            }),
            "phantom" | "hphantom" | "vphantom" => one(Node::Phantom {
                body: self.argument()?,
                shown: false,
                width: name != "vphantom",
                ascent: name != "hphantom",
                descent: name != "hphantom",
            }),
            "smash" => {
                let sides = self.optional().and_then(|tokens| text_of(&tokens));
                let sides = sides.unwrap_or_else(|| "tb".into());
                one(Node::Phantom {
                    body: self.argument()?,
                    shown: true,
                    width: true,
                    ascent: !sides.contains('t'),
                    descent: !sides.contains('b'),
                })
            }
            "mathllap" | "mathrlap" | "mathclap" | "llap" | "rlap" | "clap" => {
                let share = match &name[name.len() - 4..] {
                    "llap" => 1.0,
                    "rlap" => 0.0,
                    _ => 0.5,
                };
                let body = if name.starts_with("math") {
                    self.argument()?
                } else {
                    self.text(Face::Roman)?
                };
                one(Node::Lap(share, body))
            }
            "raisebox" => {
                let raise = self.dimension()?;
                one(Node::Raise(raise, self.text(Face::Roman)?))
            }
            "hbox" => one(Node::Group(Class::Ord, self.text(Face::Roman)?)),
            "vcenter" => one(Node::VCenter(self.argument()?)),
            "rule" => {
                let raise = match self.optional() {
                    Some(tokens) => length(&text_of(&tokens)?)?,
                    None => 0.0,
                };
                one(Node::Rule {
                    width: self.dimension()?,
                    height: self.dimension()?,
                    raise,
                })
            }
            "kern" | "mkern" | "hskip" | "mskip" | "hspace" => {
                self.take('*');
                one(Node::Space(self.dimension()?))
            }
            "mathchoice" => one(Node::Choice([
                self.argument()?,
                self.argument()?,
                self.argument()?,
                self.argument()?,
            ])),
            "not" => {
                let nodes = self.atom()?;
                if let [Node::Glyph(c, class)] = nodes.as_slice()
                    && let Some(negated) = swap(*c, symbols::NEGATED)
                {
                    return one(Node::Glyph(negated, *class));
                }
                one(Node::Negated(nodes))
            }
            "dots" | "cdots" => {
                let centered = name == "cdots" || {
                    match self.next() {
                        Some(Token::Char('+' | '-' | '=' | '<' | '>' | '*')) => true,
                        Some(Token::Command(next)) => match known(&next) {
                            Some(Known::Symbol(_, class)) => {
                                matches!(class, Class::Bin | Class::Rel)
                            }
                            Some(Known::Big(..)) => true,
                            _ => false,
                        },
                        _ => false,
                    }
                };
                self.glyph(if centered { '⋯' } else { '…' }, Class::Inner)
                    .map(Some)
            }
            "vdots" => self.glyph('⋮', Class::Ord).map(Some),
            "char" => {
                let c = match self.input.pop()? {
                    Token::Char('`') => match self.input.pop()? {
                        Token::Char(c) => c,
                        Token::Command(name) => name.chars().next()?,
                    },
                    first => {
                        let mut digits = String::new();
                        let base = match first {
                            Token::Char('"') => 16,
                            Token::Char(c) => {
                                digits.push(c);
                                10
                            }
                            Token::Command(_) => return self.fail(),
                        };
                        while let Some(Token::Char(c)) = self.input.last()
                            && c.is_digit(base)
                            && digits.len() < 6
                        {
                            digits.push(*c);
                            self.input.pop();
                        }
                        char::from_u32(u32::from_str_radix(&digits, base).ok()?)?
                    }
                };
                self.glyph(c, Class::Ord).map(Some)
            }
            "tag" => {
                let starred = self.take('*');
                let mut text = self.text(Face::Roman)?;
                if !starred {
                    text.insert(0, Node::Glyph('(', Class::Ord));
                    text.push(Node::Glyph(')', Class::Ord));
                }
                self.tag = Some(text);
                Some(Some(Vec::new()))
            }
            "notag" | "nonumber" => {
                self.plain = true;
                Some(Some(Vec::new()))
            }
            "newcommand" | "renewcommand" | "providecommand" => {
                let command = name;
                self.take('*');
                let name = self.raw()?;
                let [Token::Command(name)] = name.as_slice() else {
                    return self.fail();
                };
                let arguments = match self.optional() {
                    Some(tokens) => text_of(&tokens)?.trim().parse().ok().filter(|n| *n <= 9)?,
                    None => 0,
                };
                let default = self.optional();
                let body = self.raw()?;
                if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphabetic()) {
                    return self.fail();
                }
                let defined = self.macros.definitions.contains_key(name) || known(name).is_some();
                if (command == "newcommand" && defined) || (command == "renewcommand" && !defined) {
                    return self.fail();
                }
                if command != "providecommand" || !defined {
                    self.define(
                        name.clone(),
                        Rc::new(Macro {
                            arguments: arguments.max(usize::from(default.is_some())),
                            default,
                            body,
                        }),
                    );
                }
                Some(Some(Vec::new()))
            }
            "def" => {
                self.skip_spaces();
                let Some(Token::Command(defined)) = self.input.pop() else {
                    return self.fail();
                };
                let mut arguments = 0;
                while self.input.last() == Some(&Token::Char('#')) {
                    self.input.pop();
                    arguments += 1;
                    if self.input.pop() != char::from_digit(arguments, 10).map(Token::Char) {
                        return self.fail();
                    }
                }
                self.skip_spaces();
                if self.input.last() != Some(&Token::Char('{')) {
                    return self.fail();
                }
                let definition = Rc::new(Macro {
                    arguments: arguments as usize,
                    default: None,
                    body: self.raw()?,
                });
                self.define(defined, definition);
                Some(Some(Vec::new()))
            }
            "let" => {
                self.skip_spaces();
                let Some(Token::Command(defined)) = self.input.pop() else {
                    return self.fail();
                };
                self.skip_spaces();
                if self.input.last() == Some(&Token::Char('=')) {
                    self.input.pop();
                    self.skip_spaces();
                }
                let target = self.input.pop()?;
                let same = match &target {
                    Token::Command(name) => self.macros.definitions.get(name).cloned(),
                    Token::Char(_) => None,
                };
                let definition = same.unwrap_or_else(|| {
                    Rc::new(Macro {
                        arguments: 0,
                        default: None,
                        body: vec![target],
                    })
                });
                self.define(defined, definition);
                Some(Some(Vec::new()))
            }
            "label" => {
                self.raw()?;
                Some(Some(Vec::new()))
            }
            _ => Some(None),
        }
    }

    fn define(&mut self, name: Rc<str>, definition: Rc<Macro>) {
        let old = self.macros.definitions.insert(name.clone(), definition);
        self.undo.push((name, old));
    }

    fn dimension(&mut self) -> Option<f64> {
        self.skip_spaces();
        if self.input.last() == Some(&Token::Char('{')) {
            return length(&self.word()?);
        }
        let mut text = String::new();
        while let Some(Token::Char(c)) = self.input.last() {
            let letters = text.chars().filter(char::is_ascii_alphabetic).count();
            if letters == 2 || (letters > 0 && !c.is_ascii_alphabetic()) || text.len() > 24 {
                break;
            }
            text.push(*c);
            self.input.pop();
        }
        length(&text)
    }

    fn delimiter(&mut self) -> Option<Option<char>> {
        let token = self.next()?;
        self.input.pop();
        let c = match token {
            Token::Char('.') => return Some(None),
            Token::Char('<') => '⟨',
            Token::Char('>') => '⟩',
            Token::Char(c) => c,
            Token::Command(name) => match name.as_ref() {
                "{" => '{',
                "}" => '}',
                name => match known(name) {
                    Some(Known::Symbol(c, _)) => *c,
                    _ => return self.fail(),
                },
            },
        };
        let c = match c {
            '∣' => '|',
            '∥' => '‖',
            c => c,
        };
        if !symbols::FENCES.contains(c) {
            return self.fail();
        }
        Some(Some(c))
    }

    fn fence(&mut self) -> Option<List> {
        let mut fences = vec![self.delimiter()?];
        let mut parts = Vec::new();
        loop {
            parts.push(self.list()?);
            let Some(Token::Command(name)) = self.input.pop() else {
                return self.fail();
            };
            if !matches!(&*name, "middle" | "right") {
                return self.fail();
            }
            fences.push(self.delimiter()?);
            if &*name == "right" {
                return Some(vec![Node::Fence { fences, parts }]);
            }
        }
    }

    fn text(&mut self, face: Face) -> Option<List> {
        let tokens = self.raw()?;
        self.letters(&tokens, face)
    }

    fn letters(&mut self, tokens: &[Token], face: Face) -> Option<List> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return self.fail();
        }
        let mut nodes = Vec::new();
        let mut at = 0;
        let glyph = |c: char| {
            let styled = face.letter(c);
            [styled, c]
                .into_iter()
                .find(|c| font().find(*c).is_some())
                .map(|c| Node::Glyph(c, Class::Ord))
        };
        while let Some(token) = tokens.get(at) {
            at += 1;
            match token {
                Token::Char(' ' | '~' | '\u{a0}') => nodes.push(Node::Space(0.25)),
                Token::Char('$') => {
                    let length = tokens[at..].iter().position(|t| *t == Token::Char('$'))?;
                    let math = tokens[at..at + length].to_vec();
                    at += length + 1;
                    let old = std::mem::replace(&mut self.face, Face::Normal);
                    let math = self.part(&math);
                    self.face = old;
                    nodes.push(Node::Group(Class::Ord, math?));
                }
                Token::Char('{') => {
                    let length = closing(&tokens[at..])?;
                    let inner = self.letters(&tokens[at..at + length], face)?;
                    nodes.push(Node::Group(Class::Ord, inner));
                    at += length + 1;
                }
                Token::Char(c @ ('`' | '\'' | '-')) => {
                    let mut count = 1;
                    while count < 3 && tokens.get(at) == Some(token) && (*c == '-' || count < 2) {
                        count += 1;
                        at += 1;
                    }
                    nodes.push(glyph(match (c, count) {
                        ('`', 1) => '‘',
                        ('`', _) => '“',
                        ('\'', 1) => '’',
                        ('\'', _) => '”',
                        (_, 1) => '-',
                        (_, 2) => '–',
                        _ => '—',
                    })?);
                }
                Token::Char('}' | '^' | '_' | '&' | '#') => return self.fail(),
                Token::Char(c) => nodes.push(glyph(*c)?),
                Token::Command(name) => {
                    if let Some(found) = self.macros.definitions.get(name).cloned()
                        && found.arguments == 0
                    {
                        self.expansions += 1;
                        if self.expansions > MAX_EXPANSIONS {
                            return self.fail();
                        }
                        nodes.extend(self.letters(&found.body, face)?);
                        continue;
                    }
                    if let Some(accent) = symbols::TEXT_ACCENTS
                        .split(' ')
                        .find_map(|entry| entry.strip_prefix(&**name))
                        .and_then(|rest| rest.chars().next())
                    {
                        let (body, used) = one_argument(&tokens[at..])?;
                        at += used;
                        nodes.push(Node::Accent {
                            mark: accent,
                            wide: false,
                            body: self.letters(body, face)?,
                        });
                        continue;
                    }
                    if let Some(inner) = Face::command(name) {
                        if name.starts_with("text") || &**name == "emph" {
                            let (body, used) = one_argument(&tokens[at..])?;
                            at += used;
                            nodes.extend(self.letters(body, inner)?);
                        } else {
                            nodes.extend(self.letters(&tokens[at..], inner)?);
                            at = tokens.len();
                        }
                        continue;
                    }
                    if let Some(c) = text_symbol(name) {
                        nodes.push(glyph(c)?);
                        continue;
                    }
                    if let Some(Known::Symbol(c, _)) = known(name) {
                        nodes.push(glyph(*c)?);
                        continue;
                    }
                    let mut rest = vec![token.clone()];
                    if matches!(
                        &**name,
                        "textcolor" | "raisebox" | "rule" | "hspace" | "kern"
                    ) {
                        let count = if matches!(&**name, "hspace" | "kern") {
                            1
                        } else {
                            2
                        };
                        for _ in 0..count {
                            let (body, used) = one_argument(&tokens[at..])?;
                            at += used;
                            rest.push(Token::Char('{'));
                            rest.extend_from_slice(body);
                            rest.push(Token::Char('}'));
                        }
                        let old = std::mem::replace(&mut self.face, face);
                        let nested = self.part(&rest);
                        self.face = old;
                        nodes.extend(nested?);
                    } else if matches!(
                        &**name,
                        "," | ";"
                            | ":"
                            | ">"
                            | "!"
                            | " "
                            | "quad"
                            | "qquad"
                            | "enspace"
                            | "thinspace"
                            | "space"
                            | "nobreakspace"
                            | "TeX"
                            | "LaTeX"
                    ) {
                        nodes.extend(self.part(&rest)?);
                    } else {
                        return self.fail();
                    }
                }
            }
        }
        self.depth -= 1;
        Some(nodes)
    }

    fn environment(&mut self) -> Option<List> {
        let full = self.word()?;
        let (name, starred) = match full.strip_suffix('*') {
            Some(name) => (name, true),
            None => (full.as_str(), false),
        };
        let mut grid = Grid {
            style: Some(Style::Text),
            leading: 1.32,
            ..Grid::default()
        };
        let mut fences = [None, None];
        let mut every = Align::Center;
        let mut gap = 1.0;
        let (mut pairs, mut numbered) = (false, false);
        match name {
            "matrix" | "pmatrix" | "bmatrix" | "Bmatrix" | "vmatrix" | "Vmatrix" => {
                fences = match &name[..1] {
                    "p" => [Some('('), Some(')')],
                    "b" => [Some('['), Some(']')],
                    "B" => [Some('{'), Some('}')],
                    "v" => [Some('|'), Some('|')],
                    "V" => [Some('‖'), Some('‖')],
                    _ => fences,
                };
                if starred && let Some(align) = self.optional() {
                    every = match text_of(&align)?.trim() {
                        "l" => Align::Left,
                        "c" => Align::Center,
                        "r" => Align::Right,
                        _ => return self.fail(),
                    };
                }
            }
            "smallmatrix" => {
                grid.style = Some(Style::Script);
                grid.leading = 0.9;
                gap = 0.35;
            }
            "subarray" => {
                every = match self.word()?.trim() {
                    "l" => Align::Left,
                    "c" => Align::Center,
                    _ => return self.fail(),
                };
                grid.style = None;
                grid.leading = 1.1;
            }
            "cases" | "dcases" | "rcases" | "drcases" => {
                every = Align::Left;
                fences[usize::from(name.contains('r'))] =
                    Some(if name.contains('r') { '}' } else { '{' });
                if name.starts_with('d') {
                    grid.style = Some(Style::Display);
                }
            }
            "array" | "darray" => {
                if name == "darray" {
                    grid.style = Some(Style::Display);
                }
                let _ = self.optional();
                for c in self.word()?.chars() {
                    match c {
                        'l' => grid.columns.push(Align::Left),
                        'c' => grid.columns.push(Align::Center),
                        'r' => grid.columns.push(Align::Right),
                        '|' => grid.bars.push((grid.columns.len(), false)),
                        ':' => grid.bars.push((grid.columns.len(), true)),
                        c if c.is_whitespace() => {}
                        _ => return self.fail(),
                    }
                    if grid.columns.len() > MAX_COLUMNS || grid.bars.len() > 2 * MAX_COLUMNS {
                        return self.fail();
                    }
                }
                if grid.columns.is_empty() {
                    return self.fail();
                }
            }
            "align" | "aligned" | "split" | "alignat" | "alignedat" => {
                if name.ends_with("at") {
                    self.word()?;
                    gap = 0.0;
                } else {
                    self.optional();
                    gap = 2.0;
                }
                pairs = true;
                numbered = matches!(name, "align" | "alignat") && !starred;
                grid.style = Some(Style::Display);
                grid.leading = 1.64;
            }
            "gather" | "gathered" | "equation" => {
                numbered = matches!(name, "gather" | "equation") && !starred;
                grid.style = Some(Style::Display);
                grid.leading = 1.64;
            }
            _ => return self.fail(),
        }
        let declared = grid.columns.len();
        let outer = (self.tag.take(), std::mem::take(&mut self.plain));
        loop {
            let mut row = Row {
                lines: self.lines()?,
                ..Row::default()
            };
            loop {
                let mut cell = self.list()?;
                if pairs && row.cells.len() % 2 == 1 {
                    cell.insert(0, Node::Group(Class::Ord, Vec::new()));
                }
                row.cells.push(cell);
                if row.cells.len() > MAX_COLUMNS {
                    return self.fail();
                }
                if self.input.last() != Some(&Token::Char('&')) {
                    break;
                }
                self.input.pop();
            }
            let Some(Token::Command(end)) = self.input.pop() else {
                return self.fail();
            };
            row.tag = self.tag.take();
            let plain = std::mem::take(&mut self.plain);
            let more = matches!(&*end, "\\" | "cr" | "newline");
            if more
                && self.input.last() == Some(&Token::Char('['))
                && let Some(extra) = self.optional()
            {
                row.gap = length(&text_of(&extra)?)?;
            }
            let empty = row.cells.iter().all(Vec::is_empty) && row.cells.len() < 2;
            if !more && empty && row.tag.is_none() && !grid.rows.is_empty() {
                grid.last_lines = row.lines;
            } else {
                if numbered && !plain && row.tag.is_none() {
                    self.macros.equation += 1;
                    let number = format!("({})", self.macros.equation);
                    row.tag = Some(number.chars().map(|c| Node::Glyph(c, Class::Ord)).collect());
                }
                grid.rows.push(row);
                if grid.rows.len() > MAX_ROWS {
                    return self.fail();
                }
            }
            if more {
                continue;
            }
            if &*end != "end" || self.word()? != full {
                return self.fail();
            }
            break;
        }
        (self.tag, self.plain) = outer;
        let count = grid
            .rows
            .iter()
            .map(|row| row.cells.len())
            .max()
            .unwrap_or(0);
        if (declared > 0 && count > declared)
            || (matches!(name, "gather" | "gathered" | "equation" | "subarray") && count > 1)
        {
            return self.fail();
        }
        for column in grid.columns.len()..count {
            grid.columns.push(match (pairs, column % 2) {
                (true, 0) => Align::Right,
                (true, _) => Align::Left,
                _ => every,
            });
        }
        grid.gaps = (1..grid.columns.len())
            .map(|column| if pairs && column % 2 == 1 { 0.0 } else { gap })
            .collect();
        let grid = Node::Grid(grid);
        if fences == [None, None] {
            return Some(vec![grid]);
        }
        Some(vec![Node::Fence {
            fences: fences.to_vec(),
            parts: vec![vec![grid]],
        }])
    }

    fn lines(&mut self) -> Option<Vec<bool>> {
        let mut lines = Vec::new();
        while let Some(Token::Command(name)) = self.next()
            && matches!(&*name, "hline" | "hdashline")
        {
            self.input.pop();
            lines.push(&*name == "hdashline");
        }
        Some(lines)
    }
}

fn closing(tokens: &[Token]) -> Option<usize> {
    let mut open = 1;
    tokens.iter().position(|token| {
        match token {
            Token::Char('{') => open += 1,
            Token::Char('}') => open -= 1,
            _ => {}
        }
        open == 0
    })
}

fn one_argument(tokens: &[Token]) -> Option<(&[Token], usize)> {
    let start = tokens.iter().position(|t| *t != Token::Char(' '))?;
    if tokens[start] != Token::Char('{') {
        return Some((&tokens[start..=start], start + 1));
    }
    let length = closing(&tokens[start + 1..])?;
    Some((&tokens[start + 1..start + 1 + length], start + length + 2))
}

fn text_of(tokens: &[Token]) -> Option<String> {
    tokens
        .iter()
        .map(|token| match token {
            Token::Char(c) => Some(*c),
            Token::Command(_) => None,
        })
        .collect()
}

fn text_symbol(name: &str) -> Option<char> {
    Some(match name {
        "{" | "lbrace" | "textbraceleft" => '{',
        "}" | "rbrace" | "textbraceright" => '}',
        "$" | "textdollar" => '$',
        "%" => '%',
        "#" => '#',
        "&" => '&',
        "_" | "textunderscore" => '_',
        "textbackslash" => '\\',
        "textasciitilde" => '~',
        "textasciicircum" => '^',
        "textbar" => '|',
        "textbardbl" => '‖',
        "textless" => '<',
        "textgreater" => '>',
        "textquoteleft" | "lq" => '‘',
        "textquoteright" | "rq" => '’',
        "textquotedblleft" => '“',
        "textquotedblright" => '”',
        "textendash" => '–',
        "textemdash" => '—',
        "textellipsis" | "ldots" | "dots" => '…',
        "textdegree" => '°',
        "textdagger" => '†',
        "textdaggerdbl" => '‡',
        "textsterling" => '£',
        "textregistered" => '®',
        "textcopyright" => '©',
        "ss" => 'ß',
        "ae" => 'æ',
        "oe" => 'œ',
        "o" => 'ø',
        "AE" => 'Æ',
        "OE" => 'Œ',
        "O" => 'Ø',
        "i" => 'ı',
        "j" => 'ȷ',
        _ => return None,
    })
}

fn sized(name: &str) -> Option<(f64, Class)> {
    let (rest, size) = [("bigg", 2.4), ("Bigg", 3.0), ("big", 1.2), ("Big", 1.8)]
        .into_iter()
        .find_map(|(prefix, size)| Some((name.strip_prefix(prefix)?, size)))?;
    Some((
        size,
        match rest {
            "" => Class::Ord,
            "l" => Class::Open,
            "r" => Class::Close,
            "m" => Class::Rel,
            _ => return None,
        },
    ))
}

fn length(text: &str) -> Option<f64> {
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let split = text
        .len()
        .checked_sub(2)
        .filter(|n| text.is_char_boundary(*n))?;
    let (number, unit) = text.split_at(split);
    let number: f64 = number.trim_start_matches('+').parse().ok()?;
    let ems = match unit {
        "em" => 1.0,
        "ex" => 0.47,
        "mu" => 1.0 / 18.0,
        "pt" => 0.1,
        "bp" => 0.100375,
        "px" => 0.1,
        "pc" => 1.2,
        "in" => 7.227,
        "cm" => 2.845,
        "mm" => 0.2845,
        _ => return None,
    };
    Some(number * ems).filter(|length| length.abs() <= MAX_LENGTH)
}

fn color(name: &str) -> Option<u32> {
    if let Some(digits) = name.strip_prefix('#') {
        let value = u32::from_str_radix(digits, 16).ok()?;
        return match digits.len() {
            3 => Some((value >> 8) * 0x110000 + (value >> 4 & 15) * 0x1100 + (value & 15) * 0x11),
            6 => Some(value),
            _ => None,
        };
    }
    let name = name.to_ascii_lowercase();
    symbols::COLORS
        .iter()
        .find_map(|(known, value)| (*known == name).then_some(*value))
}

fn color_in(model: &str, value: &str) -> Option<u32> {
    let limit = match model {
        "HTML" => return color(&format!("#{value}")),
        "rgb" => 1.0,
        "RGB" => 255.0,
        _ => return None,
    };
    let mut all = 0;
    let mut count = 0;
    for part in value.split(',') {
        let part: f64 = part.trim().parse().ok()?;
        if !(0.0..=limit).contains(&part) {
            return None;
        }
        all = all << 8 | (part / limit * 255.0).round() as u32;
        count += 1;
    }
    (count == 3).then_some(all)
}
