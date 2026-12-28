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
    NSBezierPath, NSBitmapImageRep, NSClipView, NSCompositingOperation, NSDeviceRGBColorSpace,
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

use crate::{
    colors::{Rgb, ink, paper},
    document::{Glyph, Page, PageRect, Raster, SearchHit, Theme, raster_bytes},
    find::Find,
};

use super::{
    layout::{Layout, rect},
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
            unreadable: HashSet::new(),
            text: None,
            selection: None,
            notice: None,
            find: None,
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
        self.ivars().borrow_mut().notice = Some(notice);
    }

    pub fn page_count(&self) -> usize {
        self.ivars().borrow().pages.len()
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
        s.layout = Layout::new(&pages, width);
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
        let s = self.ivars().borrow();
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
        let at = view_rect(&s.layout, slot, first);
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
        for slot in s.layout.visible(dirty) {
            let page = s.layout.page(slot).index;
            let frame = s.layout.frame(slot);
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
                draw_image(&bitmap.image, frame);
                let recolour = |rects: &[PageRect], back: Rgb, fore: Rgb, outline: bool| {
                    for rect in rects {
                        let at = view_rect(&s.layout, slot, rect);
                        repaint(&bitmap.rep, frame, at, theme, back, fore);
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

fn view_rect(layout: &Layout, slot: usize, at: &PageRect) -> NSRect {
    let frame = layout.frame(slot);
    let scale = frame.size.width / layout.page(slot).width;
    rect(
        at.x * scale - 1.0,
        frame.origin.y + at.y * scale - 1.0,
        at.width * scale + 2.0,
        at.height * scale + 2.0,
    )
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
    Some(bitmap)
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
