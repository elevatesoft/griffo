use std::{borrow::Cow, iter::successors};

use quick_xml::{
    Reader,
    escape::unescape,
    events::{Event, attributes::Attributes},
};

use super::super::{MAX_DEPTH, OpenError};

const MAX_NODES: usize = 900_000;
const PREVIEW_TARGET_BYTES: usize = 72 * 1024;
const PREVIEW_SCAN_LIMIT: usize = 512 * 1024;

struct Element<'a> {
    tag: &'a str,
    name_len: usize,
    text: &'a str,
    end: u32,
    span: u32,
}

pub(in crate::document::flow) struct Xml<'a>(Vec<Element<'a>>);

#[derive(Clone, Copy)]
pub(in crate::document::flow) struct Node<'a> {
    elements: &'a [Element<'a>],
    index: usize,
}

impl<'a> Xml<'a> {
    pub(in crate::document::flow) fn parse(source: &'a str) -> Result<Self, OpenError> {
        Self::read(source, false, false)?.ok_or(OpenError::Damaged)
    }

    pub(in crate::document::flow) fn mixed(source: &'a str) -> Result<Self, OpenError> {
        Self::read(source, false, true)?.ok_or(OpenError::Damaged)
    }

    pub(super) fn prefix(source: &'a str) -> Result<Option<Self>, OpenError> {
        Self::read(source, true, false)
    }

    fn read(source: &'a str, prefix: bool, mixed: bool) -> Result<Option<Self>, OpenError> {
        let source = source.strip_prefix('\u{feff}').unwrap_or(source);
        let mut r = Reader::from_str(source);
        let mut elements: Vec<Element<'a>> = Vec::new();
        let mut stack = Vec::<(usize, usize)>::new();
        loop {
            let from = r.buffer_position() as usize;
            if prefix && from > PREVIEW_SCAN_LIMIT {
                return Ok(None);
            }
            match r.read_event().map_err(|_| OpenError::Damaged)? {
                Event::Start(e) | Event::Empty(e) => {
                    let to = r.buffer_position() as usize;
                    let empty = source.as_bytes().get(to.saturating_sub(2)) == Some(&b'/');
                    if stack.len() >= MAX_DEPTH || elements.len() >= MAX_NODES {
                        return Err(OpenError::TooLarge);
                    }
                    if stack.is_empty() && !elements.is_empty() {
                        return Err(OpenError::Damaged);
                    }
                    let index = elements.len();
                    let tag = source
                        .get(from + 1..to - if empty { 2 } else { 1 })
                        .ok_or(OpenError::Damaged)?;
                    for (i, attr) in e.attributes().enumerate() {
                        if i == 256 {
                            return Err(OpenError::TooLarge);
                        }
                        attr.map_err(|_| OpenError::Damaged)?;
                    }
                    elements.push(Element {
                        tag,
                        name_len: e.name().as_ref().len(),
                        text: "",
                        end: (index + 1) as u32,
                        span: (to - from - 1) as u32,
                    });
                    if !empty {
                        stack.push((index, to));
                    }
                }
                Event::End(_) => {
                    let (index, to) = stack.pop().ok_or(OpenError::Damaged)?;
                    let end = elements.len();
                    let e = &mut elements[index];
                    let name = local(&e.tag[..e.name_len]);
                    if mixed || index + 1 == end && matches!(name, "t" | "instrText" | "delText") {
                        e.text = source.get(to..from).ok_or(OpenError::Damaged)?;
                    }
                    if mixed {
                        e.span = (r.buffer_position() as usize - (to - 1 - e.tag.len())) as u32;
                    }
                    e.end = end as u32;
                    if prefix
                        && from >= PREVIEW_TARGET_BYTES
                        && let [(root, _), (body, _)] = stack.as_slice()
                        && local(&elements[*root].tag[..elements[*root].name_len]) == "document"
                        && local(&elements[*body].tag[..elements[*body].name_len]) == "body"
                    {
                        elements[*root].end = end as u32;
                        elements[*body].end = end as u32;
                        return Ok(Some(Self(elements)));
                    }
                }
                Event::DocType(_) => return Err(OpenError::Damaged),
                Event::Text(e) if stack.is_empty() && !e.iter().all(u8::is_ascii_whitespace) => {
                    return Err(OpenError::Damaged);
                }
                Event::GeneralRef(e) => {
                    if stack.is_empty()
                        || (e
                            .resolve_char_ref()
                            .map_err(|_| OpenError::Damaged)?
                            .is_none()
                            && !matches!(&*e, b"amp" | b"apos" | b"gt" | b"lt" | b"quot"))
                    {
                        return Err(OpenError::Damaged);
                    }
                }
                Event::Eof if stack.is_empty() && !elements.is_empty() => {
                    return Ok(Some(Self(elements)));
                }
                Event::Eof => return Err(OpenError::Damaged),
                _ => {}
            }
        }
    }

    pub(in crate::document::flow) fn root(&self) -> Node<'_> {
        Node {
            elements: &self.0,
            index: 0,
        }
    }
}

impl<'a> Node<'a> {
    fn element(self) -> &'a Element<'a> {
        &self.elements[self.index]
    }

    pub(in crate::document::flow) fn name(self) -> &'a str {
        let e = self.element();
        local(&e.tag[..e.name_len])
    }

    pub(in crate::document::flow) fn attr(self, name: &str) -> Option<&'a str> {
        let e = self.element();
        Attributes::new(e.tag, e.name_len)
            .with_checks(false)
            .find_map(|a| {
                let a = a.ok()?;
                let key = std::str::from_utf8(a.key.as_ref()).ok()?;
                let matches = if name.contains(':') {
                    key == name
                } else {
                    local(key) == name
                };
                match a.value {
                    Cow::Borrowed(value) if matches => std::str::from_utf8(value).ok(),
                    _ => None,
                }
            })
    }

    pub(super) fn value(self) -> Option<&'a str> {
        self.attr("val")
    }

    pub(super) fn text(self) -> Cow<'a, str> {
        let text = self.element().text;
        if let Some(inner) = text
            .strip_prefix("<![CDATA[")
            .and_then(|s| s.strip_suffix("]]>"))
        {
            return Cow::Borrowed(inner);
        }
        if text.contains('<') {
            return Cow::Borrowed("");
        }
        unescape(text).unwrap_or(Cow::Borrowed(""))
    }

    pub(in crate::document::flow) fn children(self) -> impl Iterator<Item = Self> {
        let end = self.element().end as usize;
        successors(
            (self.index + 1 < end).then_some(self.index + 1),
            move |&i| {
                let next = self.elements[i].end as usize;
                (next < end).then_some(next)
            },
        )
        .map(move |index| Self { index, ..self })
    }

    pub(in crate::document::flow) fn child(self, name: &str) -> Option<Self> {
        self.children().find(|x| x.name() == name)
    }

    pub(in crate::document::flow) fn descendants(self) -> impl Iterator<Item = Self> {
        (self.index + 1..self.element().end as usize).map(move |index| Self { index, ..self })
    }

    pub(in crate::document::flow) fn mixed_children(
        self,
    ) -> impl Iterator<Item = (&'a str, Option<Self>)> {
        let raw = self.element().text;
        let mut at = 0;
        self.children()
            .map(Some)
            .chain(std::iter::once(None))
            .map(move |child| {
                if let Some(child) = child {
                    let e = child.element();
                    let tag = e.tag.as_ptr() as usize - raw.as_ptr() as usize;
                    let text = &raw[at..tag - 1];
                    at = tag + e.span as usize;
                    (text, Some(child))
                } else {
                    (&raw[at..], None)
                }
            })
    }
}

fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}
