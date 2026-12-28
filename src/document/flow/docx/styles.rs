use std::{collections::HashMap, sync::Arc};

use super::{Node, num};
use crate::document::flow::{Alignment, ParagraphStyle, RunStyle, points};

#[derive(Default)]
pub(super) struct Styles<'a> {
    styles: HashMap<&'a str, Node<'a>>,
    default_para: Option<Node<'a>>,
    default_char: Option<Node<'a>>,
    defaults: Option<Node<'a>>,
    theme: HashMap<&'static str, Arc<str>>,
    colors: HashMap<&'static str, u32>,
}

impl<'a> Styles<'a> {
    pub(super) fn new(styles: Option<Node<'a>>, theme: Option<Node<'a>>) -> Self {
        let mut result = Self::default();
        if let Some(root) = styles {
            result.defaults = root.child("docDefaults");
            for s in root.children().filter(|n| n.name() == "style").take(2048) {
                if let Some(id) = s.attr("styleId") {
                    result.styles.insert(id, s);
                }
                if matches!(s.attr("default"), Some("1" | "true" | "on")) {
                    match s.attr("type") {
                        Some("paragraph") => result.default_para = Some(s),
                        Some("character") => result.default_char = Some(s),
                        _ => {}
                    }
                }
            }
        }
        if let Some(scheme) = theme.and_then(|r| r.descendants().find(|n| n.name() == "fontScheme"))
        {
            for (kind, latin, asian, bidi) in [
                ("majorFont", "majorAscii", "majorEastAsia", "majorBidi"),
                ("minorFont", "minorAscii", "minorEastAsia", "minorBidi"),
            ] {
                for (tag, name) in [("latin", latin), ("ea", asian), ("cs", bidi)] {
                    if let Some(font) = scheme
                        .child(kind)
                        .and_then(|n| n.child(tag))
                        .and_then(|n| n.attr("typeface"))
                        .filter(|s| !s.is_empty() && s.len() <= 128)
                    {
                        result.theme.insert(name, font.into());
                    }
                }
            }
        }
        if let Some(scheme) = theme.and_then(|r| r.descendants().find(|n| n.name() == "clrScheme"))
        {
            for (tag, name) in [
                ("dk1", "dark1"),
                ("dk2", "dark2"),
                ("lt1", "light1"),
                ("lt2", "light2"),
                ("accent1", "accent1"),
                ("accent2", "accent2"),
                ("accent3", "accent3"),
                ("accent4", "accent4"),
                ("accent5", "accent5"),
                ("accent6", "accent6"),
                ("hlink", "hyperlink"),
                ("folHlink", "followedHyperlink"),
                ("dk1", "text1"),
                ("dk2", "text2"),
                ("lt1", "background1"),
                ("lt2", "background2"),
            ] {
                if let Some(c) = scheme
                    .child(tag)
                    .and_then(|n| n.children().next())
                    .and_then(|n| n.attr("lastClr").or_else(|| n.value()))
                    .and_then(rgb)
                {
                    result.colors.insert(name, c);
                }
            }
        }
        result
    }

    pub(super) fn get(&self, id: &str) -> Option<Node<'a>> {
        self.styles.get(id).copied()
    }

    pub(super) fn chain(&self, style: Option<Node<'a>>) -> impl Iterator<Item = Node<'a>> {
        let mut layers = [None; 24];
        let mut next = style;
        for slot in &mut layers {
            let Some(s) = next else { break };
            *slot = Some(s);
            next = s
                .child("basedOn")
                .and_then(Node::value)
                .and_then(|id| self.get(id));
            if next.and_then(|n| n.attr("styleId")) == s.attr("styleId") {
                break;
            }
        }
        layers.into_iter().rev().flatten()
    }

    pub(super) fn paragraph_layers(
        &self,
        explicit: Option<Node<'a>>,
        table: Option<Node<'a>>,
        direct: Option<Node<'a>>,
        numbering: Option<Node<'a>>,
    ) -> (ParagraphStyle, RunStyle, Option<u8>) {
        let mut paragraph = ParagraphStyle::default();
        let mut run = RunStyle::default();
        let mut heading = None;
        self.paragraph(
            self.defaults
                .and_then(|n| n.child("pPrDefault"))
                .and_then(|n| n.child("pPr")),
            &mut paragraph,
            &mut heading,
        );
        self.run(
            self.defaults
                .and_then(|n| n.child("rPrDefault"))
                .and_then(|n| n.child("rPr")),
            &mut run,
            false,
        );
        for s in self.chain(table) {
            self.run(s.child("rPr"), &mut run, true);
            self.paragraph(s.child("pPr"), &mut paragraph, &mut heading);
        }
        self.paragraph(numbering, &mut paragraph, &mut heading);
        for s in self.chain(explicit.or(self.default_para)) {
            self.run(s.child("rPr"), &mut run, true);
            self.paragraph(s.child("pPr"), &mut paragraph, &mut heading);
        }
        self.paragraph(direct, &mut paragraph, &mut heading);
        (paragraph, run, heading)
    }

    pub(super) fn character(&self, base: &RunStyle, props: Option<Node<'a>>) -> RunStyle {
        let mut run = base.clone();
        let explicit = props
            .and_then(|n| n.child("rStyle"))
            .and_then(Node::value)
            .and_then(|id| self.get(id));
        for s in self.chain(explicit.or(self.default_char)) {
            self.run(s.child("rPr"), &mut run, true);
        }
        self.run(props, &mut run, false);
        run
    }

    fn paragraph(&self, props: Option<Node<'a>>, p: &mut ParagraphStyle, heading: &mut Option<u8>) {
        let Some(props) = props else { return };
        for n in props.children().take(128) {
            match n.name() {
                "jc" => {
                    p.align = match n.value() {
                        Some("center") => Alignment::Center,
                        Some("right" | "end") => Alignment::Right,
                        Some("both" | "distribute") => Alignment::Justified,
                        _ => Alignment::Left,
                    };
                }
                "ind" => {
                    if let Some(v) = num(n.attr("start").or_else(|| n.attr("left"))) {
                        p.left = points(v);
                    }
                    if let Some(v) = num(n.attr("end").or_else(|| n.attr("right"))) {
                        p.right = points(v);
                    }
                    if let Some(v) = num(n.attr("hanging")) {
                        p.first = -points(v);
                    } else if let Some(v) = num(n.attr("firstLine")) {
                        p.first = points(v);
                    }
                }
                "spacing" => {
                    if let Some(v) = num(n.attr("before")) {
                        p.before = points(v).clamp(0.0, 360.0);
                    }
                    if let Some(v) = num(n.attr("after")) {
                        p.after = points(v).clamp(0.0, 360.0);
                    }
                    if let Some(v) = num(n.attr("line")) {
                        let fixed = matches!(n.attr("lineRule"), Some("exact" | "atLeast"));
                        p.line_height = fixed.then(|| points(v).clamp(1.0, 360.0));
                        p.exact_line_height = n.attr("lineRule") == Some("exact");
                        p.line_multiple = (!fixed).then(|| (f64::from(v) / 240.0).clamp(0.25, 8.0));
                    }
                }
                "outlineLvl" => {
                    *heading = num(n.value())
                        .filter(|n| (0..=8).contains(n))
                        .map(|n| n as u8 + 1)
                }
                _ => {}
            }
        }
    }

    fn run(&self, props: Option<Node<'a>>, r: &mut RunStyle, toggles: bool) {
        let Some(props) = props else { return };
        for n in props.children().take(128) {
            let on = !matches!(n.value(), Some("0" | "false" | "off" | "none"));
            let toggle = |field: &mut bool| *field = if toggles { *field ^ on } else { on };
            match n.name() {
                "b" => toggle(&mut r.bold),
                "i" => toggle(&mut r.italic),
                "strike" | "dstrike" => toggle(&mut r.strike),
                "smallCaps" => toggle(&mut r.small_caps),
                "caps" => toggle(&mut r.all_caps),
                "u" => r.underline = on,
                "sz" => {
                    if let Some(size) = num(n.value()) {
                        r.size = (f64::from(size) / 2.0).clamp(1.0, 180.0);
                    }
                }
                "rFonts" => {
                    let themed = |keys: &[&str]| {
                        keys.iter().find_map(|k| {
                            n.attr(k)
                                .and_then(|v| {
                                    self.theme.get(match v {
                                        "majorHAnsi" => "majorAscii",
                                        "minorHAnsi" => "minorAscii",
                                        v => v,
                                    })
                                })
                                .cloned()
                        })
                    };
                    let named = |keys: &[&str]| {
                        keys.iter()
                            .find_map(|k| n.attr(k))
                            .filter(|s| !s.is_empty() && s.len() <= 128)
                            .map(Arc::from)
                    };
                    let font = themed(&["asciiTheme", "hAnsiTheme"])
                        .or_else(|| named(&["ascii", "hAnsi"]))
                        .or_else(|| r.font.clone())
                        .or_else(|| themed(&["eastAsiaTheme", "cstheme"]))
                        .or_else(|| named(&["eastAsia", "cs"]));
                    r.font = font;
                }
                "vertAlign" => {
                    r.script = match n.value() {
                        Some("superscript") => 1,
                        Some("subscript") => -1,
                        _ => 0,
                    }
                }
                "spacing" => {
                    if let Some(v) = num(n.value()) {
                        r.tracking = points(v).clamp(-2.0, 16.0);
                    }
                }
                "color" => {
                    r.color = n
                        .attr("themeColor")
                        .and_then(|v| self.colors.get(v))
                        .copied()
                        .map(|color| adjust(color, n.attr("themeTint"), n.attr("themeShade")))
                        .or_else(|| n.value().and_then(rgb));
                }
                "shd" => r.background = n.attr("fill").and_then(rgb),
                "highlight" => {
                    r.background = match n.value() {
                        Some("black") => Some(0x000000),
                        Some("white") => Some(0xffffff),
                        Some("yellow") => Some(0xffff00),
                        Some("cyan") => Some(0x00ffff),
                        Some("green") => Some(0x00ff00),
                        Some("magenta") => Some(0xff00ff),
                        Some("blue") => Some(0x0000ff),
                        Some("red") => Some(0xff0000),
                        Some("darkYellow") => Some(0x808000),
                        Some("darkCyan") => Some(0x008080),
                        Some("darkGreen") => Some(0x008000),
                        Some("darkMagenta") => Some(0x800080),
                        Some("darkBlue") => Some(0x000080),
                        Some("darkRed") => Some(0x800000),
                        Some("darkGray") => Some(0x808080),
                        Some("lightGray") => Some(0xc0c0c0),
                        _ => None,
                    };
                }
                _ => {}
            }
        }
    }
}

fn rgb(value: &str) -> Option<u32> {
    (value.len() == 6)
        .then(|| u32::from_str_radix(value, 16).ok())
        .flatten()
}

fn adjust(color: u32, tint: Option<&str>, shade: Option<&str>) -> u32 {
    let fraction = |v: Option<&str>| {
        v.and_then(|v| u8::from_str_radix(v, 16).ok())
            .map(u32::from)
    };
    let tint = fraction(tint);
    let shade = fraction(shade);
    [16, 8, 0].into_iter().fold(0, |rgb, shift| {
        let mut value = (color >> shift) & 255;
        if let Some(f) = shade {
            value = value * f / 255;
        }
        if let Some(f) = tint {
            value += (255 - value) * (255 - f) / 255;
        }
        rgb | (value << shift)
    })
}
