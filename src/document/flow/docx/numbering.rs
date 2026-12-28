use std::collections::HashMap;

use super::{Node, num, styles::Styles};

#[derive(Default)]
pub(super) struct Numbering<'a> {
    abstracts: HashMap<i32, [Option<Node<'a>>; 9]>,
    instances: HashMap<i32, Instance<'a>>,
    counters: HashMap<i32, [Option<i32>; 9]>,
}

struct Instance<'a> {
    abstract_id: i32,
    overrides: [Option<Node<'a>>; 9],
}

impl<'a> Numbering<'a> {
    pub(super) fn new(root: Option<Node<'a>>) -> Self {
        let mut this = Self::default();
        if let Some(root) = root {
            for n in root.children().take(8192) {
                match n.name() {
                    "abstractNum" => {
                        if let Some(id) = num(n.attr("abstractNumId")) {
                            this.abstracts.insert(id, levels(n, "lvl"));
                        }
                    }
                    "num" => {
                        if let (Some(id), Some(abstract_id)) = (
                            num(n.attr("numId")),
                            num(n.child("abstractNumId").and_then(Node::value)),
                        ) {
                            this.instances.insert(
                                id,
                                Instance {
                                    abstract_id,
                                    overrides: levels(n, "lvlOverride"),
                                },
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
        this
    }

    pub(super) fn membership(
        props: Option<Node<'a>>,
        style: Option<Node<'a>>,
        styles: &Styles<'a>,
    ) -> Option<(i32, usize)> {
        let mut id = None;
        let mut level = None;
        for n in styles
            .chain(style)
            .filter_map(|n| n.child("pPr"))
            .chain(props)
        {
            if let Some(list) = n.child("numPr") {
                id = num(list.child("numId").and_then(Node::value)).or(id);
                level = num(list.child("ilvl").and_then(Node::value)).or(level);
            }
        }
        Some((
            id.filter(|&i| i > 0)?,
            level.unwrap_or(0).clamp(0, 8) as usize,
        ))
    }

    fn level(&self, id: i32, level: usize) -> Option<Node<'a>> {
        let inst = self.instances.get(&id)?;
        inst.overrides[level]
            .and_then(|n| n.child("lvl"))
            .or_else(|| self.abstracts.get(&inst.abstract_id)?[level])
    }

    fn start(&self, id: i32, level: usize) -> i32 {
        self.instances
            .get(&id)
            .and_then(|i| i.overrides[level])
            .and_then(|n| n.child("startOverride"))
            .and_then(Node::value)
            .and_then(|v| num(Some(v)))
            .or_else(|| num(self.level(id, level)?.child("start")?.value()))
            .unwrap_or(1)
            .clamp(-100_000, 100_000)
    }

    pub(super) fn marker(&mut self, id: i32, level: usize) -> (Option<String>, Option<Node<'a>>) {
        let Some(n) = self.level(id, level) else {
            return (Some("•\t".into()), None);
        };
        let mut counts = self.counters.get(&id).copied().unwrap_or_default();
        counts[level] =
            Some(counts[level].map_or_else(|| self.start(id, level), |v| v.saturating_add(1)));
        for (i, count) in counts.iter_mut().enumerate().skip(level + 1) {
            let restart = self
                .level(id, i)
                .and_then(|l| num(l.child("lvlRestart")?.value()))
                .unwrap_or(i as i32);
            if restart > 0 && level < restart as usize {
                *count = None;
            }
        }
        self.counters.insert(id, counts);
        let format = |i| {
            self.level(id, i)
                .and_then(|l| l.child("numFmt"))
                .and_then(Node::value)
                .unwrap_or("decimal")
        };
        let kind = format(level);
        let props = n.child("pPr");
        if kind == "none" {
            return (None, props);
        }
        let template = n
            .child("lvlText")
            .and_then(Node::value)
            .unwrap_or(if kind == "bullet" { "•" } else { "%1." });
        let template = quick_xml::escape::unescape(template).unwrap_or_default();
        let mut chars = template.chars().take(96).peekable();
        let mut result = String::new();
        while let Some(c) = chars.next() {
            if c == '%'
                && let Some(i) = chars
                    .peek()
                    .and_then(|c| c.to_digit(10))
                    .filter(|&i| i >= 1)
            {
                let i = (i - 1) as usize;
                chars.next();
                let kind = if n.child("isLgl").is_some() {
                    "decimal"
                } else {
                    format(i)
                };
                result.push_str(&label(counts[i].unwrap_or_else(|| self.start(id, i)), kind));
                continue;
            }
            result.push(match c {
                '\u{f0b7}' => '•',
                '\u{f0a7}' => '▪',
                '\u{f0d8}' => '➢',
                '\u{e000}'..='\u{f8ff}' if kind == "bullet" => '•',
                c => c,
            });
        }
        result.push_str(match n.child("suff").and_then(Node::value) {
            Some("nothing") => "",
            Some("space") => " ",
            _ => "\t",
        });
        (Some(result), props)
    }
}

fn levels<'a>(n: Node<'a>, tag: &str) -> [Option<Node<'a>>; 9] {
    let mut result = [None; 9];
    for child in n.children().filter(|n| n.name() == tag).take(32) {
        if let Some(i) = num(child.attr("ilvl")).filter(|n| (0..9).contains(n)) {
            result[i as usize] = Some(child);
        }
    }
    result
}

pub(in crate::document::flow) fn label(mut n: i32, kind: &str) -> String {
    match kind {
        "decimalZero" => format!("{n:02}"),
        "lowerLetter" | "upperLetter" if (1..=780).contains(&n) => {
            let base = if kind == "lowerLetter" { b'a' } else { b'A' };
            let count = (n - 1) / 26 + 1;
            char::from(base + ((n - 1) % 26) as u8)
                .to_string()
                .repeat(count as usize)
        }
        "lowerRoman" | "upperRoman" if (1..=3999).contains(&n) => {
            let mut text = String::new();
            for (v, digit) in [
                (1000, "M"),
                (900, "CM"),
                (500, "D"),
                (400, "CD"),
                (100, "C"),
                (90, "XC"),
                (50, "L"),
                (40, "XL"),
                (10, "X"),
                (9, "IX"),
                (5, "V"),
                (4, "IV"),
                (1, "I"),
            ] {
                while n >= v {
                    n -= v;
                    text.push_str(digit);
                }
            }
            if kind == "lowerRoman" {
                text.make_ascii_lowercase();
            }
            text
        }
        _ => n.to_string(),
    }
}
