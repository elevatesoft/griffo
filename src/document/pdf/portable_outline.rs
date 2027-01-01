use std::collections::{HashMap, HashSet};

use hayro::hayro_syntax::{
    Pdf,
    object::{Array, Dict, MaybeRef, Name, Number, Object, ObjectIdentifier, String as PdfString},
    reader::{Reader as SyntaxReader, ReaderExt},
    xref::XRef,
};

use super::OutlineEntry;

const MAX_DEPTH: usize = 32;
const MAX_ENTRIES: usize = 20_000;
const MAX_DISPLAY_NAMES: usize = 100_000;
const MAX_NAME_BYTES: usize = 16 * 1024 * 1024;

pub(super) fn read(pdf: &Pdf) -> Vec<OutlineEntry> {
    let (entries, _) = inspect_with(pdf, false);
    entries.into_iter().map(|(entry, _)| entry).collect()
}

type WebAddress = Option<Vec<u8>>;

pub(super) fn inspect(pdf: &Pdf) -> (Vec<(OutlineEntry, WebAddress)>, bool) {
    inspect_with(pdf, true)
}

fn inspect_with(pdf: &Pdf, strict: bool) -> (Vec<(OutlineEntry, WebAddress)>, bool) {
    let Some(targets) = Destinations::with_policy(pdf, strict) else {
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
    entries: Vec<(OutlineEntry, WebAddress)>,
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
                let address = web_address(&item);
                let page = self.targets.local(&item);
                self.complete &= (page.is_ok() || address.is_some())
                    && !title.trim().is_empty()
                    && !title.contains('\u{fffd}');
                if !title.trim().is_empty() {
                    let page = page.ok().flatten().map(|target| target.page);
                    self.entries
                        .push((OutlineEntry { title, page, depth }, address));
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

fn web_address(item: &Dict<'_>) -> WebAddress {
    let action = item.get::<Dict<'_>>(b"A")?;
    let keys = 2 + usize::from(action.contains_key(b"Type"));
    if item.contains_key(b"Dest")
        || action.len() != keys
        || action.get::<Name<'_>>(b"S").as_deref() != Some(b"URI")
        || keys == 3 && action.get::<Name<'_>>(b"Type").as_deref() != Some(b"Action")
    {
        return None;
    }
    Some(action.get::<PdfString<'_>>(b"URI")?.as_bytes().to_vec())
}

pub(super) struct Destinations<'a> {
    xref: &'a XRef,
    root: Dict<'a>,
    pages: HashMap<ObjectIdentifier, usize>,
    page_count: usize,
    named: Option<Names>,
    strict: bool,
}

struct Names {
    targets: HashMap<Vec<u8>, Option<Target>>,
    seen: HashSet<ObjectIdentifier>,
    remaining: usize,
    bytes: usize,
    incomplete: bool,
}

#[derive(Clone)]
pub(super) struct Target {
    pub page: usize,
    view: Option<View>,
}

#[derive(Clone, PartialEq)]
struct View {
    mode: Vec<u8>,
    point: [Option<Number>; 4],
}

impl Target {
    pub(super) fn same_view(&self, other: &Self) -> bool {
        self.view.is_some() && self.view == other.view
    }
}

impl<'a> Destinations<'a> {
    pub(super) fn new(pdf: &'a Pdf) -> Option<Self> {
        Self::with_policy(pdf, true)
    }

    fn with_policy(pdf: &'a Pdf, strict: bool) -> Option<Self> {
        let xref = pdf.xref();
        let root = xref.get::<Dict<'_>>(xref.root_id())?;
        let pages = pdf
            .pages()
            .iter()
            .enumerate()
            .filter_map(|(index, page)| Some((page.raw().obj_id()?, index)))
            .collect();
        Some(Self {
            xref,
            root,
            pages,
            page_count: pdf.pages().len(),
            named: None,
            strict,
        })
    }

    pub(super) fn local(&mut self, item: &Dict<'_>) -> Result<Option<Target>, ()> {
        if self.strict && item.contains_key(b"A") && item.contains_key(b"Dest") {
            return Err(());
        }
        let dest = if item.contains_key(b"Dest") {
            item.get::<Object<'_>>(b"Dest").ok_or(())?
        } else if item.contains_key(b"A") {
            let action = item.get::<Dict<'_>>(b"A").ok_or(())?;
            if self.strict && action.contains_key(b"Next")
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
                return self.page_for(dests.get::<Object<'_>>(name.as_ref())?);
            }
            Object::String(name) => name.as_bytes(),
            _ => return self.page_for(destination),
        };
        if self.named.is_none() {
            let mut indexed = Names {
                targets: HashMap::new(),
                seen: HashSet::new(),
                remaining: if self.strict {
                    MAX_ENTRIES
                } else {
                    MAX_DISPLAY_NAMES
                },
                bytes: MAX_NAME_BYTES,
                incomplete: false,
            };
            if let Some(tree) = self
                .root
                .get::<Dict<'_>>(b"Names")
                .and_then(|names| names.get::<Dict<'_>>(b"Dests"))
                && !self.index_names(&tree, 0, &mut indexed)
            {
                indexed.targets.clear();
            }
            self.named = Some(indexed);
        }
        let indexed = self.named.as_ref()?;
        if self.strict && indexed.incomplete {
            return None;
        }
        indexed.targets.get(name)?.clone()
    }

    fn resolve_raw<'b>(&'b self, value: MaybeRef<Object<'b>>) -> Option<Object<'b>> {
        match value {
            MaybeRef::Ref(reference) => self.xref.get(reference.into()),
            MaybeRef::NotRef(value) => Some(value),
        }
    }

    fn index_names(&self, tree: &Dict<'_>, depth: usize, indexed: &mut Names) -> bool {
        if depth == MAX_DEPTH {
            indexed.incomplete = true;
            return true;
        }
        if !indexed.spend() {
            return false;
        }
        if let Some(names) = tree.get::<Array<'_>>(b"Names") {
            let mut pairs = names.raw_iter();
            let mut count = 0;
            while let Some(key) = pairs.next() {
                if !indexed.spend() {
                    return false;
                }
                let Some(value) = pairs.next() else {
                    indexed.incomplete = true;
                    break;
                };
                count += 2;
                let Some(key) = self.resolve_raw(key).and_then(Object::into_string) else {
                    indexed.incomplete = true;
                    continue;
                };
                if key.len() > 4096 {
                    indexed.incomplete = true;
                    continue;
                }
                let Some(bytes) = indexed.bytes.checked_sub(key.len()) else {
                    return false;
                };
                indexed.bytes = bytes;
                let target = self
                    .resolve_raw(value)
                    .and_then(|value| self.page_for(value));
                indexed.incomplete |= target.is_none();
                match indexed.targets.entry(key.as_bytes().to_owned()) {
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(target);
                    }
                    std::collections::hash_map::Entry::Occupied(mut entry) => {
                        indexed.incomplete = true;
                        entry.insert(None);
                    }
                }
            }
            indexed.incomplete |= self.strict && array_len(&names) != Some(count);
        } else {
            indexed.incomplete |= tree.contains_key(b"Names");
        }
        if let Some(kids) = tree.get::<Array<'_>>(b"Kids") {
            let mut count = 0;
            for kid in kids.raw_iter() {
                if !indexed.spend() {
                    return false;
                }
                count += 1;
                if kid
                    .as_obj_ref()
                    .is_some_and(|id| !indexed.seen.insert(id.into()))
                {
                    indexed.incomplete = true;
                    continue;
                }
                match self.resolve_raw(kid) {
                    Some(Object::Dict(kid)) => {
                        if !self.index_names(&kid, depth + 1, indexed) {
                            return false;
                        }
                    }
                    _ => indexed.incomplete = true,
                }
            }
            indexed.incomplete |= self.strict && array_len(&kids) != Some(count);
        } else {
            indexed.incomplete |= tree.contains_key(b"Kids");
        }
        true
    }

    fn page_for(&self, target: Object<'_>) -> Option<Target> {
        let array = match target {
            Object::Array(array) => array,
            Object::Dict(dict) => dict.get::<Array<'_>>(b"D")?,
            _ => return None,
        };
        let mut operands = array.raw_iter();
        let page = match operands.next()? {
            MaybeRef::Ref(reference) => *self.pages.get(&reference.into())?,
            MaybeRef::NotRef(Object::Number(number)) if !self.strict => {
                let page = usize::try_from(number.as_i64()).ok()?;
                (number.as_f64() == page as f64 && page < self.page_count).then_some(page)?
            }
            _ => return None,
        };
        if !self.strict {
            return Some(Target { page, view: None });
        }
        if array.data().len() > 4096 {
            return None;
        }
        let length = array_len(&array)?.checked_sub(1)?;
        Some(Target {
            page,
            view: Some(destination_view(operands, length)?),
        })
    }
}

impl Names {
    fn spend(&mut self) -> bool {
        let Some(remaining) = self.remaining.checked_sub(1) else {
            return false;
        };
        self.remaining = remaining;
        true
    }
}

pub(super) fn array_len(array: &Array<'_>) -> Option<usize> {
    let mut reader = SyntaxReader::new(array.data());
    let mut length = 0;
    loop {
        reader.skip_white_spaces_and_comments();
        if reader.at_end() {
            return Some(length);
        }
        reader.skip::<MaybeRef<Object<'_>>>(false)?;
        length += 1;
    }
}

fn destination_view<'a>(
    mut operands: impl Iterator<Item = MaybeRef<Object<'a>>>,
    length: usize,
) -> Option<View> {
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
    if length != count + 1 {
        return None;
    }
    let mut point = [None; 4];
    for coordinate in &mut point[..count] {
        *coordinate = match operands.next()? {
            MaybeRef::NotRef(Object::Number(number)) if number.as_f64().is_finite() => Some(number),
            MaybeRef::NotRef(Object::Null(_)) if mode.as_ref() != b"FitR" => None,
            _ => return None,
        };
    }
    Some(View {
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
pub(super) mod tests {
    use super::*;

    pub(in crate::document::pdf) fn destination_fixture(
        bookmarks: &[(&str, &str)],
        name_tree: &str,
    ) -> Pdf {
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R /Outlines 5 0 R /Names << /Dests 6 0 R >> >>".into(),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>".into(),
            "<< /Type /Outlines /First 7 0 R >>".into(),
            name_tree.into(),
        ];
        for (index, (title, destination)) in bookmarks.iter().enumerate() {
            let next = if index + 1 < bookmarks.len() {
                format!("/Next {} 0 R", index + 8)
            } else {
                String::new()
            };
            objects.push(format!("<< /Title ({title}) /Dest {destination} {next} >>"));
        }
        let mut pdf = String::from("%PDF-1.7\n");
        let mut xref = String::from("0000000000 65535 f \n");
        for (index, object) in objects.iter().enumerate() {
            xref += &format!("{:010} 00000 n \n", pdf.len());
            pdf += &format!("{} 0 obj\n{object}\nendobj\n", index + 1);
        }
        let start = pdf.len();
        let size = objects.len() + 1;
        pdf += &format!(
            "xref\n0 {size}\n{xref}trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n"
        );
        Pdf::new(pdf.into_bytes()).unwrap()
    }

    #[test]
    fn reading_skips_only_bad_names_and_refuses_ambiguous_names() {
        let pdf = destination_fixture(
            &[
                ("Before", "(a)"),
                ("Bad", "(b)"),
                ("After", "(c)"),
                ("Duplicate", "(d)"),
            ],
            "<< /Kids [<< /Names [(a) [3 0 R /Fit] (b) 99 0 R] >> 98 0 R << /Names [(c) [4 0 R /Fit] (d) [3 0 R /Fit] (d) [4 0 R /Fit]] >>] >>",
        );
        assert!(!inspect(&pdf).1);
        assert_eq!(
            read(&pdf).iter().map(|row| row.page).collect::<Vec<_>>(),
            [Some(0), None, Some(1), None]
        );
    }

    #[test]
    fn reading_resolves_names_in_a_tree_too_large_to_audit() {
        let mut tree = String::from("<< /Names [");
        for index in 0..=MAX_ENTRIES {
            tree += &format!("(d{index:05}) [3 0 R /Fit] ");
        }
        tree += "(last) [4 0 R /Fit]] >>";
        let pdf = destination_fixture(&[("First", "(d00000)"), ("Last", "(last)")], &tree);
        assert!(!inspect(&pdf).1);
        assert_eq!(
            read(&pdf).iter().map(|row| row.page).collect::<Vec<_>>(),
            [Some(0), Some(1)]
        );
    }

    #[test]
    fn reading_follows_the_first_destination_that_a_strict_check_calls_ambiguous() {
        let next = "null /A << /S /GoTo /D [4 0 R /Fit] /Next << /S /Named /N /NextPage >> >>";
        let both = "[4 0 R /Fit] /A << /S /GoTo /D [3 0 R /Fit] >>";
        let pdf = destination_fixture(&[("Next", next), ("Both", both)], "<< >>");
        let bytes = String::from_utf8(pdf.data().as_ref().to_vec()).unwrap();
        let pdf = Pdf::new(bytes.replace("/Dest null", "/Skip null").into_bytes()).unwrap();
        assert!(!inspect(&pdf).1);
        assert_eq!(
            read(&pdf).iter().map(|row| row.page).collect::<Vec<_>>(),
            [Some(1), Some(1)]
        );
    }

    #[test]
    fn reading_only_needs_a_resolvable_page_and_does_not_guess() {
        let pdf = destination_fixture(
            &[
                ("Short", "[4 0 R /XYZ 3]"),
                ("Numeric", "[0 /Fit]"),
                ("Not a page", "[6 0 R /Fit]"),
                ("Out of bounds", "[2 /Fit]"),
                ("Fractional", "[1.5 /Fit]"),
            ],
            "<< >>",
        );
        assert!(!inspect(&pdf).1);
        assert_eq!(
            read(&pdf).iter().map(|row| row.page).collect::<Vec<_>>(),
            [Some(1), Some(0), None, None, None]
        );
    }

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
