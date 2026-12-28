use std::{cell::RefCell, collections::VecDeque, ops::Range, path::PathBuf, ptr};

use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class,
    rc::Retained,
    runtime::{NSObjectProtocol, ProtocolObject},
    sel,
};
use objc2_app_kit::{
    NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSBitmapImageRep,
    NSColor, NSCompositingOperation, NSDeviceRGBColorSpace, NSDragOperation, NSDraggingDestination,
    NSDraggingInfo, NSEvent, NSImage, NSMenuItem, NSMenuItemValidation, NSPasteboard,
    NSPasteboardTypeFileURL, NSPasteboardTypeString, NSRectFill, NSView,
};
use objc2_foundation::{NSArray, NSObject, NSPoint, NSRect, NSSize, NSString, NSURL};

use crate::document::{Glyph, Page, Raster, Theme};

use super::{
    layout::{Layout, rect},
    worker::{RenderKey, Request},
};

const CACHE_BYTES: usize = 96 * 1024 * 1024;

struct Bitmap {
    key: RenderKey,
    image: Retained<NSImage>,
    bytes: usize,
}

struct Selection {
    slot: usize,
    start: NSPoint,
    end: Option<NSPoint>,
}

pub(super) struct CanvasState {
    pages: Vec<Page>,
    layout: Layout,
    cache: VecDeque<Bitmap>,
    bytes: usize,
    failed: VecDeque<RenderKey>,
    text: Option<(usize, Vec<Glyph>)>,
    selection: Option<Selection>,
}

define_class!(
    #[unsafe(super(NSView, objc2_app_kit::NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoPageCanvas"]
    #[ivars = RefCell<CanvasState>]
    pub(super) struct Canvas;

    impl Canvas {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool { true }

        #[unsafe(method(isOpaque))]
        fn opaque(&self) -> bool { true }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool { true }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            self.paint(dirty);
            super::pump();
        }

        #[unsafe(method(viewDidChangeBackingProperties))]
        fn backing_changed(&self) {
            unsafe { objc2::msg_send![super(self), viewDidChangeBackingProperties] }
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { objc2::msg_send![super(self), viewDidChangeEffectiveAppearance] }
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if let Some(window) = self.window() {
                window.makeFirstResponder(Some(self));
            }
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            let mut s = self.ivars().borrow_mut();
            s.selection = s.layout.page_at(at.y).map(|slot| Selection {
                slot, start: s.layout.page_point(slot, at), end: None,
            });
            drop(s);
            self.setNeedsDisplay(true);
            super::pump();
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            let mut s = self.ivars().borrow_mut();
            if let Some(slot) = s.selection.as_ref().map(|selection| selection.slot) {
                let end = s.layout.page_point(slot, at);
                if let Some(selection) = &mut s.selection { selection.end = Some(end); }
            }
            drop(s);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(copy:))]
        fn copy(&self, _: Option<&NSObject>) {
            if let Some(text) = self.selected_text() {
                let pasteboard = NSPasteboard::generalPasteboard();
                pasteboard.clearContents();
                pasteboard.setString_forType(&NSString::from_str(&text), unsafe { NSPasteboardTypeString });
            }
        }

    }

    unsafe impl NSObjectProtocol for Canvas {}

    unsafe impl NSMenuItemValidation for Canvas {
        #[unsafe(method(validateMenuItem:))]
        fn validateMenuItem(&self, item: &NSMenuItem) -> bool {
            item.action() != Some(sel!(copy:)) || self.selected_range().is_some()
        }
    }

    unsafe impl NSDraggingDestination for Canvas {
        #[unsafe(method(draggingEntered:))]
        fn draggingEntered(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            if dropped_file(sender).is_some() { NSDragOperation::Copy } else { NSDragOperation::None }
        }

        #[unsafe(method(performDragOperation:))]
        fn performDragOperation(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            if let Some(path) = dropped_file(sender) {
                super::open(path);
                true
            } else { false }
        }
    }
);

impl Canvas {
    pub fn new(mtm: MainThreadMarker, size: NSSize, pages: Vec<Page>) -> Retained<Self> {
        let state = CanvasState {
            layout: Layout::new(&pages, size.width),
            pages,
            cache: VecDeque::new(),
            bytes: 0,
            failed: VecDeque::new(),
            text: None,
            selection: None,
        };
        let this = mtm.alloc::<Self>().set_ivars(RefCell::new(state));
        let view: Retained<Self> = unsafe {
            objc2::msg_send![super(this), initWithFrame: rect(0.0, 0.0, size.width, size.height)]
        };
        view.registerForDraggedTypes(&NSArray::from_slice(&[unsafe { NSPasteboardTypeFileURL }]));
        view.resize(size);
        view
    }

    pub fn resize(&self, size: NSSize) {
        let mut s = self.ivars().borrow_mut();
        if s.layout.width != size.width {
            s.layout = Layout::new(&s.pages, size.width);
        }
        let height = s.layout.height.max(size.height);
        drop(s);
        self.setFrameSize(NSSize::new(size.width, height));
        self.setNeedsDisplay(true);
    }

    fn theme(&self) -> Theme {
        let names =
            unsafe { NSArray::from_slice(&[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]) };
        let appearance = self
            .effectiveAppearance()
            .bestMatchFromAppearancesWithNames(&names);
        if appearance.as_deref() == Some(unsafe { NSAppearanceNameDarkAqua }) {
            Theme::Dark
        } else {
            Theme::Light
        }
    }

    fn render_target(&self) -> (u32, Theme) {
        let backing = self
            .window()
            .map_or(1.0, |window| window.backingScaleFactor());
        let magnification = self
            .enclosingScrollView()
            .map_or(1.0, |scroll| scroll.magnification());
        (
            (self.bounds().size.width * backing * magnification).ceil() as u32,
            self.theme(),
        )
    }

    pub fn next(&self) -> Option<Request> {
        let (width, theme) = self.render_target();
        let s = self.ivars().borrow();
        if let Some(selection) = &s.selection {
            let page = s.layout.page(selection.slot).index;
            if s.text.as_ref().is_none_or(|(indexed, _)| *indexed != page) {
                return Some(Request::Text(page));
            }
        }
        let visible = s.layout.visible(self.visibleRect());
        if visible.is_empty() {
            return None;
        }
        let next = (visible.end < s.layout.len()).then_some(visible.end);
        let previous = visible.start.checked_sub(1);
        visible.chain(next).chain(previous).find_map(|slot| {
            let key = RenderKey {
                page: s.layout.page(slot).index,
                width,
                theme,
            };
            (!s.cache.iter().any(|bitmap| bitmap.key == key) && !s.failed.contains(&key))
                .then_some(Request::Render(key))
        })
    }

    pub fn bitmap(&self, key: RenderKey, raster: Raster) -> bool {
        let bytes = raster.rgba.len();
        let Some(image) = bitmap_image(raster) else {
            return false;
        };
        let mut s = self.ivars().borrow_mut();
        while s.bytes + bytes > CACHE_BYTES {
            let Some(evicted) = s.cache.pop_front() else {
                return false;
            };
            s.bytes -= evicted.bytes;
        }
        s.bytes += bytes;
        s.cache.push_back(Bitmap { key, image, bytes });
        drop(s);
        self.setNeedsDisplay(true);
        true
    }

    pub fn render_failed(&self, key: RenderKey) -> bool {
        let mut s = self.ivars().borrow_mut();
        let first = s.failed.is_empty();
        if s.failed.len() == 16 {
            s.failed.pop_front();
        }
        s.failed.push_back(key);
        first
    }

    pub fn text(&self, page: usize, glyphs: Vec<Glyph>) {
        self.ivars().borrow_mut().text = Some((page, glyphs));
        self.setNeedsDisplay(true);
    }

    fn paint(&self, dirty: NSRect) {
        let (width, theme) = self.render_target();
        if self.ivars().borrow().pages.is_empty() {
            NSColor::windowBackgroundColor().set();
            NSRectFill(dirty);
            return;
        }
        NSColor::whiteColor().set();
        NSRectFill(dirty);
        let mut s = self.ivars().borrow_mut();
        for slot in s.layout.visible(dirty) {
            let page = s.layout.page(slot).index;
            let key = RenderKey { page, width, theme };
            let index = s
                .cache
                .iter()
                .position(|bitmap| bitmap.key == key)
                .or_else(|| {
                    s.cache
                        .iter()
                        .rposition(|bitmap| bitmap.key.page == page && bitmap.key.theme == theme)
                });
            if let Some(bitmap) = index.and_then(|i| s.cache.remove(i)) {
                unsafe {
                    bitmap
                        .image
                        .drawInRect_fromRect_operation_fraction_respectFlipped_hints(
                            s.layout.frame(slot),
                            rect(0.0, 0.0, 0.0, 0.0),
                            NSCompositingOperation::SourceOver,
                            1.0,
                            true,
                            None,
                        );
                }
                s.cache.push_back(bitmap);
            }
            if slot + 1 < s.layout.len() {
                let frame = s.layout.frame(slot);
                NSColor::colorWithWhite_alpha(0.82, 1.0).set();
                NSRectFill(rect(
                    0.0,
                    frame.origin.y + frame.size.height,
                    frame.size.width,
                    1.0,
                ));
            }
        }
        if let Some((slot, range)) = selection_range(&s) {
            let frame = s.layout.frame(slot);
            let scale = frame.size.width / s.layout.page(slot).width;
            let glyphs = &s.text.as_ref().unwrap().1;
            NSColor::colorWithWhite_alpha(0.40, 0.25).set();
            for glyph in &glyphs[range] {
                NSRectFill(rect(
                    glyph.x * scale,
                    frame.origin.y + glyph.y * scale,
                    glyph.width * scale,
                    glyph.height * scale,
                ));
            }
        }
    }

    fn selected_range(&self) -> Option<(usize, Range<usize>)> {
        selection_range(&self.ivars().borrow())
    }

    fn selected_text(&self) -> Option<String> {
        let s = self.ivars().borrow();
        let (_, range) = selection_range(&s)?;
        let mut selected = String::new();
        for (i, glyph) in s.text.as_ref()?.1[range].iter().enumerate() {
            if i > 0 {
                selected.push_str(glyph.separator);
            }
            selected.push_str(&glyph.text);
        }
        Some(selected)
    }
}

fn selection_range(s: &CanvasState) -> Option<(usize, Range<usize>)> {
    let selection = s.selection.as_ref()?;
    let (page, glyphs) = s.text.as_ref()?;
    if *page != s.layout.page(selection.slot).index {
        return None;
    }
    let end = selection.end?;
    let start = nearest(glyphs, selection.start)?;
    let end = nearest(glyphs, end)?;
    Some((selection.slot, start.min(end)..start.max(end) + 1))
}

fn nearest(glyphs: &[Glyph], point: NSPoint) -> Option<usize> {
    glyphs
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            let distance = |g: &Glyph| {
                let dx = point.x - (g.x + g.width / 2.0);
                let dy = point.y - (g.y + g.height / 2.0);
                dx * dx + dy * dy
            };
            distance(a).total_cmp(&distance(b))
        })
        .map(|(i, _)| i)
}

fn bitmap_image(raster: Raster) -> Option<Retained<NSImage>> {
    let (w, h) = (raster.width as isize, raster.height as isize);
    let bitmap = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(), ptr::null_mut(), w, h, 8, 4, true, false,
            NSDeviceRGBColorSpace, w * 4, 32,
        )
    }?;
    let dst = bitmap.bitmapData();
    if dst.is_null() {
        return None;
    }
    unsafe { ptr::copy_nonoverlapping(raster.rgba.as_ptr(), dst, raster.rgba.len()) }
    let image = NSImage::initWithSize(NSImage::alloc(), NSSize::new(w as f64, h as f64));
    image.addRepresentation(&bitmap);
    Some(image)
}

fn dropped_file(sender: &ProtocolObject<dyn NSDraggingInfo>) -> Option<PathBuf> {
    let value = sender
        .draggingPasteboard()
        .stringForType(unsafe { NSPasteboardTypeFileURL })?;
    NSURL::URLWithString(&value)
        .filter(|url| url.isFileURL())?
        .path()
        .map(|path| PathBuf::from(path.to_string()))
}
