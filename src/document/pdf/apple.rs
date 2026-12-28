use std::sync::OnceLock;

use objc2::{
    msg_send,
    rc::{Allocated, Retained, autoreleasepool},
    runtime::{AnyClass, AnyObject, Bool},
};
use objc2_foundation::{NSArray, NSBundle, NSData, NSRect, NSString, NSURL};

use hayro::hayro_syntax::object::{Name, Object};

use super::{FILE_LIMIT, FixedPdf, OutlineEntry, SaveError, Theme};

fn document_class() -> Option<&'static AnyClass> {
    static CLASS: OnceLock<Option<&'static AnyClass>> = OnceLock::new();
    *CLASS.get_or_init(|| {
        if let Some(class) = AnyClass::get(c"PDFDocument") {
            return Some(class);
        }
        let path = NSString::from_str("/System/Library/Frameworks/PDFKit.framework");
        let bundle = NSBundle::bundleWithPath(&path)?;
        if !unsafe { bundle.load() } {
            return None;
        }
        AnyClass::get(c"PDFDocument")
    })
}

fn native_document(bytes: &[u8]) -> Option<Retained<AnyObject>> {
    unsafe {
        let data = NSData::with_bytes(bytes);
        let allocated: Allocated<AnyObject> = msg_send![document_class()?, alloc];
        msg_send![allocated, initWithData: &*data]
    }
}

fn open(bytes: &[u8], password: Option<&str>) -> Option<Retained<AnyObject>> {
    unsafe {
        let doc = native_document(bytes)?;
        let locked: Bool = msg_send![&*doc, isLocked];
        if locked.as_bool() {
            let password = NSString::from_str(password?);
            let unlocked: Bool = msg_send![&*doc, unlockWithPassword: &*password];
            if !unlocked.as_bool() {
                return None;
            }
        }
        Some(doc)
    }
}

pub(super) fn outline(bytes: &[u8], pages: usize, password: Option<&str>) -> Vec<OutlineEntry> {
    autoreleasepool(|_| unsafe {
        let Some(doc) = open(bytes, password) else {
            return Vec::new();
        };
        let count: usize = msg_send![&*doc, pageCount];
        if count != pages {
            return Vec::new();
        }
        let root: Option<Retained<AnyObject>> = msg_send![&*doc, outlineRoot];
        let Some(root) = root else { return Vec::new() };
        let mut entries = Vec::new();
        read_outline(&doc, &root, pages, 0, &mut 20_000, &mut entries);
        entries
    })
}

fn read_outline(
    document: &AnyObject,
    parent: &AnyObject,
    pages: usize,
    depth: usize,
    remaining: &mut usize,
    entries: &mut Vec<OutlineEntry>,
) {
    if depth >= 32 {
        return;
    }
    unsafe {
        let count: usize = msg_send![parent, numberOfChildren];
        for index in 0..count {
            if *remaining == 0 {
                break;
            }
            *remaining -= 1;
            let child: Option<Retained<AnyObject>> = msg_send![parent, childAtIndex: index];
            let Some(child) = child else { continue };
            let title: Option<Retained<NSString>> = msg_send![&*child, label];
            let title = title
                .map(|title| title.to_string())
                .filter(|title| !title.trim().is_empty());
            let destination: Option<Retained<AnyObject>> = msg_send![&*child, destination];
            let page = destination.and_then(|destination| {
                let page: Option<Retained<AnyObject>> = msg_send![&*destination, page];
                let index: usize = msg_send![document, indexForPage: &*page?];
                (index < pages).then_some(index)
            });
            if let Some(title) = title {
                entries.push(OutlineEntry { title, page, depth });
            }
            read_outline(document, &child, pages, depth + 1, remaining, entries);
        }
    }
}

pub(super) fn with_rewritten_pdf(
    original: &FixedPdf,
    keep: &[usize],
    write: impl FnOnce(&[u8]) -> Result<(), SaveError>,
) -> Result<(), SaveError> {
    let bytes = original.pdf.data().as_ref();
    let pages = original.pages();
    if !bytes.trim_ascii_end().ends_with(b"%%EOF") {
        return Err(SaveError::Damaged);
    }
    autoreleasepool(|_| unsafe {
        let doc = native_document(bytes).ok_or(SaveError::Damaged)?;
        let encrypted: Bool = msg_send![&*doc, isEncrypted];
        let allows_assembly: Bool = msg_send![&*doc, allowsDocumentAssembly];
        if encrypted.as_bool() {
            return Err(SaveError::Encrypted);
        }
        if !allows_assembly.as_bool() {
            return Err(SaveError::Unsupported);
        }
        let count: usize = msg_send![&*doc, pageCount];
        if count != pages.len() {
            return Err(SaveError::Damaged);
        }
        let annotations = annotation_signature(&doc, keep, |page| keep.binary_search(&page).ok());
        clear_deleted_destinations(&doc, keep, count);
        let mut remaining = keep.iter().rev().peekable();
        for index in (0..count).rev() {
            if remaining.peek().is_some_and(|&&keep| keep == index) {
                remaining.next();
            } else {
                let _: () = msg_send![&*doc, removePageAtIndex: index];
            }
        }
        let data: Option<Retained<NSData>> = msg_send![&*doc, dataRepresentation];
        let data = data.ok_or(SaveError::Damaged)?;
        if data.len() as u64 > FILE_LIMIT {
            return Err(SaveError::Unsupported);
        }
        let copy = FixedPdf::from_bytes(data.to_vec(), None).map_err(|_| SaveError::Damaged)?;
        if copy.pages().len() != keep.len()
            || copy.pages().iter().zip(keep).any(|(saved, &index)| {
                let source = pages[index];
                saved.width != source.width || saved.height != source.height
            })
            || copy.pdf.objects().into_iter().filter(is_page).count() != keep.len()
        {
            return Err(SaveError::Damaged);
        }
        let bytes = copy.pdf.data().as_ref();
        if !single_revision(bytes) {
            return Err(SaveError::Damaged);
        }
        let readback = open(bytes, None).ok_or(SaveError::Damaged)?;
        let indices: Vec<_> = (0..keep.len()).collect();
        let annotations_after = annotation_signature(&readback, &indices, |page| {
            (page < keep.len()).then_some(page)
        });
        if annotations_after != annotations || !same_bookmarks(original, &copy, keep) {
            return Err(SaveError::Fidelity);
        }
        for (new, &old) in keep.iter().enumerate() {
            let before = original
                .render(old, 240, Theme::Light)
                .map_err(|_| SaveError::Fidelity)?;
            let after = copy
                .render(new, 240, Theme::Light)
                .map_err(|_| SaveError::Fidelity)?;
            if before.rgba != after.rgba {
                return Err(SaveError::Fidelity);
            }
        }
        write(bytes)
    })
}

fn same_bookmarks(original: &FixedPdf, copy: &FixedPdf, keep: &[usize]) -> bool {
    let mut removed = Vec::new();
    let expected = original.outline().iter().filter_map(|entry| {
        removed.truncate(entry.depth);
        let depth = entry.depth - removed.iter().filter(|&&drop| drop).count();
        let page = entry.page.and_then(|p| keep.binary_search(&p).ok());
        let drop = entry.page.is_some() && page.is_none();
        removed.resize(entry.depth, false);
        removed.push(drop);
        (!drop).then_some((&entry.title, depth, page))
    });
    let actual = copy
        .outline()
        .iter()
        .map(|entry| (&entry.title, entry.depth, entry.page));
    expected.eq(actual)
}

fn clear_deleted_destinations(document: &AnyObject, keep: &[usize], count: usize) {
    let deleted = |page: usize| page < count && keep.binary_search(&page).is_err();
    unsafe {
        let root: Option<Retained<AnyObject>> = msg_send![document, outlineRoot];
        if let Some(root) = root {
            clear_outline(document, &root, &deleted, 0, &mut 20_000);
            let _: () = msg_send![document, setOutlineRoot: &*root];
        }
        for &index in keep {
            autoreleasepool(|_| {
                let page: Option<Retained<AnyObject>> = msg_send![document, pageAtIndex: index];
                let Some(page) = page else { return };
                let annotations: Retained<NSArray<AnyObject>> = msg_send![&*page, annotations];
                let count: usize = msg_send![&*annotations, count];
                for i in (0..count).rev() {
                    let a: Retained<AnyObject> = msg_send![&*annotations, objectAtIndex: i];
                    let kind: Option<Retained<NSString>> = msg_send![&*a, type];
                    if string(kind) == "Link"
                        && local_destination(document, &a).is_some_and(&deleted)
                    {
                        let _: () = msg_send![&*page, removeAnnotation: &*a];
                    }
                }
            });
        }
    }
}

fn clear_outline(
    document: &AnyObject,
    parent: &AnyObject,
    deleted: &impl Fn(usize) -> bool,
    depth: usize,
    budget: &mut usize,
) {
    if depth >= 32 {
        return;
    }
    unsafe {
        let count: usize = msg_send![parent, numberOfChildren];
        for i in (0..count).rev() {
            if *budget == 0 {
                break;
            }
            *budget -= 1;
            let entry: Option<Retained<AnyObject>> = msg_send![parent, childAtIndex: i];
            if let Some(entry) = entry {
                clear_outline(document, &entry, deleted, depth + 1, budget);
                if local_destination(document, &entry).is_some_and(deleted) {
                    let count: usize = msg_send![&*entry, numberOfChildren];
                    for child in 0..count.min(20_000) {
                        let node: Option<Retained<AnyObject>> =
                            msg_send![&*entry, childAtIndex: 0usize];
                        let Some(node) = node else { break };
                        let _: () = msg_send![&*node, removeFromParent];
                        let _: () = msg_send![parent, insertChild: &*node, atIndex: i + 1 + child];
                    }
                    let _: () = msg_send![&*entry, removeFromParent];
                }
            }
        }
    }
}

fn local_destination(document: &AnyObject, node: &AnyObject) -> Option<usize> {
    unsafe {
        let dest: Option<Retained<AnyObject>> = msg_send![node, destination];
        let page: Option<Retained<AnyObject>> = msg_send![&*dest?, page];
        Some(msg_send![document, indexForPage: &*page?])
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Annotation {
    kind: String,
    bounds: [i64; 4],
    value: Vec<String>,
}

fn annotation_signature(
    document: &AnyObject,
    pages: &[usize],
    remap: impl Fn(usize) -> Option<usize>,
) -> Vec<Vec<Annotation>> {
    pages
        .iter()
        .map(|&index| {
            autoreleasepool(|_| unsafe {
                let page: Option<Retained<AnyObject>> = msg_send![document, pageAtIndex: index];
                let Some(page) = page else { return Vec::new() };
                let annotations: Retained<NSArray<AnyObject>> = msg_send![&*page, annotations];
                let count: usize = msg_send![&*annotations, count];
                let mut result = Vec::new();
                for i in 0..count {
                    let annotation: Retained<AnyObject> =
                        msg_send![&*annotations, objectAtIndex: i];
                    let kind: Option<Retained<NSString>> = msg_send![&*annotation, type];
                    let kind = string(kind);
                    let value = match kind.as_str() {
                        "Link" => {
                            let Some(value) = link_value(document, &annotation, &remap) else {
                                continue;
                            };
                            value
                        }
                        "Widget" => {
                            let name: Option<Retained<NSString>> =
                                msg_send![&*annotation, fieldName];
                            let field_type: Option<Retained<NSString>> =
                                msg_send![&*annotation, widgetFieldType];
                            let value: Option<Retained<NSString>> =
                                msg_send![&*annotation, widgetStringValue];
                            let state: isize = msg_send![&*annotation, buttonWidgetState];
                            vec![
                                string(name),
                                string(field_type),
                                string(value),
                                state.to_string(),
                            ]
                        }
                        _ => continue,
                    };
                    let r: NSRect = msg_send![&*annotation, bounds];
                    result.push(Annotation {
                        kind,
                        bounds: [r.origin.x, r.origin.y, r.size.width, r.size.height]
                            .map(|v| (v * 1000.0).round() as i64),
                        value,
                    });
                }
                result.sort();
                result
            })
        })
        .collect()
}

fn link_value(
    document: &AnyObject,
    annotation: &AnyObject,
    remap: &impl Fn(usize) -> Option<usize>,
) -> Option<Vec<String>> {
    unsafe {
        let action: Option<Retained<AnyObject>> = msg_send![annotation, action];
        let class = action
            .as_ref()
            .map(|action| action.class().name().to_bytes())
            .unwrap_or_default();
        match (class, action.as_ref()) {
            (b"PDFActionURL", Some(action)) => {
                let url: Option<Retained<NSURL>> = msg_send![&**action, URL];
                return Some(vec![
                    "URL".into(),
                    string(url.and_then(|url| url.absoluteString())),
                ]);
            }
            (b"PDFActionRemoteGoTo", Some(action)) => {
                let url: Option<Retained<NSURL>> = msg_send![&**action, URL];
                let page: usize = msg_send![&**action, pageIndex];
                let p: objc2_foundation::NSPoint = msg_send![&**action, point];
                return Some(vec![
                    "Remote".into(),
                    string(url.and_then(|url| url.absoluteString())),
                    format!("{page}:{:.3}:{:.3}", p.x, p.y),
                ]);
            }
            (b"PDFActionNamed", Some(action)) => {
                let name: isize = msg_send![&**action, name];
                return Some(vec!["Named".into(), name.to_string()]);
            }
            _ => {}
        }
        let destination: Option<Retained<AnyObject>> = match (class, action.as_ref()) {
            (b"PDFActionGoTo", Some(action)) => msg_send![&**action, destination],
            _ => msg_send![annotation, destination],
        };
        if let Some(destination) = destination {
            let page: Option<Retained<AnyObject>> = msg_send![&*destination, page];
            if let Some(page) = page {
                let index: usize = msg_send![document, indexForPage: &*page];
                let index = remap(index)?;
                let point: objc2_foundation::NSPoint = msg_send![&*destination, point];
                return Some(vec![format!("Goto:{index}:{:.3}:{:.3}", point.x, point.y)]);
            }
        }
        Some(vec![String::from_utf8_lossy(class).into_owned()])
    }
}

fn string(value: Option<Retained<NSString>>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

fn is_page(object: &Object<'_>) -> bool {
    matches!(object, Object::Dict(dict) if dict.get::<Name<'_>>(b"Type").is_some_and(|name| name.as_ref() == b"Page"))
}

fn single_revision(bytes: &[u8]) -> bool {
    bytes
        .split(|byte| *byte == b'\n' || *byte == b'\r')
        .filter(|line| line.trim_ascii() == b"startxref")
        .take(2)
        .count()
        == 1
}
