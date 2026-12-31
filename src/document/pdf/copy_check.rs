use std::collections::{BTreeMap, HashSet};

use hayro::hayro_syntax::{
    Pdf,
    object::{Array, Dict, MaybeRef, Name, Object, ObjectIdentifier, String as PdfString},
    xref::XRef,
};

use super::{FixedPdf, SaveError, portable_outline};

type Result<T> = std::result::Result<T, SaveError>;
type Raw<'a> = MaybeRef<Object<'a>>;

pub(super) fn validate(original: &FixedPdf, copy: &FixedPdf, keep: &[usize]) -> Result<()> {
    let before = &original.pdf;
    let after = &copy.pdf;
    let old_ids = page_ids(before)?;
    let new_ids = page_ids(after)?;
    if !new_ids
        .iter()
        .copied()
        .eq(keep.iter().map(|&index| old_ids[index]))
    {
        return Err(SaveError::Fidelity);
    }
    bookmarks(before, after, keep)?;
    let old_root = catalog(before)?;
    let new_root = catalog(after)?;
    if old_root.contains_key(b"PageLabels") || new_root.contains_key(b"PageLabels") {
        let (old_labels, new_labels) = (labels(&old_root)?, labels(&new_root)?);
        for (new, &old) in keep.iter().enumerate() {
            if label(&old_labels, old)? != label(&new_labels, new)? {
                return Err(SaveError::Fidelity);
            }
        }
    }

    let mut audit = Audit {
        before: before.xref(),
        after: after.xref(),
        pages: old_ids.into_iter().collect(),
        kept: new_ids.into_iter().collect(),
        seen: HashSet::new(),
        remaining: 1_000_000,
    };
    for key in [b"URI".as_slice(), b"AcroForm"] {
        audit.optional(&old_root, &new_root, key)?;
    }
    let mut old_targets = portable_outline::Destinations::new(before).ok_or(SaveError::Damaged)?;
    let mut new_targets = portable_outline::Destinations::new(after).ok_or(SaveError::Damaged)?;
    for (new, &old) in keep.iter().enumerate() {
        let old_page = &before.pages()[old];
        let new_page = &after.pages()[new];
        let old_items = annotations(old_page.raw())?;
        let new_items = annotations(new_page.raw())?;
        if old_items.len() != new_items.len() {
            return Err(SaveError::Fidelity);
        }
        let mut cleared = HashSet::new();
        for (index, (old, new)) in old_items.iter().zip(&new_items).enumerate() {
            if old.contains_key(b"AA") || new.contains_key(b"AA") {
                return Err(SaveError::Unsupported);
            }
            if old.get::<Name<'_>>(b"Subtype").as_deref() == Some(b"Link") {
                match (
                    target(old, &mut old_targets)?,
                    target(new, &mut new_targets)?,
                ) {
                    (None, None) => {}
                    (Some(old), Some(new))
                        if keep.binary_search(&old.page).ok() == Some(new.page)
                            && old.same_view(&new) => {}
                    (Some(target), None)
                        if keep.binary_search(&target.page).is_err()
                            && !new.contains_key(b"A")
                            && !new.contains_key(b"Dest")
                            && clearable_action(old) =>
                    {
                        cleared.insert(index);
                    }
                    _ => return Err(SaveError::Fidelity),
                }
            }
        }
        if cleared.is_empty() {
            audit.optional(old_page.raw(), new_page.raw(), b"Annots")?;
        } else {
            let (old_array, new_array) = (old_page.raw(), new_page.raw());
            if old_array.get_ref(b"Annots") != new_array.get_ref(b"Annots") {
                return Err(SaveError::Fidelity);
            }
            let old_array = old_array
                .get::<Array<'_>>(b"Annots")
                .ok_or(SaveError::Damaged)?;
            let new_array = new_array
                .get::<Array<'_>>(b"Annots")
                .ok_or(SaveError::Damaged)?;
            for (index, (old, new)) in old_array.raw_iter().zip(new_array.raw_iter()).enumerate() {
                if cleared.contains(&index) {
                    if old.as_obj_ref() != new.as_obj_ref() {
                        return Err(SaveError::Fidelity);
                    }
                    audit.dict_entries(&old_items[index], &new_items[index], 1, true, true)?;
                } else {
                    audit.compare(old, new, 1, true)?;
                }
            }
        }
    }
    if before.xref().raw_trailers().is_none() || after.xref().raw_trailers().is_none() {
        return Err(SaveError::Damaged);
    }
    Ok(())
}

fn page_ids(pdf: &Pdf) -> Result<Vec<ObjectIdentifier>> {
    let mut seen = HashSet::new();
    pdf.pages()
        .iter()
        .map(|page| {
            page.raw()
                .obj_id()
                .filter(|id| seen.insert(*id))
                .ok_or(SaveError::Damaged)
        })
        .collect()
}

fn catalog(pdf: &Pdf) -> Result<Dict<'_>> {
    let xref = pdf.xref();
    xref.get::<Dict<'_>>(xref.root_id())
        .ok_or(SaveError::Damaged)
}

fn bookmarks(before: &Pdf, after: &Pdf, keep: &[usize]) -> Result<()> {
    let (before, complete_before) = portable_outline::inspect(before);
    let (after, complete_after) = portable_outline::inspect(after);
    if !complete_before || !complete_after {
        return Err(SaveError::Unsupported);
    }
    let mut ancestors = Vec::new();
    let expected = before.iter().filter_map(|(entry, address)| {
        ancestors.truncate(entry.depth);
        let depth = entry.depth - ancestors.iter().filter(|&&removed| removed).count();
        let page = entry.page.and_then(|page| keep.binary_search(&page).ok());
        let removed = entry.page.is_some() && page.is_none();
        ancestors.resize(entry.depth, false);
        ancestors.push(removed);
        (!removed).then_some((&entry.title, page, depth, address))
    });
    if !expected.eq(after
        .iter()
        .map(|(entry, address)| (&entry.title, entry.page, entry.depth, address)))
    {
        return Err(SaveError::Fidelity);
    }
    Ok(())
}

fn annotations<'a>(page: &Dict<'a>) -> Result<Vec<Dict<'a>>> {
    if !page.contains_key(b"Annots") {
        return Ok(Vec::new());
    }
    let array = page.get::<Array<'_>>(b"Annots").ok_or(SaveError::Damaged)?;
    let items: Vec<_> = array.iter::<Dict<'_>>().collect();
    if Some(items.len()) != portable_outline::array_len(&array)
        || items
            .iter()
            .any(|item| item.get::<Name<'_>>(b"Subtype").is_none())
    {
        return Err(SaveError::Unsupported);
    }
    Ok(items)
}

fn clearable_action(link: &Dict<'_>) -> bool {
    !link.contains_key(b"A")
        || link.get::<Dict<'_>>(b"A").is_some_and(|action| {
            !action.contains_key(b"Type") && action.len() == 2
                || action.get::<Name<'_>>(b"Type").as_deref() == Some(b"Action")
                    && action.len() == 3
        })
}

fn target(
    link: &Dict<'_>,
    destinations: &mut portable_outline::Destinations<'_>,
) -> Result<Option<portable_outline::Target>> {
    if let Some(action) = link.get::<Dict<'_>>(b"A")
        && !link.contains_key(b"Dest")
        && !action.contains_key(b"Next")
    {
        let recognized = match action.get::<Name<'_>>(b"S").as_deref() {
            Some(b"URI") => action.get::<PdfString<'_>>(b"URI").is_some(),
            Some(b"Named") => matches!(
                action.get::<Name<'_>>(b"N").as_deref(),
                Some(b"NextPage" | b"PrevPage" | b"FirstPage" | b"LastPage")
            ),
            Some(b"GoToR") => {
                action.get::<PdfString<'_>>(b"F").is_some()
                    && matches!(
                        action.get::<Object<'_>>(b"D"),
                        Some(Object::Array(_) | Object::Name(_) | Object::String(_))
                    )
            }
            _ => false,
        };
        if recognized {
            return Ok(None);
        }
    }
    destinations
        .local(link)
        .map_err(|()| SaveError::Unsupported)
}

struct Audit<'a> {
    before: &'a XRef,
    after: &'a XRef,
    pages: HashSet<ObjectIdentifier>,
    kept: HashSet<ObjectIdentifier>,
    seen: HashSet<ObjectIdentifier>,
    remaining: usize,
}

impl Audit<'_> {
    fn optional(&mut self, before: &Dict<'_>, after: &Dict<'_>, key: &[u8]) -> Result<()> {
        match (
            before.get_raw::<Object<'_>>(key),
            after.get_raw::<Object<'_>>(key),
        ) {
            (None, None) if !before.contains_key(key) && !after.contains_key(key) => Ok(()),
            (Some(before), Some(after)) => self.equal(before, after, 0),
            _ => Err(SaveError::Fidelity),
        }
    }

    fn equal(&mut self, before: Raw<'_>, after: Raw<'_>, depth: usize) -> Result<()> {
        self.compare(before, after, depth, false)
    }

    fn compare(
        &mut self,
        before: Raw<'_>,
        after: Raw<'_>,
        depth: usize,
        reformat: bool,
    ) -> Result<()> {
        if depth == 64 || self.remaining == 0 {
            return Err(SaveError::Unsupported);
        }
        self.remaining -= 1;
        match (before, after) {
            (MaybeRef::Ref(old), MaybeRef::Ref(new)) if old == new => {
                let id = old.into();
                if self.pages.contains(&id) {
                    return self
                        .kept
                        .contains(&id)
                        .then_some(())
                        .ok_or(SaveError::Fidelity);
                }
                if !self.seen.insert(id) {
                    return Ok(());
                }
                let before = self.before.raw_object(id).ok_or(SaveError::Damaged)?;
                let after = self.after.raw_object(id).ok_or(SaveError::Damaged)?;
                if before.0.trim_ascii() != after.0.trim_ascii() || before.1 != after.1 {
                    return Err(SaveError::Fidelity);
                }
                let before = self
                    .before
                    .get::<Object<'_>>(id)
                    .ok_or(SaveError::Damaged)?;
                let after = self.after.get::<Object<'_>>(id).ok_or(SaveError::Damaged)?;
                self.children(before, after, depth + 1, false)
            }
            (MaybeRef::NotRef(before), MaybeRef::NotRef(after)) => {
                self.children(before, after, depth + 1, reformat)
            }
            _ => Err(SaveError::Fidelity),
        }
    }

    fn children(
        &mut self,
        before: Object<'_>,
        after: Object<'_>,
        depth: usize,
        reformat: bool,
    ) -> Result<()> {
        match (before, after) {
            (Object::Array(before), Object::Array(after))
                if reformat || before.data() == after.data() =>
            {
                let mut count = 0;
                for (before, after) in before.raw_iter().zip(after.raw_iter()) {
                    self.compare(before, after, depth, reformat)?;
                    count += 1;
                }
                if reformat
                    && (Some(count) != portable_outline::array_len(&before)
                        || Some(count) != portable_outline::array_len(&after))
                {
                    return Err(SaveError::Fidelity);
                }
                Ok(())
            }
            (Object::Dict(before), Object::Dict(after)) if reformat => {
                self.dict_entries(&before, &after, depth, true, false)
            }
            (Object::Dict(before), Object::Dict(after)) => self.dict(&before, &after, depth),
            (Object::Stream(before), Object::Stream(after)) => {
                self.dict(before.dict(), after.dict(), depth)
            }
            (before, after) if before == after => Ok(()),
            _ => Err(SaveError::Fidelity),
        }
    }

    fn dict(&mut self, before: &Dict<'_>, after: &Dict<'_>, depth: usize) -> Result<()> {
        if before.data() != after.data() {
            return Err(SaveError::Fidelity);
        }
        self.dict_entries(before, after, depth, false, false)
    }

    fn dict_entries(
        &mut self,
        before: &Dict<'_>,
        after: &Dict<'_>,
        depth: usize,
        reformat: bool,
        cleared: bool,
    ) -> Result<()> {
        let mut count = 0;
        let entries = before
            .entries()
            .filter(|(key, _)| !cleared || !matches!(key.as_ref(), b"A" | b"Dest"));
        for ((old_key, old), (new_key, new)) in entries.zip(after.entries()) {
            if old_key != new_key {
                return Err(SaveError::Fidelity);
            }
            count += 1;
            self.compare(old, new, depth, reformat)?;
        }
        if count + usize::from(cleared) != before.len() || count != after.len() {
            return Err(SaveError::Fidelity);
        }
        Ok(())
    }
}

struct Label {
    style: Option<u8>,
    prefix: Vec<u8>,
    start: usize,
}

type VisibleLabel<'a> = (&'a [u8], Option<(u8, usize)>);

fn labels(root: &Dict<'_>) -> Result<BTreeMap<usize, Label>> {
    let mut labels = BTreeMap::new();
    if root.contains_key(b"PageLabels") {
        let tree = root
            .get::<Dict<'_>>(b"PageLabels")
            .ok_or(SaveError::Damaged)?;
        collect_labels(&tree, 0, &mut 20_000, &mut labels)?;
    }
    Ok(labels)
}

fn collect_labels(
    tree: &Dict<'_>,
    depth: usize,
    remaining: &mut usize,
    labels: &mut BTreeMap<usize, Label>,
) -> Result<()> {
    if depth == 32 || *remaining == 0 {
        return Err(SaveError::Unsupported);
    }
    *remaining -= 1;
    if tree.contains_key(b"Nums") {
        let array = tree.get::<Array<'_>>(b"Nums").ok_or(SaveError::Damaged)?;
        let mut items = array.iter::<Object<'_>>();
        let mut count = 0;
        while let Some(index) = items.next() {
            if *remaining == 0 {
                return Err(SaveError::Unsupported);
            }
            *remaining -= 1;
            count += 2;
            let index = usize::try_from(index.into_i32().ok_or(SaveError::Damaged)?)
                .map_err(|_| SaveError::Damaged)?;
            let item = items
                .next()
                .and_then(Object::into_dict)
                .ok_or(SaveError::Damaged)?;
            if item
                .keys()
                .any(|key| !matches!(key.as_ref(), b"Type" | b"S" | b"P" | b"St"))
            {
                return Err(SaveError::Unsupported);
            }
            let style = if item.contains_key(b"S") {
                let name = item.get::<Name<'_>>(b"S").ok_or(SaveError::Damaged)?;
                let [style @ (b'D' | b'R' | b'r' | b'A' | b'a')] = name.as_ref() else {
                    return Err(SaveError::Unsupported);
                };
                Some(*style)
            } else {
                None
            };
            let prefix = if item.contains_key(b"P") {
                item.get::<PdfString<'_>>(b"P")
                    .ok_or(SaveError::Damaged)?
                    .as_bytes()
                    .to_vec()
            } else {
                Vec::new()
            };
            let start = if item.contains_key(b"St") {
                let start = item.get::<usize>(b"St").ok_or(SaveError::Damaged)?;
                if start == 0 {
                    return Err(SaveError::Damaged);
                }
                start
            } else {
                1
            };
            if labels
                .insert(
                    index,
                    Label {
                        style,
                        prefix,
                        start,
                    },
                )
                .is_some()
            {
                return Err(SaveError::Damaged);
            }
        }
        if count != array.raw_iter().count() {
            return Err(SaveError::Damaged);
        }
    }
    if tree.contains_key(b"Kids") {
        let array = tree.get::<Array<'_>>(b"Kids").ok_or(SaveError::Damaged)?;
        let mut count = 0;
        for child in array.iter::<Dict<'_>>() {
            count += 1;
            collect_labels(&child, depth + 1, remaining, labels)?;
        }
        if count != array.raw_iter().count() {
            return Err(SaveError::Damaged);
        }
    }
    Ok(())
}

fn label(labels: &BTreeMap<usize, Label>, page: usize) -> Result<VisibleLabel<'_>> {
    let Some((&index, label)) = labels.range(..=page).next_back() else {
        return Ok((&[], Some((b'D', page + 1))));
    };
    let number = match label.style {
        Some(style) => Some((
            style,
            label
                .start
                .checked_add(page - index)
                .ok_or(SaveError::Damaged)?,
        )),
        None => None,
    };
    Ok((&label.prefix, number))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(copy: bool, label: &str, title: &str, destination: &str) -> FixedPdf {
        fixture_with_annotation(
            copy,
            label,
            title,
            destination,
            "<< /Type /Annot /Subtype /Link /Rect [0 0 20 20] /A << /S /GoTo /D (last) >> >>",
        )
    }

    fn fixture_with_annotation(
        copy: bool,
        label: &str,
        title: &str,
        destination: &str,
        annotation: &str,
    ) -> FixedPdf {
        let (kids, count) = if copy {
            ("3 0 R 5 0 R", 2)
        } else {
            ("3 0 R 4 0 R 5 0 R", 3)
        };
        let annotations = if annotation.starts_with('[') {
            annotation
        } else {
            "[8 0 R]"
        };
        let objects = [
            format!(
                "<< /Type /Catalog /Pages 2 0 R /Outlines 6 0 R /PageLabels << /Nums [{label}] >> /Names << /Dests << /Names [(last) {destination}] >> >> >>"
            ),
            format!("<< /Type /Pages /Kids [{kids}] /Count {count} /MediaBox [0 0 200 300] >>"),
            format!("<< /Type /Page /Parent 2 0 R /Annots {annotations} >>"),
            "<< /Type /Page /Parent 2 0 R >>".into(),
            "<< /Type /Page /Parent 2 0 R >>".into(),
            "<< /Type /Outlines /First 7 0 R >>".into(),
            format!("<< /Title ({title}) /Dest [5 0 R /Fit] >>"),
            annotation.into(),
        ];
        let mut pdf = String::from("%PDF-1.7\n");
        let mut xref = String::from("0000000000 65535 f \n");
        for (index, object) in objects.iter().enumerate() {
            xref += &format!("{:010} 00000 n \n", pdf.len());
            pdf += &format!("{} 0 obj\n{object}\nendobj\n", index + 1);
        }
        let start = pdf.len();
        pdf += &format!(
            "xref\n0 9\n{xref}trailer\n<< /Size 9 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n"
        );
        FixedPdf::from_bytes(pdf.into_bytes(), None).unwrap()
    }

    const OLD_LABELS: &str = "0 << /S /D /P (A-) >>";
    const NEW_LABELS: &str = "0 << /S /D /P (A-) >> 1 << /S /D /P (A-) /St 3 >>";
    const LAST: &str = "[5 0 R /XYZ 0 100 1]";

    #[test]
    fn reopens_a_verified_copy_with_a_remapped_bookmark_named_link_and_label() {
        let original = fixture(false, OLD_LABELS, "Last", LAST);
        let verified = original.verified_copy(&[0, 2]).unwrap();
        assert_eq!(verified.original(), original.pdf.data().as_ref());
        let copy = FixedPdf::from_bytes(verified.bytes().to_vec(), None).unwrap();
        assert_eq!(copy.pages().len(), 2);
        assert_eq!(portable_outline::read(&copy.pdf)[0].page, Some(1));
        assert!(validate(&original, &copy, &[0, 2]).is_ok());
    }

    #[test]
    fn refuses_invisible_changes_to_the_saved_pdf() {
        let original = fixture(false, OLD_LABELS, "Last", LAST);
        let exact = fixture(true, NEW_LABELS, "Last", LAST);
        assert!(validate(&original, &exact, &[0, 2]).is_ok());
        for changed in [
            fixture(true, OLD_LABELS, "Last", LAST),
            fixture(true, NEW_LABELS, "Changed", LAST),
            fixture(true, NEW_LABELS, "Last", "[5 0 R /XYZ 0 99 1]"),
            fixture(true, NEW_LABELS, "Last", "[3 0 R /XYZ 0 100 1]"),
        ] {
            assert!(matches!(
                validate(&original, &changed, &[0, 2]),
                Err(SaveError::Fidelity)
            ));
        }
    }

    #[test]
    fn clears_only_the_destination_of_a_retained_link_to_a_deleted_page() {
        let original = fixture(false, OLD_LABELS, "Last", "[4 0 R /Fit]");
        let keep = &[0, 2];
        let copy = original.verified_copy(keep).unwrap();
        let copy = FixedPdf::from_bytes(copy.bytes().to_vec(), None).unwrap();
        let items = annotations(copy.pdf.pages()[0].raw()).unwrap();
        assert_eq!(items.len(), 1);
        assert!(!items[0].contains_key(b"A"));
        assert!(!items[0].contains_key(b"Dest"));
        for changed in [
            "<< /Type /Annot /Subtype /Link /Rect [0 0 20 20] /Dest [5 0 R /Fit] >>",
            "<< /Type /Annot /Subtype /Link /Rect [0 0 20 20] /Dest [4 0 R /Fit] >>",
            "<< /Type /Annot /Subtype /Link /Rect [0 0 20 20] /A << /S /URI /URI (https://example.com/) >> >>",
            "<< /Type /Annot /Subtype /Link /Rect [0 0 20 21] >>",
            "<< /Type /Annot /Subtype /Link /Rect [0 0 20 20] /Border [0 0 0] >>",
            "<< /Type /Annot /Subtype /Text /Rect [0 0 20 20] >>",
        ] {
            let copy = fixture_with_annotation(true, NEW_LABELS, "Last", LAST, changed);
            assert!(validate(&original, &copy, keep).is_err(), "{changed}");
        }
        let still_live = fixture(false, OLD_LABELS, "Last", LAST);
        assert!(matches!(
            validate(&still_live, &copy, keep),
            Err(SaveError::Fidelity)
        ));
        let direct = fixture_with_annotation(
            false,
            OLD_LABELS,
            "Last",
            LAST,
            "<< /Type /Annot /Subtype /Link /Rect [0 0 20 20] /Dest [4 0 R /Fit] >>",
        );
        assert!(direct.verified_copy(keep).is_ok());
        let deleted = "<< /Type /Annot /Subtype /Link /Rect [0 0 20 20] /Dest [4 0 R /Fit] >>";
        let cleared = "<< /Type /Annot /Subtype /Link /Rect [0 0 20 20] >>";
        let web = "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /A << /S /URI /URI (https://example.com/) >> >>";
        let page = |copy, labels, items: &str| {
            fixture_with_annotation(copy, labels, "Last", LAST, &format!("[{items}]"))
        };
        let inline = page(false, OLD_LABELS, &format!("{deleted} {web}"));
        assert!(inline.verified_copy(keep).is_ok());
        for changed in [
            web.replace("example.com", "example.org"),
            web.replace("[0 0 9 9]", "[0 0 9 8]"),
            web.replace("[0 0 9 9]", "[0 0 9 9 9]"),
        ] {
            let copy = page(true, NEW_LABELS, &format!("{cleared} {changed}"));
            assert!(matches!(
                validate(&inline, &copy, keep),
                Err(SaveError::Fidelity)
            ));
        }
        for action in [
            "<< /S /GoTo /D [4 0 R /Fit] /Next << /S /URI /URI (https://example.com/) >> >>",
            "<< /S /GoTo /D [4 0 R /Fit] /Unknown true >>",
        ] {
            let annotation =
                format!("<< /Type /Annot /Subtype /Link /Rect [0 0 20 20] /A {action} >>");
            let chained = fixture_with_annotation(false, OLD_LABELS, "Last", LAST, &annotation);
            assert!(chained.verified_copy(keep).is_err());
        }
    }

    fn web_bookmarks(rows: [(&str, &str); 2]) -> FixedPdf {
        let actions = rows.map(|(title, action)| (title, format!("null /A << {action} >>")));
        let rows = [
            (actions[0].0, actions[0].1.as_str()),
            (actions[1].0, actions[1].1.as_str()),
            ("Deleted", "[4 0 R /Fit]"),
        ];
        let pdf = portable_outline::tests::destination_fixture(&rows, "<< >>");
        let text = String::from_utf8(pdf.data().as_ref().to_vec()).unwrap();
        FixedPdf::from_bytes(text.replace("/Dest null", "/Skip null").into_bytes(), None).unwrap()
    }

    const WEB: [(&str, &str); 2] = [
        ("One", "/S /URI /URI (https://example.com/1)"),
        ("Two", "/Type /Action /S /URI /URI (https://example.com/2)"),
    ];

    #[test]
    fn keeps_a_web_bookmark_only_if_its_title_place_and_address_are_unchanged() {
        let [one, two] = WEB;
        let original = web_bookmarks(WEB);
        let verified = original.verified_copy(&[0]).unwrap();
        let copy = FixedPdf::from_bytes(verified.bytes().to_vec(), None).unwrap();
        let (rows, complete) = portable_outline::inspect(&copy.pdf);
        assert!(complete);
        assert_eq!(
            rows.iter()
                .map(|(row, address)| (row.title.as_str(), address.as_deref()))
                .collect::<Vec<_>>(),
            [
                ("One", Some(b"https://example.com/1".as_slice())),
                ("Two", Some(b"https://example.com/2".as_slice())),
            ]
        );

        let all = &[0, 1];
        assert!(validate(&original, &web_bookmarks(WEB), all).is_ok());
        let text = String::from_utf8(original.pdf.data().as_ref().to_vec()).unwrap();
        let nested = text.replace(" /Next 8 0 R", "/First 8 0 R");
        assert_ne!(nested, text);
        for changed in [
            web_bookmarks([(one.0, "/S /URI /URI (https://example.org/1)"), two]),
            web_bookmarks([(one.0, two.1), (two.0, one.1)]),
            web_bookmarks([("Changed", one.1), two]),
            web_bookmarks([two, one]),
            FixedPdf::from_bytes(nested.into_bytes(), None).unwrap(),
        ] {
            assert!(matches!(
                validate(&original, &changed, all),
                Err(SaveError::Fidelity)
            ));
        }
    }

    #[test]
    fn refuses_other_bookmark_actions_even_if_unchanged() {
        for action in [
            "/S /URI /URI (https://example.com/) /IsMap true",
            "/S /URI /URI (https://example.com/) /Next << /S /Named /N /NextPage >>",
            "/S /URI /URI 1",
            "/S /URI",
            "/S /GoToR /F (other.pdf) /D [0 /Fit]",
            "/S /Launch /F (other.pdf)",
            "/S /Named /N /NextPage",
            "/S /JavaScript /JS (1)",
        ] {
            let original = web_bookmarks([("One", action), WEB[1]]);
            assert!(
                matches!(
                    validate(&original, &original, &[0, 1]),
                    Err(SaveError::Unsupported)
                ),
                "{action}"
            );
        }
    }

    #[test]
    fn copy_verification_does_not_use_display_destination_fallbacks() {
        let keep = &[0, 2];
        for destination in ["[4 0 R /XYZ 3]", "[1 /Fit]"] {
            let original = fixture(false, OLD_LABELS, "Last", destination);
            let copy = fixture_with_annotation(
                true,
                NEW_LABELS,
                "Last",
                LAST,
                "<< /Type /Annot /Subtype /Link /Rect [0 0 20 20] >>",
            );
            assert!(matches!(
                validate(&original, &copy, keep),
                Err(SaveError::Unsupported)
            ));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn pdfkit_allows_a_retained_link_to_be_cleared_when_its_target_is_deleted() {
        let original = fixture(false, OLD_LABELS, "Last", "[4 0 R /Fit]");
        let cleared_without_deleting_target = fixture_with_annotation(
            false,
            OLD_LABELS,
            "Last",
            "[4 0 R /Fit]",
            "<< /Type /Annot /Subtype /Link /Rect [0 0 20 20] >>",
        );
        assert!(matches!(
            super::super::apple::validate_copy(
                &original,
                &cleared_without_deleting_target,
                &[0, 1, 2]
            ),
            Err(SaveError::Fidelity)
        ));
        let keep = &[0, 2];
        original.check_save(keep).unwrap();
        let output = original.rewrite(keep).unwrap();
        let copy = FixedPdf::from_bytes(output, None).unwrap();
        let annotations = annotations(copy.pdf.pages()[0].raw()).unwrap();
        assert_eq!(annotations.len(), 1);
        assert!(!annotations[0].contains_key(b"A"));
        assert!(!annotations[0].contains_key(b"Dest"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "uses optional public PDF fixtures outside the checkout"]
    fn compare_pdfkit_and_portable_on_the_same_pdf_copies() {
        fn report(name: &str, original: &FixedPdf, removed: &[usize]) {
            let mac = original.outline();
            let portable = portable_outline::read(&original.pdf);
            let same = mac == portable;
            if !same {
                for index in 0..mac.len().max(portable.len()) {
                    if mac.get(index) != portable.get(index) {
                        println!(
                            "{name}\toutline\t{index}\t{:?}\t{:?}",
                            mac.get(index),
                            portable.get(index)
                        );
                    }
                }
            }
            println!(
                "{name}\tpages/outline (Mac and portable, same)\t{}\t{}\t{}\t{same}",
                original.pages().len(),
                mac.len(),
                portable.len()
            );
            for &removed in removed {
                let keep: Vec<_> = (0..original.pages().len())
                    .filter(|&page| page != removed)
                    .collect();
                let describe = |result: Result<()>| {
                    result.map_or_else(|error| format!("refuse: {error:?}"), |()| "accept".into())
                };
                let (mac, portable) = match original.check_save(&keep) {
                    Err(error) => (format!("refuse: {error:?}"), format!("refuse: {error:?}")),
                    Ok(()) => match super::super::write_pdf::delete(&original.pdf, &keep) {
                        Err(error) => (format!("refuse: {error:?}"), format!("refuse: {error:?}")),
                        Ok(bytes) => {
                            let raw = original.pdf.data().as_ref();
                            if bytes.len() as u64 > super::super::FILE_LIMIT
                                || bytes.len() > raw.len() + (raw.len() / 100).max(4096)
                            {
                                ("refuse: TooLarge".into(), "refuse: TooLarge".into())
                            } else {
                                let shared = FixedPdf::from_bytes(bytes, None)
                                    .map_err(|_| SaveError::Damaged)
                                    .and_then(|copy| {
                                        if copy.pages().len() != keep.len() {
                                            return Err(SaveError::Damaged);
                                        }
                                        original.validate_rasters(&copy, &keep)?;
                                        Ok(copy)
                                    });
                                match shared {
                                    Err(error) => {
                                        (format!("refuse: {error:?}"), format!("refuse: {error:?}"))
                                    }
                                    Ok(copy) => (
                                        describe(super::super::apple::validate_copy(
                                            original, &copy, &keep,
                                        )),
                                        describe(validate(original, &copy, &keep)),
                                    ),
                                }
                            }
                        }
                    },
                };
                println!(
                    "{name}\tremoved page (1-based)\t{}\t{mac}\t{portable}",
                    removed + 1
                );
            }
        }
        report(
            "synthetic: retained target",
            &fixture(false, OLD_LABELS, "Last", LAST),
            &[1],
        );
        report(
            "synthetic: deleted target",
            &fixture(false, OLD_LABELS, "Last", "[4 0 R /Fit]"),
            &[1],
        );
        for (name, entries, tree) in [
            (
                "synthetic: malformed named entry",
                &[("Before", "(a)"), ("Bad", "(b)"), ("After", "(c)")][..],
                "<< /Names [(a) [3 0 R /Fit] (b) (invalid) (c) [4 0 R /Fit]] >>",
            ),
            (
                "synthetic: short and numeric destinations",
                &[("Short", "[4 0 R /XYZ 3]"), ("Numeric", "[0 /Fit]")][..],
                "<< >>",
            ),
        ] {
            let pdf = portable_outline::tests::destination_fixture(entries, tree);
            report(
                name,
                &FixedPdf::from_bytes(pdf.data().as_ref().to_vec(), None).unwrap(),
                &[1],
            );
        }
        report("synthetic: web bookmarks", &web_bookmarks(WEB), &[0, 1]);
        let directory =
            std::path::PathBuf::from(std::env::var_os("GRIFFO_PDF_COMPARISON").unwrap());
        for name in ["hott.pdf", "rfc9110.pdf"] {
            let original = FixedPdf::open(&directory.join(name), None).unwrap();
            let last = original.pages().len() - 1;
            report(name, &original, &[2, 30, last / 2, last]);
        }
    }
}
