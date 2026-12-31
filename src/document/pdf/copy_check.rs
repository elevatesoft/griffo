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
        audit.optional(old_page.raw(), new_page.raw(), b"Annots")?;
        let old_items = annotations(old_page.raw())?;
        let new_items = annotations(new_page.raw())?;
        if old_items.len() != new_items.len() {
            return Err(SaveError::Fidelity);
        }
        for (old, new) in old_items.iter().zip(&new_items) {
            if old.contains_key(b"AA") || new.contains_key(b"AA") {
                return Err(SaveError::Unsupported);
            }
            if old.get::<Name<'_>>(b"Subtype").as_deref() == Some(b"Link") {
                let old = target(old, &mut old_targets)?;
                let new = target(new, &mut new_targets)?;
                match (old, new) {
                    (None, None) => {}
                    (Some(old), Some(new))
                        if keep.binary_search(&old.page).ok() == Some(new.page)
                            && old.same_view(&new) => {}
                    _ => return Err(SaveError::Fidelity),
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
    let expected = before.iter().filter_map(|entry| {
        ancestors.truncate(entry.depth);
        let depth = entry.depth - ancestors.iter().filter(|&&removed| removed).count();
        let page = entry.page.and_then(|page| keep.binary_search(&page).ok());
        let removed = entry.page.is_some() && page.is_none();
        ancestors.resize(entry.depth, false);
        ancestors.push(removed);
        (!removed).then_some((&entry.title, page, depth))
    });
    if !expected.eq(after
        .iter()
        .map(|entry| (&entry.title, entry.page, entry.depth)))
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
    if items.len() != array.raw_iter().count()
        || items
            .iter()
            .any(|item| item.get::<Name<'_>>(b"Subtype").is_none())
    {
        return Err(SaveError::Unsupported);
    }
    Ok(items)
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
                self.children(before, after, depth + 1)
            }
            (MaybeRef::NotRef(before), MaybeRef::NotRef(after)) => {
                self.children(before, after, depth + 1)
            }
            _ => Err(SaveError::Fidelity),
        }
    }

    fn children(&mut self, before: Object<'_>, after: Object<'_>, depth: usize) -> Result<()> {
        match (before, after) {
            (Object::Array(before), Object::Array(after)) if before.data() == after.data() => {
                for (before, after) in before.raw_iter().zip(after.raw_iter()) {
                    self.equal(before, after, depth)?;
                }
                Ok(())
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
        let mut count = 0;
        for ((old_key, old), (new_key, new)) in before.entries().zip(after.entries()) {
            if old_key != new_key {
                return Err(SaveError::Fidelity);
            }
            count += 1;
            self.equal(old, new, depth)?;
        }
        if count != before.len() || count != after.len() {
            return Err(SaveError::Damaged);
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
        let (kids, count) = if copy {
            ("3 0 R 5 0 R", 2)
        } else {
            ("3 0 R 4 0 R 5 0 R", 3)
        };
        let objects = [
            format!(
                "<< /Type /Catalog /Pages 2 0 R /Outlines 6 0 R /PageLabels << /Nums [{label}] >> /Names << /Dests << /Names [(last) {destination}] >> >> >>"
            ),
            format!("<< /Type /Pages /Kids [{kids}] /Count {count} /MediaBox [0 0 200 300] >>"),
            "<< /Type /Page /Parent 2 0 R /Annots [8 0 R] >>".into(),
            "<< /Type /Page /Parent 2 0 R >>".into(),
            "<< /Type /Page /Parent 2 0 R >>".into(),
            "<< /Type /Outlines /First 7 0 R >>".into(),
            format!("<< /Title ({title}) /Dest [5 0 R /Fit] >>"),
            "<< /Type /Annot /Subtype /Link /Rect [0 0 20 20] /A << /S /GoTo /D (last) >> >>"
                .into(),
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
    fn refuses_to_publish_if_retained_link_semantics_cant_be_preserved() {
        let original = fixture(false, OLD_LABELS, "Last", "[4 0 R /Fit]");
        assert!(matches!(
            original.verified_copy(&[0, 2]),
            Err(SaveError::Fidelity)
        ));
    }
}
