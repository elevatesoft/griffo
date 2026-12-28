use std::sync::OnceLock;

use objc2::{
    msg_send,
    rc::{Allocated, Retained, autoreleasepool},
    runtime::{AnyClass, AnyObject, Bool},
};
use objc2_foundation::{NSBundle, NSData, NSString};

use super::OutlineEntry;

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
