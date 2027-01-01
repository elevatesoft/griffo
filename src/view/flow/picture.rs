use std::{
    cell::RefCell,
    collections::VecDeque,
    ffi::c_void,
    fs::File,
    sync::{Arc, Mutex, Weak},
};

use objc2::{
    AllocAnyThread, DefinedClass, Encoding, MainThreadMarker, MainThreadOnly, RefEncode,
    define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{AnyObject, NSObjectProtocol},
};
use objc2_app_kit::{NSBitmapImageRep, NSTextAttachmentCell, NSTextAttachmentCellProtocol, NSView};
use objc2_foundation::{NSData, NSDictionary, NSNumber, NSRect, NSSize, NSString};

use crate::document::flow::Picture;

const CACHE_BYTES: usize = 48 * 1024 * 1024;

#[repr(C)]
struct CGImage(c_void);
unsafe impl RefEncode for CGImage {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: *const c_void);
}

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    fn CGImageSourceCreateWithData(
        data: &NSData,
        options: Option<&NSDictionary<NSString, AnyObject>>,
    ) -> *mut c_void;
    fn CGImageSourceCreateThumbnailAtIndex(
        source: *mut c_void,
        index: usize,
        options: &NSDictionary<NSString, AnyObject>,
    ) -> *mut CGImage;
    static kCGImageSourceCreateThumbnailFromImageAlways: &'static NSString;
    static kCGImageSourceCreateThumbnailWithTransform: &'static NSString;
    static kCGImageSourceThumbnailMaxPixelSize: &'static NSString;
}

struct Drawn {
    archive: Weak<Mutex<zip::ZipArchive<File>>>,
    index: usize,
    side: u32,
    bitmap: Retained<NSBitmapImageRep>,
    bytes: usize,
}

thread_local! {
    static DRAWN: RefCell<VecDeque<Drawn>> = const { RefCell::new(VecDeque::new()) };
}

pub(super) struct PictureState {
    picture: Picture,
    size: NSSize,
}

define_class!(
    #[unsafe(super(NSTextAttachmentCell))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoPictureCell"]
    #[ivars = PictureState]
    pub(super) struct PictureCell;

    unsafe impl NSObjectProtocol for PictureCell {}
    unsafe impl NSTextAttachmentCellProtocol for PictureCell {}

    impl PictureCell {
        #[unsafe(method(cellSize))]
        fn size(&self) -> NSSize { self.ivars().size }

        #[unsafe(method(drawWithFrame:inView:))]
        fn draw(&self, frame: NSRect, view: Option<&NSView>) {
            let scale = view.and_then(|v| v.window()).map_or(2.0, |w| w.backingScaleFactor());
            let side = (frame.size.width.max(frame.size.height) * scale).ceil() as u32;
            if let Some(bitmap) = bitmap(&self.ivars().picture, side.max(1)) {
                let none: Option<&AnyObject> = None;
                unsafe {
                    let _: bool = msg_send![
                        &*bitmap,
                        drawInRect: frame,
                        fromRect: NSRect::ZERO,
                        operation: 2usize,
                        fraction: 1.0f64,
                        respectFlipped: true,
                        hints: none
                    ];
                }
            }
        }
    }
);

impl PictureCell {
    pub(super) fn new(mtm: MainThreadMarker, picture: Picture, size: NSSize) -> Retained<Self> {
        let cell = mtm
            .alloc::<Self>()
            .set_ivars(PictureState { picture, size });
        unsafe { msg_send![super(cell), init] }
    }
}

fn bitmap(picture: &Picture, side: u32) -> Option<Retained<NSBitmapImageRep>> {
    let Picture::Archived(archive, index) = picture else {
        return None;
    };
    DRAWN.with_borrow_mut(|drawn| {
        if let Some(i) = drawn.iter().position(|d| {
            d.archive.as_ptr() == Arc::as_ptr(archive) && d.index == *index && d.side == side
        }) && let Some(hit) = drawn.remove(i)
        {
            let bitmap = hit.bitmap.clone();
            drawn.push_back(hit);
            return Some(bitmap);
        }
        let bitmap = autoreleasepool(|_| decode(&picture.load()?, side))?;
        let bytes = (bitmap.bytesPerRow() * bitmap.pixelsHigh()).max(0) as usize;
        drawn.push_back(Drawn {
            archive: Arc::downgrade(archive),
            index: *index,
            side,
            bitmap: bitmap.clone(),
            bytes,
        });
        while drawn.len() > 1 && drawn.iter().map(|d| d.bytes).sum::<usize>() > CACHE_BYTES {
            drawn.pop_front();
        }
        Some(bitmap)
    })
}

fn decode(data: &[u8], side: u32) -> Option<Retained<NSBitmapImageRep>> {
    unsafe {
        let yes = NSNumber::new_bool(true);
        let side = NSNumber::new_u32(side);
        let options: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::from_slices(
            &[
                kCGImageSourceCreateThumbnailFromImageAlways,
                kCGImageSourceCreateThumbnailWithTransform,
                kCGImageSourceThumbnailMaxPixelSize,
            ],
            &[&**yes, &**yes, &**side],
        );
        let source = CGImageSourceCreateWithData(&NSData::with_bytes(data), None);
        if source.is_null() {
            return None;
        }
        let image = CGImageSourceCreateThumbnailAtIndex(source, 0, &options);
        CFRelease(source);
        if image.is_null() {
            return None;
        }
        let bitmap: Option<Retained<NSBitmapImageRep>> =
            msg_send![NSBitmapImageRep::alloc(), initWithCGImage: image];
        CFRelease(image.cast());
        bitmap
    }
}
