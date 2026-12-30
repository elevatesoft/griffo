use std::{
    cell::RefCell,
    collections::{HashSet, VecDeque},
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
    NSBezierPath, NSBitmapImageRep, NSClipView, NSColorSpace, NSCompositingOperation,
    NSDeviceRGBColorSpace, NSDownArrowFunctionKey, NSDragOperation, NSDraggingDestination,
    NSDraggingInfo, NSEndFunctionKey, NSEvent, NSEventModifierFlags, NSHomeFunctionKey, NSImage,
    NSImageCacheMode, NSLeftArrowFunctionKey, NSMenuItem, NSMenuItemValidation,
    NSPageDownFunctionKey, NSPageUpFunctionKey, NSPasteboard, NSPasteboardTypeFileURL,
    NSPasteboardTypeString, NSRectFill, NSRightArrowFunctionKey, NSScrollView,
    NSUpArrowFunctionKey, NSView, NSViewBoundsDidChangeNotification,
};
use objc2_foundation::{
    NSArray, NSNotification, NSNotificationCenter, NSObject, NSPoint, NSRect, NSSize, NSString,
    NSURL,
};

use crate::{
    colors::{Rgb, ink, paper},
    document::{Glyph, Page, PageRect, Raster, SearchHit, Theme, raster_bytes},
    find::Find,
};

use super::{
    layout::{Layout, rect},
    margins::{self, Margins, Mode},
    paper::{Notice, Weight, color, hairline, label, secondary, theme},
    prefs,
    worker::{RenderKey, Request},
};

const CACHE_BYTES: usize = 96 * 1024 * 1024;
static CI_DRAW_MARKER: OnceLock<Option<std::ffi::OsString>> = OnceLock::new();
static CI_DRAW_REPORTED: Once = Once::new();

struct Bitmap {
    key: RenderKey,
    rep: Retained<NSBitmapImageRep>,
    image: Retained<NSImage>,
    bytes: usize,
    ci_fixture: bool,
    crop_check: Option<(PageRect, bool)>,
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
    unreadable: HashSet<usize>,
    text: Option<(usize, Vec<Glyph>)>,
    selection: Option<Selection>,
    notice: Option<Notice>,
    find: Option<Find>,
    margins: Margins,
    live_scroll: bool,
    refused_crops: HashSet<usize>,
    deferred_layout: bool,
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

        #[unsafe(method(clipDidScroll:))]
        fn clip_did_scroll(&self, _: &NSNotification) {
            self.setNeedsDisplayInRect(self.visibleRect());
            super::scrolled();
            super::pump();
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if !self.scroll_key(event) {
                unsafe { objc2::msg_send![super(self), keyDown: event] }
            }
        }

        #[unsafe(method(marginScrollBegan:))]
        fn margin_scroll_began(&self, _: &NSNotification) {
            self.ivars().borrow_mut().live_scroll = true;
        }

        #[unsafe(method(marginScrollEnded:))]
        fn margin_scroll_ended(&self, _: &NSNotification) {
            let changed = {
                let mut s = self.ivars().borrow_mut();
                let CanvasState { pages, margins, live_scroll, .. } = &mut *s;
                *live_scroll = false;
                let changed = margins.finish_scroll(pages);
                std::mem::take(&mut s.deferred_layout) || changed
            };
            if changed {
                super::pdf_margins_changed();
            } else {
                super::pump();
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if let Some(window) = self.window() {
                window.makeFirstResponder(Some(self));
            }
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            let (width, theme, _) = self.render_target();
            let mut s = self.ivars().borrow_mut();
            s.selection = s.layout.page_at(at.y).map(|slot| Selection {
                slot, start: s.page_point(slot, width, theme, at), end: None,
            });
            drop(s);
            self.setNeedsDisplay(true);
            super::pump();
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            let (width, theme, _) = self.render_target();
            let mut s = self.ivars().borrow_mut();
            if let Some(slot) = s.selection.as_ref().map(|selection| selection.slot) {
                let end = s.page_point(slot, width, theme, at);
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
            margins: Margins::new(&pages),
            pages,
            cache: VecDeque::new(),
            bytes: 0,
            unreadable: HashSet::new(),
            text: None,
            selection: None,
            notice: None,
            find: None,
            live_scroll: false,
            refused_crops: HashSet::new(),
            deferred_layout: false,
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
        self.relayout(size, false);
    }

    fn relayout(&self, size: NSSize, force: bool) {
        let origin = self.visibleRect().origin;
        let mut s = self.ivars().borrow_mut();
        let mut restore = None;
        if force || s.layout.width != size.width {
            let anchor = s.layout.anchor(origin.y);
            let x = origin.x * size.width / s.layout.width.max(1.0);
            let source = anchor.map(|(slot, _)| s.layout.page_point(slot, origin).y);
            s.layout = s.layout_pages(&s.pages, size.width);
            if let Some((slot, fraction)) = anchor {
                let frame = s.layout.frame(slot);
                restore = Some(NSPoint::new(
                    x,
                    if force || s.margins.mode != Mode::Original {
                        s.layout.source_y(slot, source.unwrap())
                    } else {
                        frame.origin.y + frame.size.height * fraction
                    },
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

    pub fn watch_margin_scroll(&self, scroll: &NSScrollView) {
        unsafe {
            let center = NSNotificationCenter::defaultCenter();
            center.addObserver_selector_name_object(
                self,
                sel!(marginScrollBegan:),
                Some(objc2_app_kit::NSScrollViewWillStartLiveScrollNotification),
                Some(scroll),
            );
            center.addObserver_selector_name_object(
                self,
                sel!(marginScrollEnded:),
                Some(objc2_app_kit::NSScrollViewDidEndLiveScrollNotification),
                Some(scroll),
            );
        }
    }

    pub fn margin_mode(&self, mode: Mode) -> bool {
        let visible = self.visibleRect();
        let mut s = self.ivars().borrow_mut();
        let slots = s.layout.visible(visible);
        let CanvasState { pages, margins, .. } = &mut *s;
        if pages.is_empty() || margins.mode == mode {
            return false;
        }
        margins.change(mode, pages, slots);
        true
    }

    pub fn margin_width_fraction(&self) -> f64 {
        self.ivars().borrow().margins.width_fraction()
    }

    pub fn trims_margins(&self) -> bool {
        self.ivars().borrow().margins.mode != Mode::Original
    }

    pub fn layout_margins(&self, size: NSSize) {
        self.relayout(size, true);
    }

    pub fn margin_request(&self, document: u64) -> Option<Request> {
        let s = self.ivars().borrow();
        if s.live_scroll {
            return None;
        }
        s.margins
            .next(&s.pages, s.layout.visible(self.visibleRect()))
            .map(|page| Request::MeasureMargins(document, page))
    }

    pub fn received_margins(
        &self,
        page: usize,
        bounds: Option<crate::document::PageContentBounds>,
    ) -> bool {
        let mut s = self.ivars().borrow_mut();
        let CanvasState {
            pages,
            margins,
            live_scroll,
            ..
        } = &mut *s;
        margins.record(page, bounds, pages, *live_scroll)
    }

    pub fn margins_ready(&self) -> bool {
        let s = self.ivars().borrow();
        s.margins
            .ready(&s.pages, s.layout.visible(self.visibleRect()))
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
        self.ivars().borrow_mut().notice = Some(notice);
    }

    pub fn page_indices(&self) -> Vec<usize> {
        self.ivars()
            .borrow()
            .pages
            .iter()
            .map(|page| page.index)
            .collect()
    }

    pub fn pages(&self) -> Vec<Page> {
        self.ivars().borrow().pages.clone()
    }

    pub fn has_unreadable(&self) -> bool {
        !self.ivars().borrow().unreadable.is_empty()
    }

    pub fn current(&self) -> usize {
        let visible = self.visibleRect();
        let y = visible.origin.y + visible.size.height * 0.3;
        self.ivars()
            .borrow()
            .layout
            .anchor(y)
            .map_or(0, |(slot, _)| slot)
    }

    pub fn place(&self) -> (usize, f64) {
        let y = self.visibleRect().origin.y;
        self.ivars().borrow().layout.anchor(y).unwrap_or((0, 0.0))
    }

    pub fn go_to(&self, slot: usize, fraction: f64) {
        let s = self.ivars().borrow();
        if slot >= s.layout.len() {
            return;
        }
        let frame = s.layout.frame(slot);
        drop(s);
        let x = self.visibleRect().origin.x;
        self.scrollPoint(NSPoint::new(
            x,
            (frame.origin.y + frame.size.height * fraction).ceil(),
        ));
    }

    pub fn set_pages(&self, pages: Vec<Page>) {
        let (slot, fraction) = self.place();
        let mut s = self.ivars().borrow_mut();
        let here = s.pages.get(slot).map_or(0, |page| page.index);
        let kept = pages.iter().position(|page| page.index == here);
        let slot = kept
            .or_else(|| pages.iter().position(|page| page.index > here))
            .unwrap_or(pages.len().saturating_sub(1));
        let width = s.layout.width;
        s.layout = s.layout_pages(&pages, width);
        s.pages = pages;
        s.selection = None;
        let height = s.layout.height;
        drop(s);
        let visible = self
            .enclosingScrollView()
            .map_or(0.0, |scroll| scroll.bounds().size.height);
        self.setFrameSize(NSSize::new(width, height.max(visible)));
        self.go_to(slot, if kept.is_some() { fraction } else { 0.0 });
        self.setNeedsDisplay(true);
    }

    pub fn ready(&self) -> bool {
        if !self.margins_ready() {
            return false;
        }
        let (width, theme, _) = self.render_target();
        let s = self.ivars().borrow();
        s.layout.visible(self.visibleRect()).all(|slot| {
            let page = s.layout.page(slot).index;
            s.unreadable.contains(&page)
                || s.cache
                    .iter()
                    .any(|b| b.key == RenderKey { page, width, theme })
        })
    }

    pub fn start_find(&self, token: u64, query: Option<String>) {
        let pages = self.page_indices();
        let from = self.current();
        self.ivars().borrow_mut().find = query.map(|query| Find::new(token, query, &pages, from));
        self.setNeedsDisplay(true);
    }

    pub fn find_request(&self) -> Option<Request> {
        let s = self.ivars().borrow();
        let find = s.find.as_ref()?;
        find.next_page()
            .map(|page| Request::SearchPage(find.token, page, find.query.clone()))
    }

    pub fn found(&self, token: u64, page: usize, hits: Vec<SearchHit>) {
        let mut s = self.ivars().borrow_mut();
        let first = s
            .find
            .as_mut()
            .is_some_and(|find| find.token == token && find.receive(page, hits));
        drop(s);
        if first {
            self.show_match();
        }
        self.setNeedsDisplay(true);
    }

    pub fn step_find(&self, forward: bool) {
        let pages = self.page_indices();
        if let Some(find) = &mut self.ivars().borrow_mut().find {
            find.step(forward, &pages);
        }
        self.show_match();
        self.setNeedsDisplay(true);
    }

    pub fn query(&self) -> Option<String> {
        self.ivars()
            .borrow()
            .find
            .as_ref()
            .map(|find| find.query.clone())
    }

    pub fn find_status(&self) -> Option<String> {
        let pages = self.page_indices();
        let s = self.ivars().borrow();
        let find = s.find.as_ref()?;
        let (position, total) = find.position(&pages);
        Some(if find.query.trim().is_empty() {
            String::new()
        } else if !find.done() {
            "Searching".into()
        } else if total == 0 {
            "Not found".into()
        } else {
            format!("{position} of {total}")
        })
    }

    fn show_match(&self) {
        let (width, theme, _) = self.render_target();
        let mut s = self.ivars().borrow_mut();
        let Some(find) = &s.find else { return };
        let (Some((page, _)), Some(hit)) = (find.current, find.current_hit()) else {
            return;
        };
        let (Some(slot), Some(first)) = (
            s.pages.iter().position(|p| p.index == page),
            hit.rects.first(),
        ) else {
            return;
        };
        let first = *first;
        let at = mapped_rect(
            s.image_frame(slot, width, theme),
            s.layout.page(slot),
            &first,
        );
        drop(s);
        let visible = self.visibleRect();
        let inside = at.origin.y >= visible.origin.y + 24.0
            && at.origin.y + at.size.height <= visible.origin.y + visible.size.height - 24.0
            && at.origin.x >= visible.origin.x
            && at.origin.x + at.size.width <= visible.origin.x + visible.size.width;
        if !inside {
            let x = if self.bounds().size.width > visible.size.width + 1.0 {
                at.origin.x - visible.size.width / 3.0
            } else {
                visible.origin.x
            };
            self.scrollPoint(NSPoint::new(
                x.max(0.0),
                at.origin.y - visible.size.height / 3.0,
            ));
        }
    }

    fn render_target(&self) -> (u32, Theme, Range<usize>) {
        let backing = self
            .window()
            .map_or(1.0, |window| window.backingScaleFactor());
        let magnification = self
            .enclosingScrollView()
            .map_or(1.0, |scroll| scroll.magnification());
        let visible = self.visibleRect();
        let s = self.ivars().borrow();
        let width = (s.layout.scale_width() * backing * magnification).ceil() as u32;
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
            (!s.cache.iter().any(|bitmap| bitmap.key == key) && !s.unreadable.contains(&key.page))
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
        let size = NSSize::new(raster.width as f64, raster.height as f64);
        let Some(rep) = bitmap_rep(raster) else {
            return false;
        };
        let image = rep_image(&rep, size);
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
            rep,
            image,
            bytes,
            ci_fixture,
            crop_check: None,
        });
        drop(s);
        self.setNeedsDisplay(true);
        true
    }

    pub fn mark_unreadable(&self, page: usize) {
        self.ivars().borrow_mut().unreadable.insert(page);
        self.setNeedsDisplay(true);
    }

    pub fn text(&self, page: usize, glyphs: Vec<Glyph>) {
        self.ivars().borrow_mut().text = Some((page, glyphs));
        self.setNeedsDisplay(true);
    }

    fn paint(&self, dirty: NSRect) {
        let (width, theme, _) = self.render_target();
        color(paper(theme)).set();
        NSRectFill(dirty);
        let mut s = self.ivars().borrow_mut();
        if let Some(notice) = &s.notice {
            let size = self.bounds().size;
            notice.paint(size.width, size.height, theme);
        }
        let marks = prefs::marks(theme);
        let mut refused = false;
        for slot in s.layout.visible(dirty) {
            let page = s.layout.page(slot).index;
            let frame = s.layout.frame(slot);
            let index = s.bitmap_index(RenderKey { page, width, theme });
            if let Some(mut bitmap) = index.and_then(|i| s.cache.remove(i)) {
                let page_geometry = s.layout.page(slot);
                let crop = s.layout.crop(slot);
                let trimmed = crop != margins::full(page_geometry);
                let safe = !trimmed || bitmap.check_crop(page_geometry, crop);
                if !safe {
                    refused |= s.refused_crops.insert(page);
                }
                let image_frame = s.layout.image_frame(slot, safe);
                let clip = safe && trimmed;
                if clip {
                    objc2_app_kit::NSGraphicsContext::saveGraphicsState_class();
                    NSBezierPath::clipRect(frame);
                }
                draw_image(&bitmap.image, image_frame);
                let recolour = |rects: &[PageRect], back: Rgb, fore: Rgb, outline: bool| {
                    for rect in rects {
                        let at = mapped_rect(image_frame, page_geometry, rect);
                        repaint(&bitmap.rep, image_frame, at, theme, back, fore);
                        if outline {
                            color(ink(theme)).set();
                            let edge = NSBezierPath::bezierPathWithRect(at);
                            edge.setLineWidth(2.0);
                            edge.stroke();
                        }
                    }
                };
                if let Some((selected, range)) = selection_range(&s)
                    && selected == slot
                {
                    let lines = line_rects(s.text.as_ref().unwrap().1[range].iter().map(|glyph| {
                        PageRect {
                            x: glyph.x,
                            y: glyph.y,
                            width: glyph.width,
                            height: glyph.height,
                        }
                    }));
                    recolour(&lines, marks.select, marks.select_ink, false);
                }
                if let Some(find) = &s.find {
                    for (index, hit) in find.on_page(page).iter().enumerate() {
                        if find.current != Some((page, index)) {
                            recolour(
                                &line_rects(hit.rects.iter().copied()),
                                marks.select,
                                marks.select_ink,
                                false,
                            );
                        }
                    }
                    if let Some(hit) = find
                        .current_hit()
                        .filter(|_| find.current.unwrap().0 == page)
                    {
                        recolour(
                            &line_rects(hit.rects.iter().copied()),
                            marks.accent,
                            paper(theme),
                            marks.outline_current,
                        );
                    }
                }
                if clip {
                    objc2_app_kit::NSGraphicsContext::restoreGraphicsState_class();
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
            } else if s.unreadable.contains(&page) {
                label(
                    "This page can’t be read.",
                    13.0,
                    Weight::Regular,
                    secondary(theme),
                )
                .draw(
                    frame.size.width * 0.13,
                    frame.origin.y + frame.size.width * 0.08,
                );
            }
            if slot + 1 < s.layout.len() {
                color(hairline(theme)).set();
                NSRectFill(rect(
                    0.0,
                    frame.origin.y + frame.size.height,
                    frame.size.width,
                    1.0,
                ));
            }
        }
        if refused {
            if s.live_scroll {
                s.deferred_layout = true;
            } else {
                dispatch2::DispatchQueue::main().exec_async(super::pdf_margins_changed);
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

impl CanvasState {
    fn layout_pages(&self, pages: &[Page], width: f64) -> Layout {
        if self.margins.mode == Mode::Original {
            return Layout::new(pages, width);
        }
        Layout::with_crops(pages, width, self.margins.width_fraction(), |page| {
            if self.refused_crops.contains(&page.index) || self.unreadable.contains(&page.index) {
                margins::full(page)
            } else {
                self.margins.crop(page)
            }
        })
    }

    fn bitmap_index(&self, key: RenderKey) -> Option<usize> {
        self.cache
            .iter()
            .position(|bitmap| bitmap.key == key)
            .or_else(|| {
                self.cache.iter().rposition(|bitmap| {
                    bitmap.key.page == key.page && bitmap.key.theme == key.theme
                })
            })
    }

    fn image_frame(&mut self, slot: usize, width: u32, theme: Theme) -> NSRect {
        let page = self.layout.page(slot);
        let crop = self.layout.crop(slot);
        let safe = crop == margins::full(page)
            || self
                .bitmap_index(RenderKey {
                    page: page.index,
                    width,
                    theme,
                })
                .is_none_or(|i| self.cache[i].check_crop(page, crop));
        self.layout.image_frame(slot, safe)
    }

    fn page_point(&mut self, slot: usize, width: u32, theme: Theme, at: NSPoint) -> NSPoint {
        let frame = self.image_frame(slot, width, theme);
        let scale = self.layout.page(slot).width / frame.size.width;
        NSPoint::new(
            (at.x - frame.origin.x) * scale,
            (at.y - frame.origin.y) * scale,
        )
    }
}

fn mapped_rect(frame: NSRect, page: Page, at: &PageRect) -> NSRect {
    let scale = frame.size.width / page.width;
    rect(
        frame.origin.x + at.x * scale - 1.0,
        frame.origin.y + at.y * scale - 1.0,
        at.width * scale + 2.0,
        at.height * scale + 2.0,
    )
}

impl Bitmap {
    fn check_crop(&mut self, page: Page, crop: PageRect) -> bool {
        if let Some((previous, result)) = self.crop_check
            && previous == crop
        {
            return result;
        }
        let (wide, high) = (
            self.rep.pixelsWide() as usize,
            self.rep.pixelsHigh() as usize,
        );
        let data = self.rep.bitmapData();
        let ok = !data.is_null()
            && self.rep.bytesPerRow() as usize == wide * 4
            && page.crop_is_clear(
                crop,
                (wide, high),
                unsafe { std::slice::from_raw_parts(data, wide * high * 4) },
                self.key.theme,
            );
        self.crop_check = Some((crop, ok));
        ok
    }
}

fn line_rects(rects: impl IntoIterator<Item = PageRect>) -> Vec<PageRect> {
    let mut lines: Vec<PageRect> = Vec::new();
    for next in rects {
        if let Some(line) = lines.last_mut() {
            let top = line.y.max(next.y);
            let bottom = (line.y + line.height).min(next.y + next.height);
            let near =
                next.x + next.width >= line.x && next.x <= line.x + line.width + line.height * 2.0;
            if near && bottom - top > 0.3 * line.height.min(next.height) {
                let right = (line.x + line.width).max(next.x + next.width);
                let bottom = (line.y + line.height).max(next.y + next.height);
                line.x = line.x.min(next.x);
                line.y = line.y.min(next.y);
                line.width = right - line.x;
                line.height = bottom - line.y;
                continue;
            }
        }
        lines.push(next);
    }
    lines
}

fn draw_image(image: &NSImage, frame: NSRect) {
    unsafe {
        image.drawInRect_fromRect_operation_fraction_respectFlipped_hints(
            frame,
            rect(0.0, 0.0, 0.0, 0.0),
            NSCompositingOperation::SourceOver,
            1.0,
            true,
            None,
        );
    }
}

fn repaint(rep: &NSBitmapImageRep, frame: NSRect, at: NSRect, theme: Theme, back: Rgb, fore: Rgb) {
    let (wide, high) = (rep.pixelsWide() as usize, rep.pixelsHigh() as usize);
    let (sx, sy) = (
        wide as f64 / frame.size.width,
        high as f64 / frame.size.height,
    );
    let edge = |value: f64, limit: usize| (value.round().max(0.0) as usize).min(limit);
    let left = edge((at.origin.x - frame.origin.x) * sx, wide);
    let right = edge((at.origin.x + at.size.width - frame.origin.x) * sx, wide);
    let top = edge((at.origin.y - frame.origin.y) * sy, high);
    let bottom = edge((at.origin.y + at.size.height - frame.origin.y) * sy, high);
    let source = rep.bitmapData();
    if left >= right || top >= bottom || source.is_null() {
        return;
    }
    let row = rep.bytesPerRow() as usize;
    let lines = (top..bottom)
        .map(|y| unsafe {
            std::slice::from_raw_parts(source.add(y * row + left * 4), (right - left) * 4)
        })
        .collect::<Vec<_>>();
    let light = |pixel: &[u8; 4]| {
        (54 * usize::from(pixel[0]) + 183 * usize::from(pixel[1]) + 19 * usize::from(pixel[2]))
            / 256
    };
    let mut counts = [0_usize; 256];
    for pixel in lines.iter().flat_map(|line| line.as_chunks::<4>().0) {
        counts[light(pixel)] += 1;
    }
    let normal = |value: Rgb| light(&[value.0, value.1, value.2, 255]) as f64;
    let blank = (0..256).max_by_key(|&value| counts[value]).unwrap_or(0) as f64;
    let reach = (0..256)
        .filter(|&value| counts[value] > 0)
        .map(|value| value as f64 - blank)
        .max_by(|a, b| a.abs().total_cmp(&b.abs()))
        .unwrap_or(0.0);
    let reach = if reach.abs() < 48.0 {
        normal(ink(theme)) - normal(paper(theme))
    } else {
        reach
    };
    let mut rgba = Vec::with_capacity((right - left) * (bottom - top) * 4);
    for pixel in lines.iter().flat_map(|line| line.as_chunks::<4>().0) {
        let mixed = back.mix(fore, (light(pixel) as f64 - blank) / reach);
        rgba.extend([mixed.0, mixed.1, mixed.2, 255]);
    }
    let raster = Raster {
        width: right - left,
        height: bottom - top,
        rgba,
    };
    if let Some(image) = bitmap_image(raster) {
        draw_image(
            &image,
            rect(
                frame.origin.x + left as f64 / sx,
                frame.origin.y + top as f64 / sy,
                (right - left) as f64 / sx,
                (bottom - top) as f64 / sy,
            ),
        );
    }
}

fn bitmap_rep(raster: Raster) -> Option<Retained<NSBitmapImageRep>> {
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
    bitmap.bitmapImageRepByRetaggingWithColorSpace(&NSColorSpace::sRGBColorSpace())
}

fn rep_image(rep: &NSBitmapImageRep, size: NSSize) -> Retained<NSImage> {
    let image = NSImage::initWithSize(NSImage::alloc(), size);
    image.setCacheMode(NSImageCacheMode::Never);
    image.addRepresentation(rep);
    image
}

pub(super) fn bitmap_image(raster: Raster) -> Option<Retained<NSImage>> {
    let size = NSSize::new(raster.width as f64, raster.height as f64);
    Some(rep_image(&*bitmap_rep(raster)?, size))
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
    fn glyph_boxes_join_into_one_box_per_line() {
        let glyph = |x, y, height| PageRect {
            x,
            y,
            width: 6.0,
            height,
        };
        let lines = line_rects([
            glyph(10.0, 20.0, 9.0),
            glyph(17.0, 23.0, 8.0),
            glyph(28.0, 22.0, 6.0),
            glyph(5.0, 36.0, 9.0),
        ]);
        assert_eq!(lines.len(), 2);
        assert_eq!((lines[0].x, lines[0].width), (10.0, 24.0));
        assert_eq!((lines[0].y, lines[0].height), (20.0, 11.0));
    }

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
