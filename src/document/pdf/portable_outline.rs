use std::collections::{HashMap, HashSet};

use hayro::hayro_syntax::{
    Pdf,
    object::{Array, Dict, MaybeRef, Name, Number, Object, ObjectIdentifier, String as PdfString},
};

use super::OutlineEntry;

const MAX_DEPTH: usize = 32;
const MAX_ENTRIES: usize = 20_000;

pub(super) fn read(pdf: &Pdf) -> Vec<OutlineEntry> {
    inspect(pdf).0
}

pub(super) fn inspect(pdf: &Pdf) -> (Vec<OutlineEntry>, bool) {
    let Some(targets) = Destinations::new(pdf) else {
        return (Vec::new(), false);
    };
    let Some(outline) = targets.root.get::<Dict<'_>>(b"Outlines") else {
        return (Vec::new(), !targets.root.contains_key(b"Outlines"));
    };
    let mut reader = Reader {
        targets,
        seen: HashSet::new(),
        remaining: MAX_ENTRIES,
        entries: Vec::new(),
        complete: true,
    };
    reader.walk(&outline, 0);
    (reader.entries, reader.complete)
}

struct Reader<'a> {
    targets: Destinations<'a>,
    seen: HashSet<ObjectIdentifier>,
    remaining: usize,
    entries: Vec<OutlineEntry>,
    complete: bool,
}

impl Reader<'_> {
    fn walk(&mut self, parent: &Dict<'_>, depth: usize) {
        if !parent.contains_key(b"First") {
            return;
        }
        if depth == MAX_DEPTH {
            self.complete = false;
            return;
        }
        let mut current = parent;
        let mut key = b"First".as_slice();
        let mut owned;
        while current.contains_key(key) {
            let Some(reference) = current.get_ref(key) else {
                self.complete = false;
                break;
            };
            if self.remaining == 0 || !self.seen.insert(reference.into()) {
                self.complete = false;
                break;
            }
            let Some(item) = current.get::<Dict<'_>>(key) else {
                self.complete = false;
                break;
            };
            self.remaining -= 1;
            if let Some(title) = item.get::<PdfString<'_>>(b"Title")
                && title.len() <= 16 * 1024
            {
                let title = decode_title(&title);
                let page = self.targets.local(&item);
                self.complete &=
                    page.is_ok() && !title.trim().is_empty() && !title.contains('\u{fffd}');
                if !title.trim().is_empty() {
                    self.entries.push(OutlineEntry {
                        title,
                        page: page.ok().flatten().map(|target| target.page),
                        depth,
                    });
                }
            } else {
                self.complete = false;
            }
            self.walk(&item, depth + 1);
            owned = item;
            current = &owned;
            key = b"Next";
        }
    }
}

pub(super) struct Destinations<'a> {
    root: Dict<'a>,
    pages: HashMap<ObjectIdentifier, usize>,
    named: Option<Names>,
}

#[derive(Default)]
struct Names {
    targets: HashMap<Vec<u8>, Target>,
    invalid: bool,
}

#[derive(Clone)]
pub(super) struct Target {
    pub page: usize,
    mode: Vec<u8>,
    point: [Option<Number>; 4],
}

impl Target {
    pub(super) fn same_view(&self, other: &Self) -> bool {
        self.mode == other.mode && self.point == other.point
    }
}

impl<'a> Destinations<'a> {
    pub(super) fn new(pdf: &'a Pdf) -> Option<Self> {
        let xref = pdf.xref();
        let root = xref.get::<Dict<'_>>(xref.root_id())?;
        let pages = pdf
            .pages()
            .iter()
            .enumerate()
            .filter_map(|(index, page)| Some((page.raw().obj_id()?, index)))
            .collect();
        Some(Self {
            root,
            pages,
            named: None,
        })
    }

    pub(super) fn local(&mut self, item: &Dict<'_>) -> Result<Option<Target>, ()> {
        if item.contains_key(b"A") && item.contains_key(b"Dest") {
            return Err(());
        }
        let dest = if item.contains_key(b"Dest") {
            item.get::<Object<'_>>(b"Dest").ok_or(())?
        } else if item.contains_key(b"A") {
            let action = item.get::<Dict<'_>>(b"A").ok_or(())?;
            if action.contains_key(b"Next")
                || action.get::<Name<'_>>(b"S").as_deref() != Some(b"GoTo")
            {
                return Err(());
            }
            action.get::<Object<'_>>(b"D").ok_or(())?
        } else {
            return Ok(None);
        };
        self.resolve(dest).map(Some).ok_or(())
    }

    fn resolve(&mut self, destination: Object<'_>) -> Option<Target> {
        let name: &[u8] = match &destination {
            Object::Name(name) => {
                let dests = self.root.get::<Dict<'_>>(b"Dests")?;
                return page_for(dests.get::<Object<'_>>(name.as_ref())?, &self.pages);
            }
            Object::String(name) => name.as_bytes(),
            _ => return page_for(destination, &self.pages),
        };
        self.named
            .get_or_insert_with(|| {
                let mut indexed = Names::default();
                if let Some(tree) = self
                    .root
                    .get::<Dict<'_>>(b"Names")
                    .and_then(|names| names.get::<Dict<'_>>(b"Dests"))
                {
                    let mut remaining = MAX_ENTRIES;
                    indexed.invalid =
                        index_names(&tree, 0, &mut remaining, &self.pages, &mut indexed.targets)
                            .is_none();
                }
                indexed
            })
            .get(name)
    }
}

impl Names {
    fn get(&self, name: &[u8]) -> Option<Target> {
        if self.invalid {
            return None;
        }
        self.targets.get(name).cloned()
    }
}

fn index_names(
    tree: &Dict<'_>,
    depth: usize,
    remaining: &mut usize,
    pages: &HashMap<ObjectIdentifier, usize>,
    indexed: &mut HashMap<Vec<u8>, Target>,
) -> Option<()> {
    if depth == MAX_DEPTH || *remaining == 0 {
        return None;
    }
    *remaining -= 1;
    if tree.contains_key(b"Names") {
        let names = tree.get::<Array<'_>>(b"Names")?;
        let mut pairs = names.iter::<Object<'_>>();
        let mut count = 0;
        while let Some(key) = pairs.next() {
            *remaining = remaining.checked_sub(1)?;
            count += 2;
            let key = key.into_string()?;
            let target = page_for(pairs.next()?, pages)?;
            if key.len() > 4096 || indexed.insert(key.as_bytes().to_owned(), target).is_some() {
                return None;
            }
        }
        if count != names.raw_iter().count() {
            return None;
        }
    }
    if tree.contains_key(b"Kids") {
        let kids = tree.get::<Array<'_>>(b"Kids")?;
        let mut count = 0;
        for kid in kids.iter::<Dict<'_>>() {
            count += 1;
            index_names(&kid, depth + 1, remaining, pages, indexed)?;
        }
        if count != kids.raw_iter().count() {
            return None;
        }
    }
    Some(())
}

fn page_for(target: Object<'_>, pages: &HashMap<ObjectIdentifier, usize>) -> Option<Target> {
    let array = match target {
        Object::Array(array) => array,
        Object::Dict(dict) => dict.get::<Array<'_>>(b"D")?,
        _ => return None,
    };
    let mut operands = array.raw_iter();
    let page = *pages.get(&operands.next()?.as_obj_ref()?.into())?;
    let MaybeRef::NotRef(Object::Name(mode)) = operands.next()? else {
        return None;
    };
    let count = match mode.as_ref() {
        b"Fit" | b"FitB" => 0,
        b"FitH" | b"FitV" | b"FitBH" | b"FitBV" => 1,
        b"XYZ" => 3,
        b"FitR" => 4,
        _ => return None,
    };
    let mut point = [None; 4];
    for coordinate in &mut point[..count] {
        *coordinate = match operands.next()? {
            MaybeRef::NotRef(Object::Number(number)) if number.as_f64().is_finite() => Some(number),
            MaybeRef::NotRef(Object::Null(_)) if mode.as_ref() != b"FitR" => None,
            _ => return None,
        };
    }
    if operands.next().is_some() || array.data().len() > 4096 {
        return None;
    }
    Some(Target {
        page,
        mode: mode.as_ref().to_owned(),
        point,
    })
}

fn decode_title(bytes: &[u8]) -> String {
    if let Some(utf16) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return String::from_utf16_lossy(
            &utf16
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_be_bytes)
                .collect::<Vec<_>>(),
        );
    }
    if let Some(utf8) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(utf8).into_owned();
    }
    const LOW: [char; 8] = ['˘', 'ˇ', 'ˆ', '˙', '˝', '˛', '˚', '˜'];
    const HIGH: [char; 31] = [
        '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘', '’', '‚',
        '™', 'ﬁ', 'ﬂ', 'Ł', 'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž',
    ];
    bytes
        .iter()
        .map(|&b| match b {
            0x18..=0x1f => LOW[usize::from(b - 0x18)],
            0x80..=0x9e => HIGH[usize::from(b - 0x80)],
            0xa0 => '€',
            0x7f | 0x9f | 0xad => '\u{fffd}',
            _ => char::from(b),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_resolves_local_destinations_and_stops_at_cycles() {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R /Outlines 5 0 R /Names << /Dests 10 0 R >> /Dests << /old [3 0 R /Fit] >> >>",
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>",
            "<< /Type /Outlines /First 6 0 R >>",
            "<< /Title (One) /Dest /old /First 7 0 R /Next 8 0 R >>",
            "<< /Title <FEFF00630061006600E9> /Dest (two) >>",
            "<< /Title (External) /A << /S /GoToR /D [0 /Fit] >> /Next 9 0 R >>",
            "<< /Title (Action) /A << /S /GoTo /D [4 0 R /Fit] >> /Next 6 0 R >>",
            "<< /Kids [11 0 R] >>",
            "<< /Names [(two) << /D [4 0 R /Fit] >>] >>",
        ];
        let mut bytes = String::from("%PDF-1.7\n");
        let mut offsets = String::from("0000000000 65535 f \n");
        for (i, object) in objects.iter().enumerate() {
            offsets += &format!("{:010} 00000 n \n", bytes.len());
            bytes += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
        }
        let start = bytes.len();
        bytes += &format!(
            "xref\n0 12\n{offsets}trailer\n<< /Size 12 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n"
        );
        let doc = Pdf::new(bytes.into_bytes()).unwrap();
        let outline = read(&doc);
        let rows = outline
            .iter()
            .map(|row| (row.title.as_str(), row.page, row.depth))
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            [
                ("One", Some(0), 0),
                ("café", Some(1), 1),
                ("External", None, 0),
                ("Action", Some(1), 0),
            ]
        );
        assert_eq!(decode_title(b"cafe\x80"), "cafe•");
    }
}
