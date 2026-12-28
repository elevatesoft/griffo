use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
};

use flate2::{Compression, write::ZlibEncoder};
use hayro::hayro_syntax::{
    Pdf, PdfVersion,
    object::{Name, ObjRef, Object, ObjectIdentifier as Id, String as PdfString},
    reader::{Reader, ReaderExt},
};

use super::SaveError;

mod edits;

type Dict<'a> = BTreeMap<Vec<u8>, Value<'a>>;
type Result<T> = std::result::Result<T, SaveError>;

#[derive(Clone, PartialEq, Eq)]
enum Value<'a> {
    Atom(&'a [u8]),
    Integer(i64),
    Ref(Id),
    Array(Vec<Self>),
    Dict(Dict<'a>),
}

impl Value<'_> {
    fn id(&self) -> Option<Id> {
        match self {
            Self::Ref(id) => Some(*id),
            _ => None,
        }
    }

    fn integer(&self) -> Option<i64> {
        match self {
            Self::Atom(bytes) => std::str::from_utf8(bytes).ok()?.parse().ok(),
            Self::Integer(n) => Some(*n),
            _ => None,
        }
    }

    fn is_name(&self, name: &[u8]) -> bool {
        matches!(self, Self::Atom(bytes) if bytes.strip_prefix(b"/").and_then(Name::new).is_some_and(|n| n.as_ref() == name))
    }

    fn key(&self) -> Option<Vec<u8>> {
        let Self::Atom(bytes) = self else { return None };
        if let Some(name) = bytes.strip_prefix(b"/") {
            return Some(Name::new(name)?.as_ref().to_vec());
        }
        let mut reader = Reader::new(bytes);
        Some(
            reader
                .read_without_context::<PdfString<'_>>()?
                .as_bytes()
                .to_vec(),
        )
    }

    fn refs(&self, pending: &mut Vec<Id>) {
        match self {
            Self::Ref(id) => pending.push(*id),
            Self::Array(values) => values.iter().for_each(|value| value.refs(pending)),
            Self::Dict(dict) => dict.values().for_each(|value| value.refs(pending)),
            _ => {}
        }
    }

    fn write(&self, output: &mut Vec<u8>) -> io::Result<()> {
        match self {
            Self::Atom(value) => output.extend_from_slice(value),
            Self::Integer(value) => write!(output, "{value}")?,
            Self::Ref(id) => write!(output, "{}", ObjRef::from(*id))?,
            Self::Array(values) => {
                output.push(b'[');
                for value in values {
                    value.write(output)?;
                    output.push(b' ');
                }
                output.push(b']');
            }
            Self::Dict(dict) => write_dict(dict, output)?,
        }
        Ok(())
    }
}

fn write_dict(dict: &Dict<'_>, out: &mut Vec<u8>) -> io::Result<()> {
    out.extend_from_slice(b"<<");
    for (key, value) in dict {
        out.push(b'/');
        for &b in key {
            if b.is_ascii_graphic() && !b"#%()/<>[]{}".contains(&b) {
                out.push(b);
            } else {
                write!(out, "#{b:02X}")?;
            }
        }
        out.push(b' ');
        value.write(out)?;
        out.push(b' ');
    }
    out.extend_from_slice(b">>");
    Ok(())
}

fn parse(bytes: &[u8]) -> Result<Value<'_>> {
    let mut reader = Reader::new(bytes);
    let value = read_value(&mut reader, 0).ok_or(SaveError::Damaged)?;
    reader.skip_white_spaces_and_comments();
    if !reader.at_end() {
        return Err(SaveError::Damaged);
    }
    Ok(value)
}

fn read_value<'a>(reader: &mut Reader<'a>, depth: usize) -> Option<Value<'a>> {
    if depth == 128 {
        return None;
    }
    reader.skip_white_spaces_and_comments();
    if reader.forward_tag(b"<<").is_some() {
        let mut dict = Dict::new();
        loop {
            reader.skip_white_spaces_and_comments();
            if reader.forward_tag(b">>").is_some() {
                return Some(Value::Dict(dict));
            }
            let key = reader.read_without_context::<Name<'_>>()?.as_ref().to_vec();
            if dict.insert(key, read_value(reader, depth + 1)?).is_some() {
                return None;
            }
        }
    }
    if reader.forward_tag(b"[").is_some() {
        let mut values = Vec::new();
        loop {
            reader.skip_white_spaces_and_comments();
            if reader.forward_tag(b"]").is_some() {
                return Some(Value::Array(values));
            }
            values.push(read_value(reader, depth + 1)?);
        }
    }
    if let Some(reference) = reader.read_without_context::<ObjRef>() {
        return Some(Value::Ref(reference.into()));
    }
    let tail = reader.clone().tail()?;
    let offset = reader.offset();
    let token = reader.read_without_context::<Object<'_>>()?;
    let bytes = tail.get(..reader.offset().checked_sub(offset)?)?;
    if matches!(token, Object::Null(_)) && bytes != b"null" {
        return None;
    }
    Some(Value::Atom(bytes))
}

struct Node<'a> {
    value: Value<'a>,
    raw: &'a [u8],
    stream: Option<&'a [u8]>,
    changed: bool,
}

struct Graph<'a> {
    nodes: BTreeMap<Id, Node<'a>>,
    trailer: Dict<'a>,
    root: Id,
}

impl<'a> Graph<'a> {
    fn open(pdf: &'a Pdf) -> Result<Self> {
        let xref = pdf.xref();
        let mut trailer = Dict::new();
        let trailing = pdf.data().as_ref().trim_ascii_end();
        if !trailing.ends_with(b"%%EOF") {
            return Err(SaveError::Damaged);
        }
        for raw in xref.raw_trailers().ok_or(SaveError::Damaged)? {
            let Value::Dict(entries) = parse(raw)? else {
                return Err(SaveError::Damaged);
            };
            if entries.contains_key(b"Encrypt".as_slice()) {
                return Err(SaveError::Encrypted);
            }
            let xref_stream = entries
                .get(b"Type".as_slice())
                .is_some_and(|v| v.is_name(b"XRef"));
            for (key, value) in entries {
                if matches!(key.as_slice(), b"Prev" | b"XRefStm" | b"Size")
                    || (xref_stream
                        && matches!(
                            key.as_slice(),
                            b"Type"
                                | b"Length"
                                | b"W"
                                | b"Index"
                                | b"Filter"
                                | b"DecodeParms"
                                | b"F"
                                | b"DP"
                        ))
                {
                    continue;
                }
                trailer.entry(key).or_insert(value);
            }
        }
        let root = trailer
            .get(b"Root".as_slice())
            .and_then(Value::id)
            .ok_or(SaveError::Damaged)?;
        if root != xref.root_id() {
            return Err(SaveError::Damaged);
        }
        let mut nodes = BTreeMap::new();
        let mut pending = Vec::new();
        trailer.values().for_each(|v| v.refs(&mut pending));
        while let Some(id) = pending.pop() {
            if nodes.contains_key(&id) {
                continue;
            }
            if nodes.len() == 1_000_000 {
                return Err(SaveError::Unsupported);
            }
            let (raw, stream) = xref.raw_object(id).ok_or(SaveError::Damaged)?;
            let value = parse(raw)?;
            value.refs(&mut pending);
            nodes.insert(
                id,
                Node {
                    value,
                    raw,
                    stream,
                    changed: false,
                },
            );
        }
        Ok(Self {
            nodes,
            trailer,
            root,
        })
    }

    fn value(&self, id: Id) -> Result<&Value<'a>> {
        Ok(&self.nodes.get(&id).ok_or(SaveError::Damaged)?.value)
    }

    fn resolve<'b>(&'b self, mut value: &'b Value<'a>) -> Result<&'b Value<'a>> {
        for _ in 0..32 {
            let Some(id) = value.id() else {
                return Ok(value);
            };
            value = self.value(id)?;
        }
        Err(SaveError::Damaged)
    }

    fn dict(&self, id: Id) -> Result<&Dict<'a>> {
        let Value::Dict(dict) = self.value(id)? else {
            return Err(SaveError::Damaged);
        };
        Ok(dict)
    }

    fn set(&mut self, id: Id, value: Value<'a>) -> Result<()> {
        let node = self.nodes.get_mut(&id).ok_or(SaveError::Damaged)?;
        if node.value != value {
            node.value = value;
            node.changed = true;
        }
        Ok(())
    }

    fn reachable(&self, forbidden: &BTreeSet<Id>) -> Result<BTreeSet<Id>> {
        let mut seen = BTreeSet::new();
        let mut pending = Vec::new();
        self.trailer.values().for_each(|v| v.refs(&mut pending));
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            if forbidden.contains(&id) {
                return Err(SaveError::PageReferences);
            }
            self.value(id)?.refs(&mut pending);
        }
        Ok(seen)
    }
}

pub(super) fn delete(pdf: &Pdf, keep: &[usize]) -> Result<Vec<u8>> {
    let mut graph = Graph::open(pdf)?;
    let forbidden = edits::delete_pages(&mut graph, keep, pdf.pages().len())?;
    let reachable = graph.reachable(&forbidden)?;
    emit(&graph, &reachable, pdf.version()).map_err(SaveError::Io)
}

fn emit(graph: &Graph<'_>, reachable: &BTreeSet<Id>, version: PdfVersion) -> io::Result<Vec<u8>> {
    let version = match version {
        PdfVersion::Pdf20 => "2.0",
        PdfVersion::Pdf17 => "1.7",
        PdfVersion::Pdf16 => "1.6",
        _ => "1.5",
    };
    let mut out = format!("%PDF-{version}\n").into_bytes();
    out.extend_from_slice(b"%\x80\x81\x82\x83\n");
    let mut next = reachable.iter().next_back().map_or(1, |id| id.obj_number);
    let mut index = BTreeMap::from([(0, (0u8, 0u32, 65535u16))]);
    let mut packed = Vec::new();
    for &id in reachable {
        let node = &graph.nodes[&id];
        let mut changed = Vec::new();
        let body = if node.changed {
            node.value.write(&mut changed)?;
            changed.as_slice()
        } else {
            node.raw
        };
        if id.gen_number == 0 && node.stream.is_none() && body.len() <= 32 * 1024 {
            packed.push((id.obj_number, body.to_vec()));
            if packed.len() == 256 {
                flush_objects(&mut packed, &mut next, &mut index, &mut out)?;
            }
        } else {
            let generation = u16::try_from(id.gen_number).map_err(io::Error::other)?;
            index.insert(id.obj_number, (1, offset(&out)?, generation));
            writeln!(out, "{} {} obj", id.obj_number, id.gen_number)?;
            out.extend_from_slice(body);
            if let Some(payload) = node.stream {
                out.extend_from_slice(b"\nstream\n");
                out.extend_from_slice(payload);
                out.extend_from_slice(b"\nendstream");
            }
            out.extend_from_slice(b"\nendobj\n");
        }
    }
    flush_objects(&mut packed, &mut next, &mut index, &mut out)?;
    let xref_id = advance(&mut next)?;
    let start = offset(&out)?;
    index.insert(xref_id, (1, start, 0));
    let mut ranges = Vec::<(u32, u32)>::new();
    let mut xref = Vec::with_capacity(index.len() * 7);
    for (number, (kind, a, b)) in index {
        if let Some((_, count)) = ranges.last_mut().filter(|(s, n)| *s + *n == number) {
            *count += 1;
        } else {
            ranges.push((number, 1));
        }
        xref.push(kind);
        xref.extend(a.to_be_bytes());
        xref.extend(b.to_be_bytes());
    }
    let xref = deflate(&xref)?;
    write!(
        out,
        "{xref_id} 0 obj\n<< /Type /XRef /W [1 4 2] /Size {} /Index [",
        advance(&mut next)?
    )?;
    for (start, count) in ranges {
        write!(out, "{start} {count} ")?;
    }
    write!(out, "] /Filter /FlateDecode /Length {} ", xref.len())?;
    let mut trailer = Vec::new();
    write_dict(&graph.trailer, &mut trailer)?;
    out.extend_from_slice(&trailer[2..trailer.len() - 2]);
    out.extend_from_slice(b">>\nstream\n");
    out.extend(xref);
    write!(out, "\nendstream\nendobj\nstartxref\n{start}\n%%EOF\n")?;
    Ok(out)
}

type Index = BTreeMap<u32, (u8, u32, u16)>;

fn flush_objects(
    packed: &mut Vec<(u32, Vec<u8>)>,
    next: &mut u32,
    index: &mut Index,
    out: &mut Vec<u8>,
) -> io::Result<()> {
    if packed.is_empty() {
        return Ok(());
    }
    let id = advance(next)?;
    let count = packed.len();
    let mut header = Vec::new();
    let mut bodies = Vec::new();
    for (slot, (number, body)) in packed.drain(..).enumerate() {
        index.insert(number, (2, id, slot as u16));
        write!(header, "{number} {} ", bodies.len())?;
        bodies.extend(body);
        bodies.push(b'\n');
    }
    let first = header.len();
    header.extend(bodies);
    let data = deflate(&header)?;
    index.insert(id, (1, offset(out)?, 0));
    write!(
        out,
        "{id} 0 obj\n<< /Type /ObjStm /N {count} /First {first} /Filter /FlateDecode /Length {} >>\nstream\n",
        data.len()
    )?;
    out.extend(data);
    out.extend_from_slice(b"\nendstream\nendobj\n");
    Ok(())
}

fn advance(number: &mut u32) -> io::Result<u32> {
    *number = number
        .checked_add(1)
        .ok_or_else(|| io::Error::other("PDF object number overflow"))?;
    Ok(*number)
}

fn offset(out: &[u8]) -> io::Result<u32> {
    u32::try_from(out.len()).map_err(io::Error::other)
}

fn deflate(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let mut compressed = ZlibEncoder::new(Vec::new(), Compression::best());
    compressed.write_all(bytes)?;
    compressed.finish()
}
