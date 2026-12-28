use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use objc2::{
    msg_send,
    rc::{Allocated, Retained, autoreleasepool},
    runtime::{AnyClass, AnyObject, Bool},
};
use objc2_foundation::{NSBundle, NSData, NSString};

use hayro::hayro_syntax::object::{Name, Object};

use super::{FILE_LIMIT, FixedPdf, OutlineEntry, Page, SaveError};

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

fn open(bytes: &[u8], password: Option<&str>) -> Option<Retained<AnyObject>> {
    unsafe {
        let data = NSData::with_bytes(bytes);
        let allocated: Allocated<AnyObject> = msg_send![document_class()?, alloc];
        let doc: Option<Retained<AnyObject>> = msg_send![allocated, initWithData: &*data];
        let doc = doc?;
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

pub(super) fn save_copy(
    bytes: &[u8],
    pages: &[Page],
    destination: &Path,
    keep: &[usize],
) -> Result<(), SaveError> {
    match destination.symlink_metadata() {
        Ok(_) => return Err(SaveError::Exists),
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(SaveError::Io(error)),
        Err(_) => {}
    }
    if !bytes.trim_ascii_end().ends_with(b"%%EOF") {
        return Err(SaveError::Damaged);
    }
    if !single_revision(bytes) {
        return Err(SaveError::Unsupported);
    }
    autoreleasepool(|_| unsafe {
        let doc = open(bytes, None).ok_or(SaveError::Unsupported)?;
        let encrypted: Bool = msg_send![&*doc, isEncrypted];
        let allows_assembly: Bool = msg_send![&*doc, allowsDocumentAssembly];
        if encrypted.as_bool() || !allows_assembly.as_bool() {
            return Err(SaveError::Unsupported);
        }
        let count: usize = msg_send![&*doc, pageCount];
        if count != pages.len() {
            return Err(SaveError::Damaged);
        }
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
        publish(destination, bytes)
    })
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

fn publish(destination: &Path, bytes: &[u8]) -> Result<(), SaveError> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    struct TempFile(PathBuf);
    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let mut options = OpenOptions::new();
    use std::os::unix::fs::OpenOptionsExt;
    options.mode(0o600).create_new(true).write(true);
    let (file, mut writer) = loop {
        let serial = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path =
            destination.with_file_name(format!(".griffo-{}-{serial}.tmp", std::process::id()));
        match options.open(&path) {
            Ok(writer) => break (TempFile(path), writer),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(SaveError::Io(error)),
        }
    };
    writer
        .write_all(bytes)
        .and_then(|()| writer.sync_all())
        .map_err(SaveError::Io)?;
    drop(writer);
    fs::hard_link(&file.0, destination).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => SaveError::Exists,
        _ => SaveError::Io(error),
    })
}
