use std::{
    cell::RefCell,
    collections::VecDeque,
    ops::Range,
    path::PathBuf,
    ptr,
    sync::{Once, OnceLock},
};

use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class,
    rc::Retained,
    runtime::{NSObjectProtocol, ProtocolObject},
    sel,
};
use objc2_app_kit::{
    NSBitmapImageRep, NSClipView, NSColor, NSCompositingOperation, NSDeviceRGBColorSpace,
    NSDownArrowFunctionKey, NSDragOperation, NSDraggingDestination, NSDraggingInfo,
    NSEndFunctionKey, NSEvent, NSEventModifierFlags, NSHomeFunctionKey, NSImage, NSImageCacheMode,
    NSLeftArrowFunctionKey, NSMenuItem, NSMenuItemValidation, NSPageDownFunctionKey,
    NSPageUpFunctionKey, NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypeString, NSRectFill,
    NSRightArrowFunctionKey, NSUpArrowFunctionKey, NSView, NSViewBoundsDidChangeNotification,
};
use objc2_foundation::{
    NSArray, NSNotification, NSNotificationCenter, NSObject, NSPoint, NSRect, NSSize, NSString,
    NSURL,
};

use crate::document::{Glyph, Page, Raster, Theme, raster_bytes};

use super::{
    layout::{Layout, rect},
    paper::{Notice, gray, theme},
    worker::{RenderKey, Request},
};

const CACHE_BYTES: usize = 96 * 1024 * 1024;
static CI_DRAW_MARKER: OnceLock<Option<std::ffi::OsString>> = OnceLock::new();
static CI_DRAW_REPORTED: Once = Once::new();

struct Bitmap {
    key: RenderKey,
    image: Retained<NSImage>,
    bytes: usize,
    ci_fixture: bool,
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
    notice: Option<Notice>,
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
            if let Some(notice) = &self.ivars().borrow().notice {
                notice.tint(theme(self));
            }
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(clipDidScroll:))]
        fn clip_did_scroll(&self, _: &NSNotification) {
            self.setNeedsDisplayInRect(self.visibleRect());
            super::pump();
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if !self.scroll_key(event) {
                unsafe { objc2::msg_send![super(self), keyDown: event] }
            }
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
        #[allow(non_snake_case)]
        #[unsafe(method(validateMenuItem:))]
        fn validateMenuItem(&self, item: &NSMenuItem) -> bool {
            item.action() != Some(sel!(copy:)) || self.selected_range().is_some()
        }
    }

    unsafe impl NSDraggingDestination for Canvas {
        #[allow(non_snake_case)]
        #[unsafe(method(draggingEntered:))]
        fn draggingEntered(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            if dropped_file(sender).is_some() { NSDragOperation::Copy } else { NSDragOperation::None }
        }

        #[allow(non_snake_case)]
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
            notice: None,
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
        let origin = self.visibleRect().origin;
        let mut s = self.ivars().borrow_mut();
        let mut restore = None;
        if s.layout.width != size.width {
            let anchor = s.layout.anchor(origin.y);
            let x = origin.x * size.width / s.layout.width.max(1.0);
            s.layout = Layout::new(&s.pages, size.width);
            if let Some((slot, fraction)) = anchor {
                let frame = s.layout.frame(slot);
                restore = Some(NSPoint::new(
                    x,
                    frame.origin.y + frame.size.height * fraction,
                ));
            }
        }
        let height = s.layout.height.max(size.height);
        drop(s);
        self.setFrameSize(NSSize::new(size.width, height));
        if let Some(point) = restore {
            self.scrollPoint(point);
        }
        self.setNeedsDisplay(true);
    }

    pub fn watch_clip(&self, clip: &NSClipView) {
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                self,
                sel!(clipDidScroll:),
                Some(NSViewBoundsDidChangeNotification),
                Some(clip),
            );
        }
        clip.setPostsBoundsChangedNotifications(true);
    }

    #[allow(non_upper_case_globals)]
    fn scroll_key(&self, event: &NSEvent) -> bool {
        let modifiers = event.modifierFlags();
        if modifiers.intersects(
            NSEventModifierFlags::Command
                | NSEventModifierFlags::Option
                | NSEventModifierFlags::Control,
        ) {
            return false;
        }
        let Some(character) = event
            .charactersIgnoringModifiers()
            .and_then(|s| s.to_string().chars().next())
        else {
            return false;
        };
        let visible = self.visibleRect();
        let mut origin = visible.origin;
        let page = visible.size.height * 0.92;
        let line = 36.0;
        match character as u32 {
            NSUpArrowFunctionKey => origin.y -= line,
            NSDownArrowFunctionKey => origin.y += line,
            NSLeftArrowFunctionKey => origin.x -= line,
            NSRightArrowFunctionKey => origin.x += line,
            NSPageUpFunctionKey => origin.y -= page,
            NSPageDownFunctionKey => origin.y += page,
            NSHomeFunctionKey => origin.y = 0.0,
            NSEndFunctionKey => origin.y = self.bounds().size.height,
            code if code == u32::from(' ') => {
                origin.y += if modifiers.contains(NSEventModifierFlags::Shift) {
                    -page
                } else {
                    page
                }
            }
            _ => return false,
        }
        self.scrollPoint(origin);
        true
    }

    pub fn set_notice(&self, notice: Notice) {
        notice.tint(theme(self));
        self.ivars().borrow_mut().notice = Some(notice);
    }

    fn render_target(&self) -> (u32, Theme, Range<usize>) {
        let backing = self
            .window()
            .map_or(1.0, |window| window.backingScaleFactor());
        let magnification = self
            .enclosingScrollView()
            .map_or(1.0, |scroll| scroll.magnification());
        let visible = self.visibleRect();
        let width = (self.bounds().size.width * backing * magnification).ceil() as u32;
        let s = self.ivars().borrow();
        let visible = s.layout.visible(visible);
        let (width, slots) = raster_plan(&s.layout, visible, width.max(1));
        (width, theme(self), slots)
    }

    pub fn next(&self) -> Option<Request> {
        let (width, theme, slots) = self.render_target();
        let s = self.ivars().borrow();
        if let Some(selection) = &s.selection {
            let page = s.layout.page(selection.slot).index;
            if s.text.as_ref().is_none_or(|(indexed, _)| *indexed != page) {
                return Some(Request::Text(page));
            }
        }
        let visible = s.layout.visible(self.visibleRect());
        let before = slots.start..visible.start;
        let after = visible.end..slots.end;
        visible.chain(after).chain(before).find_map(|slot| {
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
        let (width, theme, slots) = self.render_target();
        let bytes = raster.rgba.len();
        let mut s = self.ivars().borrow_mut();
        let wanted = |candidate: RenderKey, layout: &Layout| {
            candidate.theme == theme
                && candidate.width == width
                && slots
                    .clone()
                    .any(|slot| layout.page(slot).index == candidate.page)
        };
        if !wanted(key, &s.layout) {
            return true;
        }
        let center = (raster.height / 2 * raster.width + raster.width / 2) * 4;
        let ci_fixture = key.page == 0
            && CI_DRAW_MARKER
                .get_or_init(|| std::env::var_os("GRIFFO_CI_DRAW_MARKER"))
                .is_some()
            && matches!(
                raster.rgba.get(center..center + 4),
                Some([r, g, b, 255]) if *r >= 200 && *g <= 40 && *b >= 200
            );
        let Some(image) = bitmap_image(raster) else {
            return false;
        };
        while s.bytes + bytes > CACHE_BYTES {
            let Some(index) = s
                .cache
                .iter()
                .position(|entry| !wanted(entry.key, &s.layout))
            else {
                return false;
            };
            let evicted = s.cache.remove(index).unwrap();
            s.bytes -= evicted.bytes;
        }
        s.bytes += bytes;
        s.cache.push_back(Bitmap {
            key,
            image,
            bytes,
            ci_fixture,
        });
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
        let (width, theme, _) = self.render_target();
        if self.ivars().borrow().pages.is_empty() {
            gray(theme, 0xFF, 0x1A).set();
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
                if bitmap.ci_fixture {
                    CI_DRAW_REPORTED.call_once(|| {
                        if let Some(path) = CI_DRAW_MARKER.get().and_then(Option::as_ref)
                            && let Err(error) = std::fs::write(path, b"pdf-drawn\n")
                        {
                            eprintln!("Could not report the CI PDF draw: {error}");
                        }
                    });
                }
                s.cache.push_back(bitmap);
            }
            if slot + 1 < s.layout.len() {
                let frame = s.layout.frame(slot);
                gray(theme, 0xDA, 0x3D).set();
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
            NSColor::colorWithWhite_alpha(0.32, 0.23).set();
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

fn raster_plan(layout: &Layout, visible: Range<usize>, mut width: u32) -> (u32, Range<usize>) {
    if visible.is_empty() {
        return (width, visible);
    }
    let charge = |width| {
        visible
            .clone()
            .map(|slot| raster_bytes(layout.page(slot), width))
            .sum::<usize>()
    };
    let mut bytes = charge(width);
    while width > 1 && bytes > CACHE_BYTES {
        let factor = (CACHE_BYTES as f64 / bytes as f64).sqrt().min(0.9);
        width = ((f64::from(width) * factor) as u32).max(1);
        bytes = charge(width);
    }
    let mut slots = visible;
    if slots.end < layout.len() {
        let next = raster_bytes(layout.page(slots.end), width);
        if bytes + next <= CACHE_BYTES {
            bytes += next;
            slots.end += 1;
        }
    }
    if let Some(previous) = slots.start.checked_sub(1)
        && bytes + raster_bytes(layout.page(previous), width) <= CACHE_BYTES
    {
        slots.start = previous;
    }
    (width, slots)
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
    image.setCacheMode(NSImageCacheMode::Never);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_rasters_share_one_cache_budget() {
        let page = Page {
            index: 0,
            width: 600.,
            height: 600.,
        };
        let layout = Layout::new(&[page; 4], 200.);
        let (width, slots) = raster_plan(&layout, 0..3, 8192);
        assert!(width < 8192);
        assert!(slots.end >= 3);
        assert!(
            slots
                .map(|slot| raster_bytes(layout.page(slot), width))
                .sum::<usize>()
                <= CACHE_BYTES
        );
    }
}
