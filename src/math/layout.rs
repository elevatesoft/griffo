use super::{
    font::{Font, font},
    parse::{Align, Change, Frame, Grid, Limits, List, Node, Style},
    symbols::Class,
};

const AXIS: f64 = 0.258;
const SCRIPT: f64 = 0.7;
const TINY: f64 = 0.55;
const CONNECTOR: f64 = 100.0;
const MAX_PIECES: usize = 400;
const MAX_SHAPES: usize = 20_000;
const LINE: f64 = 36.0 / 22.0;
const TAG_GAP: f64 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Shape {
    Glyph {
        glyph: u16,
        x: f64,
        y: f64,
        size: f64,
    },
    Rule {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    Fill {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    Line {
        from: (f64, f64),
        to: (f64, f64),
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Drawing {
    pub width: f64,
    pub ascent: f64,
    pub descent: f64,
    pub shapes: Vec<(Shape, Option<u32>)>,
}

#[derive(Clone, Default)]
struct Piece {
    width: f64,
    ascent: f64,
    descent: f64,
    italic: f64,
    attach: Option<f64>,
    shapes: Vec<(Shape, Option<u32>)>,
    rows: Vec<f64>,
    overflow: bool,
}

impl Piece {
    fn occupies_space(&self) -> bool {
        self.overflow
            || !self.shapes.is_empty()
            || self.width != 0.0
            || self.ascent != 0.0
            || self.descent != 0.0
    }

    fn add(&mut self, other: Piece, x: f64, y: f64) {
        self.overflow |= other.overflow;
        if self.shapes.len() + other.shapes.len() > MAX_SHAPES {
            self.overflow = true;
            return;
        }
        self.shapes
            .extend(other.shapes.into_iter().map(|(shape, color)| {
                let shape = match shape {
                    Shape::Glyph {
                        glyph,
                        x: a,
                        y: b,
                        size,
                    } => Shape::Glyph {
                        glyph,
                        x: a + x,
                        y: b + y,
                        size,
                    },
                    Shape::Rule {
                        x: a,
                        y: b,
                        width,
                        height,
                    } => Shape::Rule {
                        x: a + x,
                        y: b + y,
                        width,
                        height,
                    },
                    Shape::Fill {
                        x: a,
                        y: b,
                        width,
                        height,
                    } => Shape::Fill {
                        x: a + x,
                        y: b + y,
                        width,
                        height,
                    },
                    Shape::Line { from, to } => Shape::Line {
                        from: (from.0 + x, from.1 + y),
                        to: (to.0 + x, to.1 + y),
                    },
                };
                (shape, color)
            }));
    }

    fn cover(&mut self, ascent: f64, descent: f64) {
        self.ascent = self.ascent.max(ascent);
        self.descent = self.descent.max(descent);
    }

    fn rule(&mut self, cx: Context, x: f64, y: f64, width: f64, height: f64) {
        let rule = Shape::Rule {
            x,
            y,
            width,
            height,
        };
        self.shapes.push((rule, cx.color));
    }

    fn lowered(mut self, by: f64) -> Piece {
        let shapes = std::mem::take(&mut self.shapes);
        let moved = Piece {
            shapes,
            ..Piece::default()
        };
        self.add(moved, 0.0, by);
        self.ascent -= by;
        self.descent += by;
        for row in &mut self.rows {
            *row += by;
        }
        self
    }

    fn centered(self, axis: f64) -> Piece {
        let shift = (self.ascent - self.descent) / 2.0 - axis;
        self.lowered(shift)
    }
}

#[derive(Clone, Copy)]
struct Context {
    base: f64,
    scale: f64,
    style: Style,
    color: Option<u32>,
}

impl Context {
    fn size(self) -> f64 {
        self.base
            * self.scale
            * match self.style {
                Style::Display | Style::Text => 1.0,
                Style::Script => SCRIPT,
                Style::Tiny => TINY,
            }
    }

    fn axis(self) -> f64 {
        AXIS * self.size()
    }

    fn display(self) -> bool {
        self.style == Style::Display
    }

    fn with(self, style: Style) -> Self {
        Self { style, ..self }
    }

    fn script(self) -> Self {
        self.with(match self.style {
            Style::Display | Style::Text => Style::Script,
            _ => Style::Tiny,
        })
    }

    fn inner(self) -> Self {
        self.with(match self.style {
            Style::Display => Style::Text,
            Style::Text => Style::Script,
            _ => Style::Tiny,
        })
    }

    fn changed(self, change: Change) -> Self {
        match change {
            Change::Color(color) => Self {
                color: Some(color),
                ..self
            },
            Change::Size(scale) => Self { scale, ..self },
            Change::Style(style) => self.with(style),
        }
    }
}

#[derive(Clone)]
struct Item {
    class: Option<Class>,
    piece: Piece,
    symbol: Option<char>,
}

struct Mark {
    class: Option<Class>,
    start: f64,
    end: f64,
}

pub(super) fn draw(
    nodes: &[Node],
    tag: Option<&List>,
    display: bool,
    size: f64,
    width: f64,
) -> Option<Drawing> {
    let tagged = tag.is_some()
        || matches!(nodes, [Node::Grid(grid)] if grid.rows.iter().any(|row| row.tag.is_some()));
    let mut base = size;
    let mut piece = Piece::default();
    for _ in 0..4 {
        let cx = Context {
            base,
            scale: 1.0,
            style: if display { Style::Display } else { Style::Text },
            color: None,
        };
        piece = attempt(nodes, tag, tagged, cx, width);
        if piece.width <= width + 0.5 || width <= 0.0 {
            break;
        }
        base *= width / piece.width * 0.995;
    }
    if piece.overflow {
        return None;
    }
    for (shape, _) in &mut piece.shapes {
        if let Shape::Rule { y, height, .. } = shape
            && *height == 1.0
        {
            *y = y.round();
        }
    }
    Some(Drawing {
        width: piece.width.max(0.0),
        ascent: piece.ascent.max(0.0),
        descent: piece.descent.max(0.0),
        shapes: piece.shapes,
    })
}

fn attempt(nodes: &[Node], tag: Option<&List>, tagged: bool, cx: Context, width: f64) -> Piece {
    let body = broken(nodes, cx, width);
    if !tagged {
        return body;
    }
    let text = cx.with(Style::Text);
    let mut tags = Vec::new();
    if let [Node::Grid(grid)] = nodes {
        for (row, y) in grid.rows.iter().zip(&body.rows) {
            tags.extend(row.tag.as_ref().map(|tag| (row_of(tag, text), *y)));
        }
    }
    if let Some(tag) = tag {
        let last = body.descent.min(0.0);
        tags.push((row_of(tag, text), last));
    }
    let side = tags.iter().map(|tag| tag.0.width).fold(0.0, f64::max) + TAG_GAP * cx.size();
    let needed = body.width + side;
    let mut all = Piece {
        width: needed.max(width),
        ascent: body.ascent,
        descent: body.descent,
        ..Piece::default()
    };
    let x = ((all.width - body.width) / 2.0).min(all.width - needed);
    all.add(body, x, 0.0);
    for (tag, y) in tags {
        all.cover(tag.ascent - y, tag.descent + y);
        let x = all.width - tag.width;
        all.add(tag, x, y);
    }
    all
}

fn broken(nodes: &[Node], cx: Context, width: f64) -> Piece {
    let mut items = Vec::new();
    collect(nodes, cx, &mut items);
    if !cx.display() {
        return join(items, cx).0;
    }
    let (whole, marks) = join(items.clone(), cx);
    if !cx.display() || whole.width <= width {
        return whole;
    }
    let mut depth = 0u32;
    let breaks: Vec<_> = items
        .iter()
        .zip(&marks)
        .map(|(item, mark)| {
            let inside = depth > 0;
            match item.class {
                Some(Class::Open) => depth += 1,
                Some(Class::Close) => depth = depth.saturating_sub(1),
                _ => {}
            }
            !inside
                && (mark.class == Some(Class::Rel)
                    || (mark.class == Some(Class::Bin) && matches!(item.symbol, Some('+' | '−'))))
        })
        .collect();
    let indent = marks
        .iter()
        .zip(&breaks)
        .position(|(mark, &outside)| outside && mark.class == Some(Class::Rel))
        .and_then(|at| marks.get(at + 1))
        .map_or(2.0 * cx.size(), |mark| mark.start);
    if indent > width * 0.6 {
        return whole;
    }
    let mut lines = vec![0];
    let mut left = 0.0;
    let mut last: Option<usize> = None;
    for (at, mark) in marks.iter().enumerate() {
        let shift = if lines.len() > 1 { indent } else { 0.0 };
        if mark.end - left + shift > width {
            let Some(at) = last.take() else {
                return whole;
            };
            lines.push(at);
            left = marks[at].start;
            if mark.end - left + indent > width {
                return whole;
            }
        }
        if at > 0 && breaks[at] && (lines.len() > 1 || mark.start > indent) {
            last = Some(at);
        }
    }
    if lines.len() < 2 {
        return whole;
    }
    let mut all = Piece::default();
    let mut y = 0.0;
    lines.push(items.len());
    let mut items = items.into_iter();
    for (at, pair) in lines.windows(2).enumerate() {
        let line: Vec<Item> = items.by_ref().take(pair[1] - pair[0]).collect();
        let (line, _) = join_after(line, cx, at > 0);
        if at > 0 {
            y += (LINE * cx.size()).max(all.descent - y + line.ascent + 0.2 * cx.size());
        }
        let x = if at > 0 { indent } else { 0.0 };
        all.width = all.width.max(x + line.width);
        all.cover(line.ascent - y, line.descent + y);
        all.add(line, x, y);
    }
    all
}

fn collect(nodes: &[Node], cx: Context, items: &mut Vec<Item>) {
    let mut cx = cx;
    for node in nodes {
        match node {
            Node::Change(change, body) => {
                let outer = cx;
                cx = cx.changed(*change);
                collect(body, cx, items);
                cx = outer;
            }
            Node::Choice(choices) => collect(&choices[cx.style as usize], cx, items),
            Node::Space(ems) => items.push(Item {
                class: None,
                symbol: None,
                piece: Piece {
                    width: ems * cx.size(),
                    ..Piece::default()
                },
            }),
            _ => {
                let (class, piece) = atom(node, cx);
                items.push(Item {
                    class: Some(class),
                    piece,
                    symbol: match node {
                        Node::Glyph(c, _) => Some(*c),
                        _ => None,
                    },
                });
            }
        }
    }
}

fn row_of(nodes: &[Node], cx: Context) -> Piece {
    let mut items = Vec::new();
    collect(nodes, cx, &mut items);
    join(items, cx).0
}

fn join(items: Vec<Item>, cx: Context) -> (Piece, Vec<Mark>) {
    join_after(items, cx, false)
}

fn join_after(mut items: Vec<Item>, cx: Context, continues: bool) -> (Piece, Vec<Mark>) {
    use Class::{Bin, Close, Op, Open, Ord, Punct, Rel};
    let mut before: Option<usize> = None;
    for at in 0..items.len() {
        let Some(class) = items[at].class else {
            continue;
        };
        let previous = before.and_then(|at| items[at].class);
        let first = matches!(previous, None | Some(Bin | Op | Rel | Open | Punct));
        if class == Bin && first && !(continues && before.is_none()) {
            items[at].class = Some(Ord);
        } else if matches!(class, Rel | Close | Punct)
            && previous == Some(Bin)
            && let Some(before) = before
        {
            items[before].class = Some(Ord);
        }
        before = Some(at);
    }
    if let Some(at) = before
        && items[at].class == Some(Bin)
        && !(continues && items.len() == 1)
    {
        items[at].class = Some(Ord);
    }
    if let [item] = items.as_mut_slice() {
        let piece = std::mem::take(&mut item.piece);
        let mark = Mark {
            class: item.class,
            start: 0.0,
            end: piece.width,
        };
        return (piece, vec![mark]);
    }
    let mut all = Piece::default();
    let mut marks = Vec::new();
    let mut previous = None;
    for Item { class, piece, .. } in items {
        if let (Some(left), Some(right)) = (previous, class) {
            all.width += gap(left, right, cx.style) * cx.size() / 18.0;
        }
        let start = all.width;
        all.width += piece.width;
        all.cover(piece.ascent, piece.descent);
        all.italic = piece.italic;
        all.add(piece, start, 0.0);
        marks.push(Mark {
            class,
            start,
            end: all.width,
        });
        previous = class.or(previous);
    }
    (all, marks)
}

fn gap(left: Class, right: Class, style: Style) -> f64 {
    const TABLE: [&[u8; 8]; 8] = [
        b"01230001",
        b"11030001",
        b"22002002",
        b"33003003",
        b"00000000",
        b"01230001",
        b"44044444",
        b"41234044",
    ];
    let wide = matches!(style, Style::Display | Style::Text);
    match TABLE[left as usize][right as usize] {
        b'1' if wide || left == Class::Op || right == Class::Op => 3.0,
        b'4' if wide => 3.0,
        b'2' if wide => 4.0,
        b'3' if wide => 5.0,
        _ => 0.0,
    }
}

fn glyph(id: u16, cx: Context) -> Piece {
    let size = cx.size();
    let scale = size / 1000.0;
    let Some(glyph) = font().glyph(id) else {
        return Piece::default();
    };
    Piece {
        width: glyph.advance * scale,
        ascent: (glyph.top * scale).max(0.0),
        descent: (-glyph.bottom * scale).max(0.0),
        italic: glyph.italic * scale,
        attach: Some(glyph.attach * scale),
        shapes: vec![(
            Shape::Glyph {
                glyph: id,
                x: 0.0,
                y: 0.0,
                size,
            },
            cx.color,
        )],
        rows: Vec::new(),
        overflow: false,
    }
}

fn character(c: char, cx: Context) -> Piece {
    font()
        .find(c)
        .map_or_else(Piece::default, |id| glyph(id, cx))
}

fn stretched(c: char, across: bool, length: f64, cx: Context) -> Piece {
    let font = font();
    let scale = cx.size() / 1000.0;
    let Some(stretch) = font.stretch(c, across) else {
        return character(c, cx);
    };
    if let Some(&(id, _)) = stretch.forms.iter().find(|form| form.1 * scale >= length) {
        return glyph(id, cx);
    }
    if stretch.parts.is_empty() {
        return stretch
            .forms
            .last()
            .map_or_else(|| character(c, cx), |&(id, _)| glyph(id, cx));
    }
    let (mut fixed, mut repeated, mut fixed_count, mut repeat_count) = (0.0, 0.0, 0.0, 0.0);
    for part in &stretch.parts {
        if part.repeats {
            repeated += part.length - CONNECTOR;
            repeat_count += 1.0;
        } else {
            fixed += part.length - CONNECTOR;
            fixed_count += 1.0;
        }
    }
    let wanted = length / scale - CONNECTOR - fixed;
    let limit = MAX_PIECES as f64 / f64::max(repeat_count, 1.0);
    let repeats = if repeated > 0.0 {
        (wanted / repeated).ceil().clamp(0.0, limit)
    } else {
        0.0
    };
    let joints = f64::max(fixed_count + repeats * repeat_count - 1.0, 1.0);
    let extra = ((repeats * repeated - wanted) / joints).max(0.0);
    let mut all = Piece::default();
    let mut at = 0.0;
    let mut end = 0.0;
    let mut connector: Option<f64> = None;
    for part in &stretch.parts {
        let count = if part.repeats { repeats as usize } else { 1 };
        for _ in 0..count {
            let Some(metrics) = font.glyph(part.glyph) else {
                continue;
            };
            if let Some(previous) = connector {
                at -= (CONNECTOR + extra).min(previous.min(part.start));
            }
            let piece = glyph(part.glyph, cx);
            if across {
                all.cover(metrics.top * scale, -metrics.bottom * scale);
                all.add(piece, (at - metrics.left) * scale, 0.0);
            } else {
                all.width = all.width.max(piece.width);
                all.add(piece, 0.0, (metrics.bottom - at) * scale);
            }
            end = at + part.length;
            at = end;
            connector = Some(part.end);
        }
    }
    if across {
        all.width = end * scale;
    } else {
        all.ascent = end * scale;
    }
    all
}

fn fence(c: Option<char>, height: f64, cx: Context) -> Piece {
    let Some(c) = c else {
        return Piece::default();
    };
    stretched(c, false, height, cx).centered(cx.axis())
}

fn fenced(fences: &[Option<char>], parts: Vec<Piece>, cx: Context) -> Piece {
    let axis = cx.axis();
    let reach = parts
        .iter()
        .map(|part| (part.ascent - axis).max(part.descent + axis))
        .fold(0.0, f64::max);
    let height = (2.0 * reach * 0.901).max(2.0 * reach - 5.0 * cx.size() / 22.0);
    let mut all = Piece::default();
    let mut parts = parts.into_iter();
    for &side in fences {
        for piece in [Some(fence(side, height, cx)), parts.next()]
            .into_iter()
            .flatten()
        {
            all.cover(piece.ascent, piece.descent);
            let x = all.width;
            all.width += piece.width;
            all.add(piece, x, 0.0);
        }
    }
    all
}

fn atom(node: &Node, cx: Context) -> (Class, Piece) {
    let size = cx.size();
    match node {
        Node::Glyph(c, class) => (*class, character(*c, cx)),
        Node::Group(class, body) => (*class, row_of(body, cx)),
        Node::Operator(body, _) => (Class::Op, row_of(body, cx)),
        Node::Big(c, _) => (Class::Op, big(*c, cx)),
        Node::Scripts {
            base,
            primes,
            above,
            below,
        } => scripts(base, *primes, above, below, cx),
        Node::Fraction {
            above,
            below,
            bar,
            fences,
            style,
        } => {
            let cx = style.map_or(cx, |style| cx.with(style));
            let piece = fraction(above, below, *bar, cx);
            if *fences == [None, None] {
                return (Class::Inner, piece);
            }
            let class = if *bar == Some(0.0) {
                Class::Ord
            } else {
                Class::Inner
            };
            (class, fenced(fences, vec![piece], cx))
        }
        Node::Root(body, index) => (Class::Ord, root(body, index, cx)),
        Node::Fence { fences, parts } => {
            let parts = parts.iter().map(|part| row_of(part, cx)).collect();
            (Class::Inner, fenced(fences, parts, cx))
        }
        Node::Delimiter(c, height, class) => (*class, fence(*c, height * size, cx)),
        Node::Accent { mark, wide, body } => accent(*mark, *wide, body, cx),
        Node::Line { under, body } => {
            let mut piece = row_of(body, cx);
            piece.attach = None;
            let (gap, width) = (0.13 * size, piece.width);
            if *under {
                let y = piece.descent + gap;
                piece.rule(cx, 0.0, y, width, 1.0);
                piece.descent = y + 1.0 + 0.04 * size;
            } else {
                let y = piece.ascent + gap + 1.0;
                piece.rule(cx, 0.0, -y, width, 1.0);
                piece.ascent = y + 0.04 * size;
            }
            (Class::Ord, piece)
        }
        Node::Stretch { mark, under, body } => (
            if matches!(mark, '⏞' | '⏟') {
                Class::Op
            } else {
                Class::Ord
            },
            over(*mark, *under, body, cx),
        ),
        Node::Arrow {
            arrow,
            above,
            below,
        } => {
            let small = cx.script();
            let above = row_of(above, small);
            let below = row_of(below, small);
            let width = (above.width.max(below.width) + 0.9 * size).max(1.6 * size);
            let arrow = stretched(*arrow, true, width, cx);
            let mut all = Piece {
                width: arrow.width.max(width),
                ..Piece::default()
            };
            let (top, bottom) = (arrow.ascent, arrow.descent);
            let x = (all.width - arrow.width) / 2.0;
            all.cover(top, bottom);
            all.add(arrow, x, 0.0);
            attach(&mut all, above, below, top, bottom, 0.1 * size);
            (Class::Rel, all)
        }
        Node::Stack { base, above, below } => {
            let mut items = Vec::new();
            collect(base, cx, &mut items);
            let class = match items.as_slice() {
                [item] => item.class.unwrap_or(Class::Ord),
                _ => Class::Ord,
            };
            let piece = join(items, cx).0;
            let small = cx.script();
            (
                class,
                limits(piece, row_of(above, small), row_of(below, small), cx),
            )
        }
        Node::Grid(body) => (Class::Ord, grid(body, cx)),
        Node::Frame {
            frame,
            border,
            fill,
            body,
        } => (Class::Ord, framed(*frame, *border, *fill, body, cx)),
        Node::Phantom {
            body,
            shown,
            width,
            ascent,
            descent,
        } => {
            let mut piece = row_of(body, cx);
            if !shown {
                piece.shapes.clear();
            }
            piece.width *= f64::from(u8::from(*width));
            piece.ascent *= f64::from(u8::from(*ascent));
            piece.descent *= f64::from(u8::from(*descent));
            (Class::Ord, piece)
        }
        Node::VCenter(body) => (Class::Ord, row_of(body, cx).centered(cx.axis())),
        Node::Raise(by, body) => (Class::Ord, row_of(body, cx).lowered(-by * size)),
        Node::Lap(share, body) => {
            let piece = row_of(body, cx);
            let mut all = Piece {
                ascent: piece.ascent,
                descent: piece.descent,
                ..Piece::default()
            };
            let x = -share * piece.width;
            all.add(piece, x, 0.0);
            (Class::Ord, all)
        }
        Node::Rule {
            width,
            height,
            raise,
        } => {
            let (width, height, raise) = (width * size, height * size, raise * size);
            let mut piece = Piece {
                width,
                ascent: (raise + height).max(0.0),
                descent: (-raise).max(0.0),
                ..Piece::default()
            };
            if width > 0.0 && height > 0.0 {
                piece.rule(cx, 0.0, -raise - height, width, height);
            }
            (Class::Ord, piece)
        }
        Node::Negated(body) => {
            let mut items = Vec::new();
            collect(body, cx, &mut items);
            let class = items.first().and_then(|item| item.class);
            let mut piece = join(items, cx).0;
            let (x, y) = (piece.width / 2.0, -cx.axis());
            let (dx, dy) = (0.16 * size, 0.36 * size);
            let line = Shape::Line {
                from: (x - dx, y + dy),
                to: (x + dx, y - dy),
            };
            piece.shapes.push((line, cx.color));
            piece.cover(dy - y, dy + y);
            (class.unwrap_or(Class::Rel), piece)
        }
        Node::Change(..) | Node::Choice(_) | Node::Space(_) => {
            (Class::Ord, row_of(std::slice::from_ref(node), cx))
        }
    }
}

fn big(c: char, cx: Context) -> Piece {
    if !cx.display() {
        return character(c, cx).centered(cx.axis());
    }
    let form = font().stretch(c, false).and_then(|stretch| {
        let tall = stretch.forms.iter().find(|form| form.1 >= 1800.0);
        tall.or(stretch.forms.last())
    });
    form.map_or_else(|| character(c, cx), |&(id, _)| glyph(id, cx))
        .centered(cx.axis())
}

fn limits(base: Piece, above: Piece, below: Piece, cx: Context) -> Piece {
    let size = cx.size();
    let width = base.width.max(above.width).max(below.width);
    let (top, bottom, slant) = (base.ascent, base.descent, base.italic / 2.0);
    let mut all = Piece {
        width,
        ascent: top,
        descent: bottom,
        ..Piece::default()
    };
    let x = (width - base.width) / 2.0;
    all.add(base, x, 0.0);
    if above.occupies_space() {
        let y = top + (0.135 * size + above.descent).max(0.3 * size);
        all.ascent = y + above.ascent;
        let x = (width - above.width) / 2.0 + slant;
        all.add(above, x, -y);
    }
    if below.occupies_space() {
        let y = bottom + (0.135 * size + below.ascent).max(0.67 * size);
        all.descent = y + below.descent;
        let x = (width - below.width) / 2.0 - slant;
        all.add(below, x, y);
    }
    all
}

fn attach(all: &mut Piece, above: Piece, below: Piece, top: f64, bottom: f64, gap: f64) {
    if above.occupies_space() {
        let y = top + gap + above.descent;
        all.cover(y + above.ascent, 0.0);
        let x = (all.width - above.width) / 2.0;
        all.add(above, x, -y);
    }
    if below.occupies_space() {
        let y = bottom + gap + below.ascent;
        all.cover(0.0, y + below.descent);
        let x = (all.width - below.width) / 2.0;
        all.add(below, x, y);
    }
}

fn scripts(
    base: &[Node],
    primes: usize,
    above: &[Node],
    below: &[Node],
    cx: Context,
) -> (Class, Piece) {
    let size = cx.size();
    let small = cx.script();
    let (above, below) = (row_of(above, small), row_of(below, small));
    let mut items = Vec::new();
    collect(base, cx, &mut items);
    let class = match items.as_slice() {
        [item] => item.class.unwrap_or(Class::Ord),
        _ => Class::Ord,
    };
    let mut piece = join(items, cx).0;
    let placed = match base {
        [Node::Big(_, limits) | Node::Operator(_, limits)] => match limits {
            Limits::Always => true,
            Limits::Display => cx.display(),
            Limits::Never => false,
        },
        [Node::Stretch { mark, .. }] => matches!(mark, '⏞' | '⏟' | '⎴' | '⎵'),
        _ => false,
    };
    if placed && primes == 0 {
        return (class, limits(piece, above, below, cx));
    }
    let integral = matches!(base, [Node::Big(..)]);
    let slant = piece.italic;
    let edge = piece.width;
    let (right, left) = if integral {
        (edge, edge - slant)
    } else {
        (edge + slant, edge)
    };
    let mut up = (0.36 * size).max(piece.ascent - 0.23 * size);
    let mut down = (0.21 * size).max(piece.descent + 0.16 * size);
    let (has_above, has_below) = (above.occupies_space(), below.occupies_space());
    if has_above {
        up = up.max(above.descent + 0.12 * size);
    }
    if has_above && has_below {
        let space = (up - above.descent) - (below.ascent - down);
        down += (0.15 * size - space).max(0.0);
    }
    let mut end = edge;
    let mut x = right;
    for _ in 0..primes {
        let prime = character('′', cx);
        let width = prime.width;
        let lift = (piece.ascent - 0.75 * size).max(0.0);
        piece.cover(prime.ascent + lift, 0.0);
        piece.add(prime, x, -lift);
        x += width;
        end = x;
    }
    if has_above {
        piece.cover(up + above.ascent, 0.0);
        end = end.max(x + above.width);
        piece.add(above, x, -up);
    }
    if has_below {
        piece.cover(0.0, down + below.descent);
        end = end.max(left + below.width);
        piece.add(below, left, down);
    }
    piece.width = end + 0.04 * size;
    piece.italic = 0.0;
    piece.attach = None;
    (class, piece)
}

fn fraction(above: &[Node], below: &[Node], bar: Option<f64>, cx: Context) -> Piece {
    let size = cx.size();
    let display = cx.display();
    let (above, below) = (row_of(above, cx.inner()), row_of(below, cx.inner()));
    let axis = cx.axis().round();
    let pad = if display { 0.18 } else { 0.11 } * size;
    let thickness = match bar {
        None => 1.0,
        Some(0.0) => 0.0,
        Some(ems) => (ems * size).max(1.0),
    };
    let (mut up, mut down);
    if thickness == 0.0 {
        let shifts = if display { (0.78, 0.69) } else { (0.47, 0.385) };
        (up, down) = (shifts.0 * size, shifts.1 * size);
        let space = (up - above.descent) - (below.ascent - down);
        let missing = (if display { 0.3 } else { 0.15 } * size - space).max(0.0);
        up += missing / 2.0;
        down += missing / 2.0;
    } else {
        let shift = if display { 0.64 } else { 0.585 } * size;
        let gap = (if display { 0.15 } else { 0.068 } * size).max(2.0);
        up = shift.max(axis + thickness + gap + above.descent);
        down = shift.max(gap + below.ascent - axis);
    }
    let width = above.width.max(below.width) + 2.0 * pad;
    let mut all = Piece {
        width: width + 2.0,
        ascent: up + above.ascent,
        descent: down + below.descent,
        ..Piece::default()
    };
    let x = 1.0 + (width - above.width) / 2.0;
    all.add(above, x, -up);
    let x = 1.0 + (width - below.width) / 2.0;
    all.add(below, x, down);
    if thickness > 0.0 {
        all.rule(cx, 1.0, -axis - thickness, width, thickness);
    }
    all
}

fn root(body: &[Node], index: &[Node], cx: Context) -> Piece {
    let size = cx.size();
    let body = row_of(body, cx);
    let gap = (if cx.display() { 0.17 } else { 0.085 } * size).max(2.0);
    let needed = body.ascent + body.descent + gap + 1.0;
    let sign = stretched('√', false, needed, cx);
    let (height, sign) = (sign.ascent + sign.descent, sign);
    let extra = ((height - needed) / 2.0).max(0.0);
    let top = (body.ascent + gap + extra).ceil() + 1.0;
    let lower = height - top;
    let y = -top + sign.ascent;
    let edge = sign_edge(font(), &sign);
    let mut all = Piece {
        width: edge + body.width + 2.0,
        ascent: top + 0.078 * size,
        descent: body.descent.max(lower),
        ..Piece::default()
    };
    all.add(sign, 0.0, y);
    let width = body.width;
    all.add(body, edge, 0.0);
    all.rule(cx, edge - 0.6, -top, width + 2.6, 1.0);
    if index.is_empty() {
        return all;
    }
    let index = row_of(index, cx.with(Style::Tiny));
    let x = (index.width + (0.065 - 0.335) * size).max(0.0);
    let y = lower - 0.55 * height - index.descent;
    let mut shifted = Piece {
        width: all.width + x,
        ascent: all.ascent.max(index.ascent - y),
        descent: all.descent,
        ..Piece::default()
    };
    shifted.add(all, x, 0.0);
    let left = (x + 0.335 * size - index.width).max(0.0) - 0.065 * size;
    shifted.add(index, left.max(0.0), y);
    shifted
}

fn sign_edge(font: &Font, sign: &Piece) -> f64 {
    sign.shapes
        .iter()
        .filter_map(|(shape, _)| match shape {
            Shape::Glyph { glyph, x, size, .. } => {
                Some(x + font.glyph(*glyph)?.right * size / 1000.0)
            }
            _ => None,
        })
        .fold(0.0, f64::max)
}

fn accent(mark: char, wide: bool, body: &[Node], cx: Context) -> (Class, Piece) {
    let size = cx.size();
    let scale = size / 1000.0;
    let mut items = Vec::new();
    let dotless = match body {
        [Node::Glyph('𝑖', class)] => Some(Node::Glyph('𝚤', *class)),
        [Node::Glyph('𝑗', class)] => Some(Node::Glyph('𝚥', *class)),
        [Node::Glyph('i', class)] => Some(Node::Glyph('ı', *class)),
        [Node::Glyph('j', class)] => Some(Node::Glyph('ȷ', *class)),
        _ => None,
    };
    collect(
        dotless.as_ref().map_or(body, std::slice::from_ref),
        cx,
        &mut items,
    );
    let mut piece = join(items, cx).0;
    let font = font();
    let form = font
        .stretch(mark, true)
        .filter(|_| wide)
        .and_then(|stretch| {
            let fits = |form: &&(u16, f64)| form.1 * scale <= piece.width;
            stretch.forms.iter().rev().find(fits)
        })
        .map(|form| form.0)
        .or_else(|| font.find(mark));
    let Some((id, metrics)) = form.and_then(|id| Some((id, font.glyph(id)?))) else {
        return (Class::Ord, piece);
    };
    let center = match piece.attach {
        Some(attach) if !wide => attach,
        _ => piece.width / 2.0,
    };
    let own = if wide {
        (metrics.left + metrics.right) / 2.0
    } else {
        metrics.attach
    };
    let lift = (piece.ascent - 0.48 * size).max(0.0);
    piece.cover(metrics.top * scale + lift, 0.0);
    let italic = piece.italic;
    piece.add(glyph(id, cx), center - own * scale, -lift);
    piece.italic = italic;
    (Class::Ord, piece)
}

fn over(mark: char, under: bool, body: &[Node], cx: Context) -> Piece {
    let size = cx.size();
    let body = row_of(body, cx);
    let mut line = stretched(mark, true, body.width, cx);
    let bounds = |piece: &Piece| {
        let mut all: Option<[f64; 4]> = None;
        for (shape, _) in &piece.shapes {
            if let Shape::Glyph { glyph, x, size, .. } = shape
                && let Some(glyph) = font().glyph(*glyph)
            {
                let scale = size / 1000.0;
                let edges = [
                    x + glyph.left * scale,
                    x + glyph.right * scale,
                    glyph.bottom * scale,
                    glyph.top * scale,
                ];
                let [l, r, b, t] = all.unwrap_or(edges);
                all = Some([
                    l.min(edges[0]),
                    r.max(edges[1]),
                    b.min(edges[2]),
                    t.max(edges[3]),
                ]);
            }
        }
        all.unwrap_or_default()
    };
    let [left, right, bottom, top] = bounds(&line);
    let width = body.width.max(right - left);
    let gap = 0.1 * size;
    let mut all = Piece {
        width,
        ascent: body.ascent,
        descent: body.descent,
        ..Piece::default()
    };
    line.width = right - left;
    let y = if under {
        all.descent += gap + top - bottom;
        body.descent + gap + top
    } else {
        all.ascent += gap + top - bottom;
        -(body.ascent + gap) + bottom
    };
    let x = (width - body.width) / 2.0;
    all.add(body, x, 0.0);
    all.add(line, (width - (right - left)) / 2.0 - left, y);
    all
}

fn grid(grid: &Grid, cx: Context) -> Piece {
    let inner = grid.style.map_or(cx, |style| {
        if cx.style == Style::Script || cx.style == Style::Tiny {
            cx
        } else {
            cx.with(style)
        }
    });
    let size = cx.size();
    let small = inner.size();
    let ruled = !grid.bars.is_empty()
        || !grid.last_lines.is_empty()
        || grid.rows.iter().any(|row| !row.lines.is_empty());
    let mut widths = vec![0.0; grid.columns.len()];
    let mut rows: Vec<Vec<Piece>> = Vec::new();
    for row in &grid.rows {
        let cells: Vec<Piece> = row.cells.iter().map(|cell| row_of(cell, inner)).collect();
        for (width, cell) in widths.iter_mut().zip(&cells) {
            *width = f64::max(*width, cell.width);
        }
        rows.push(cells);
    }
    let strut = if ruled {
        (0.9 * size, 0.42 * size)
    } else {
        (0.0, 0.0)
    };
    let space = if grid.style == Some(Style::Display) {
        0.3 * size
    } else {
        0.18 * small
    };
    let mut baselines = Vec::new();
    let mut lines = Vec::new();
    let (mut y, mut bottom, mut top, mut extra) = (0.0, 0.0, 0.0, 0.0);
    for (at, (cells, row)) in rows.iter().zip(&grid.rows).enumerate() {
        let ascent = cells.iter().map(|cell| cell.ascent).fold(strut.0, f64::max);
        let descent = cells
            .iter()
            .map(|cell| cell.descent)
            .fold(strut.1, f64::max);
        if at == 0 {
            top = ascent;
        } else {
            let apart = if ruled { 0.0 } else { space };
            y += (grid.leading * small).max(bottom + ascent + apart) + extra;
        }
        for (count, &dashed) in row.lines.iter().enumerate() {
            lines.push((y - ascent - 2.0 * count as f64, dashed));
        }
        baselines.push(y);
        bottom = descent;
        extra = row.gap * size;
    }
    let end = y + bottom;
    for (count, &dashed) in grid.last_lines.iter().enumerate() {
        lines.push((end + 2.0 * count as f64, dashed));
    }
    let edge = if ruled { 0.5 * size } else { 0.0 };
    let pad = if matches!(grid.style, Some(Style::Text | Style::Script)) && !ruled {
        0.14 * small
    } else {
        edge
    };
    let mut starts = Vec::new();
    let mut x = pad;
    for (at, width) in widths.iter().enumerate() {
        starts.push(x);
        x += width + grid.gaps.get(at).copied().unwrap_or_default() * size;
    }
    let width = x + pad;
    let shift = -(top + end) / 2.0 - cx.axis() + top;
    let mut all = Piece {
        width,
        ascent: top - shift,
        descent: end + shift,
        ..Piece::default()
    };
    for (cells, y) in rows.into_iter().zip(&baselines) {
        for (column, cell) in cells.into_iter().enumerate() {
            let free = widths[column] - cell.width;
            let x = starts[column]
                + match grid.columns[column] {
                    Align::Left => 0.0,
                    Align::Center => free / 2.0,
                    Align::Right => free,
                };
            all.add(cell, x, y + shift);
        }
    }
    for (y, dashed) in lines {
        dashes(&mut all, cx, dashed, 0.0, y + shift, width, true);
    }
    for (index, &(column, dashed)) in grid.bars.iter().enumerate() {
        let doubled = grid.bars[..index]
            .iter()
            .rev()
            .take_while(|bar| bar.0 == column);
        let x = match column {
            0 => 0.0,
            column if column == widths.len() => width - 1.0,
            column => {
                let gap = grid.gaps[column - 1] * size;
                starts[column] - gap / 2.0
            }
        };
        let x = x + 3.0 * doubled.count() as f64;
        dashes(&mut all, cx, dashed, x, shift - top, top + end, false);
    }
    all.rows = baselines.into_iter().map(|y| y + shift).collect();
    all
}

fn dashes(all: &mut Piece, cx: Context, dashed: bool, x: f64, y: f64, length: f64, across: bool) {
    let step = if dashed { 6.0 } else { length.max(1.0) };
    let mut at = 0.0;
    while at < length && all.shapes.len() < MAX_SHAPES {
        let part = if dashed { 3.0 } else { length }.min(length - at);
        if across {
            all.rule(cx, x + at, y, part, 1.0);
        } else {
            all.rule(cx, x, y + at, 1.0, part);
        }
        at += step;
    }
    all.overflow |= at < length;
}

fn framed(
    frame: Frame,
    border: Option<u32>,
    fill: Option<u32>,
    body: &[Node],
    cx: Context,
) -> Piece {
    let size = cx.size();
    let mut piece = row_of(body, cx);
    piece.attach = None;
    let (width, ascent, descent) = (piece.width, piece.ascent, piece.descent);
    let mut line = |from, to| piece.shapes.push((Shape::Line { from, to }, cx.color));
    match frame {
        Frame::Cancel | Frame::BackCancel | Frame::Cross => {
            if frame != Frame::BackCancel {
                line((0.0, descent), (width, -ascent));
            }
            if frame != Frame::Cancel {
                line((0.0, -ascent), (width, descent));
            }
            piece
        }
        Frame::Strike => {
            piece.rule(cx, 0.0, -0.24 * size, width, 1.0);
            piece
        }
        Frame::Angle => {
            let y = ascent + 0.12 * size;
            piece.rule(cx, 0.0, -y, width + 0.1 * size, 1.0);
            piece.rule(cx, width + 0.1 * size, -y, 1.0, y + descent);
            piece.ascent = y + 1.0;
            piece.width += 0.16 * size;
            piece
        }
        Frame::Box => {
            let pad = 0.3 * size;
            let mut all = Piece {
                width: width + 2.0 * pad,
                ascent: ascent + pad,
                descent: descent + pad,
                ..Piece::default()
            };
            let (top, height) = (-all.ascent, all.ascent + all.descent);
            if let Some(color) = fill {
                let fill = Shape::Fill {
                    x: 0.0,
                    y: top,
                    width: all.width,
                    height,
                };
                all.shapes.push((fill, Some(color)));
            }
            if fill.is_none() || border.is_some() {
                let cx = Context {
                    color: border.or(cx.color),
                    ..cx
                };
                let (wide, low) = (all.width, all.descent - 1.0);
                all.rule(cx, 0.0, top, wide, 1.0);
                all.rule(cx, 0.0, low, wide, 1.0);
                all.rule(cx, 0.0, top, 1.0, height);
                all.rule(cx, wide - 1.0, top, 1.0, height);
            }
            all.add(piece, pad, 0.0);
            all
        }
    }
}
