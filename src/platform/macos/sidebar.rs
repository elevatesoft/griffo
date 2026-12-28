use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, HashSet, VecDeque},
    ops::Range,
};

use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class,
    rc::Retained,
    runtime::{AnyObject, NSObject},
    sel,
};
use objc2_app_kit::{
    NSBezierPath, NSCompositingOperation, NSDeleteFunctionKey, NSDownArrowFunctionKey, NSEvent,
    NSEventModifierFlags, NSImage, NSLineBreakMode, NSRectFill, NSResponder, NSScrollView,
    NSScrollerStyle, NSTextAlignment, NSTrackingArea, NSTrackingAreaOptions, NSUpArrowFunctionKey,
    NSView, NSViewBoundsDidChangeNotification,
};
use objc2_foundation::{
    NSArray, NSNotification, NSNotificationCenter, NSPoint, NSRect, NSSize, ns_string,
};

use crate::{
    colors::{ink, paper},
    document::{OutlineEntry, Page, Raster, Theme},
    outline::{Outline, Row},
};

use super::{
    App,
    canvas::bitmap_image,
    control::{
        Control, Entry, FADE, Item, Items, arrived_by_keyboard, describe, focus_ring, is_focused,
        later, list_items, track,
    },
    layout::rect,
    motion::{self, Spring},
    paper::{
        SIDEBAR, STRIP, Text, Weight, color, grey, hairline, label, secondary, styled, text_width,
        theme,
    },
    prefs,
    worker::RenderKey,
};

const THUMB: f64 = 152.0;
const THUMB_X: f64 = 44.0;
const GAP: f64 = 39.0;
const FOOTER: f64 = 72.0;
const THUMB_CACHE: usize = 48;

struct Thumb {
    key: RenderKey,
    image: Retained<NSImage>,
}

pub(super) struct PagesState {
    pages: Vec<Page>,
    tops: Vec<(f64, f64)>,
    current: usize,
    selected: BTreeSet<usize>,
    anchor: usize,
    cache: VecDeque<Thumb>,
    unreadable: HashSet<usize>,
    items: Items,
}

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoPages"]
    #[ivars = RefCell<PagesState>]
    pub(super) struct Pages;

    impl Pages {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool { true }

        #[unsafe(method(becomeFirstResponder))]
        fn become_first(&self) -> bool {
            if arrived_by_keyboard(self) {
                let mut s = self.ivars().borrow_mut();
                s.selected = BTreeSet::from([s.current]);
                s.anchor = s.current;
            }
            self.setNeedsDisplay(true);
            unsafe { objc2::msg_send![super(self), becomeFirstResponder] }
        }

        #[unsafe(method_id(accessibilityChildren))]
        fn accessibility_children(&self) -> Option<Retained<NSArray<Item>>> {
            let s = self.ivars().borrow();
            let items = s
                .tops
                .iter()
                .enumerate()
                .map(|(slot, (top, height))| {
                    let frame = rect(THUMB_X, *top, THUMB, *height);
                    let name = if s.unreadable.contains(&s.pages[slot].index) {
                        format!("Page {}, can’t be read", slot + 1)
                    } else {
                        format!("Page {}", slot + 1)
                    };
                    Entry { name, frame, current: slot == s.current, enabled: true }
                })
                .collect::<Vec<_>>();
            Some(list_items(&s.items, self, &items, super::go_to))
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool { true }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            self.paint(dirty);
            super::pump();
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { objc2::msg_send![super(self), viewDidChangeEffectiveAppearance] }
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(clipDidScroll:))]
        fn clip_did_scroll(&self, _: &NSNotification) { super::pump(); }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if let Some(window) = self.window() { window.makeFirstResponder(Some(self)); }
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            self.press(at, event.modifierFlags());
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if !self.key(event) {
                unsafe { objc2::msg_send![super(self), keyDown: event] }
            }
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first(&self) -> bool {
            self.ivars().borrow_mut().selected.clear();
            self.setNeedsDisplay(true);
            unsafe { objc2::msg_send![super(self), resignFirstResponder] }
        }
    }
);

impl Pages {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let state = PagesState {
            pages: Vec::new(),
            tops: Vec::new(),
            current: 0,
            selected: BTreeSet::new(),
            anchor: 0,
            cache: VecDeque::new(),
            unreadable: HashSet::new(),
            items: Items::default(),
        };
        let this = mtm.alloc::<Self>().set_ivars(RefCell::new(state));
        unsafe { objc2::msg_send![super(this), initWithFrame: rect(0.0, 0.0, SIDEBAR - 1.0, 10.0)] }
    }

    fn set_pages(&self, pages: Vec<Page>, top: f64) {
        let mut y = top;
        let tops = pages
            .iter()
            .map(|page| {
                let height = (THUMB * page.height / page.width)
                    .round()
                    .clamp(16.0, 304.0);
                let slot = (y, height);
                y += height + GAP;
                slot
            })
            .collect();
        let mut s = self.ivars().borrow_mut();
        s.current = s.current.min(pages.len().saturating_sub(1));
        s.pages = pages;
        s.tops = tops;
        s.selected.clear();
        drop(s);
        self.setFrameSize(NSSize::new(SIDEBAR - 1.0, y));
        self.setNeedsDisplay(true);
    }

    fn visible(&self, bounds: NSRect) -> Range<usize> {
        let s = self.ivars().borrow();
        let bottom = bounds.origin.y + bounds.size.height;
        let first = s
            .tops
            .partition_point(|(top, height)| top + height + 24.0 <= bounds.origin.y);
        let end = s.tops.partition_point(|(top, _)| top - 8.0 < bottom);
        first..end.max(first)
    }

    fn key_for(&self, page: usize) -> RenderKey {
        let scale = self
            .window()
            .map_or(1.0, |window| window.backingScaleFactor());
        RenderKey {
            page,
            width: (THUMB * scale) as u32,
            theme: theme(self),
        }
    }

    pub fn next(&self) -> Option<RenderKey> {
        if self.isHiddenOrHasHiddenAncestor() {
            return None;
        }
        let visible = self.visible(self.visibleRect());
        let s = self.ivars().borrow();
        visible
            .map(|slot| self.key_for(s.pages[slot].index))
            .find(|key| {
                !s.unreadable.contains(&key.page) && !s.cache.iter().any(|thumb| thumb.key == *key)
            })
    }

    pub fn bitmap(&self, key: RenderKey, raster: Raster) {
        let Some(image) = bitmap_image(raster) else {
            self.mark_unreadable(key.page);
            return;
        };
        let mut s = self.ivars().borrow_mut();
        if s.cache.len() >= THUMB_CACHE {
            s.cache.pop_front();
        }
        s.cache.push_back(Thumb { key, image });
        drop(s);
        self.setNeedsDisplay(true);
    }

    pub fn mark_unreadable(&self, page: usize) {
        self.ivars().borrow_mut().unreadable.insert(page);
        self.setNeedsDisplay(true);
    }

    pub fn selected(&self) -> BTreeSet<usize> {
        self.ivars().borrow().selected.clone()
    }

    fn set_current(&self, slot: usize) {
        let mut s = self.ivars().borrow_mut();
        if s.current == slot {
            return;
        }
        s.current = slot;
        drop(s);
        self.reveal_current();
        self.setNeedsDisplay(true);
    }

    fn reveal_current(&self) {
        let s = self.ivars().borrow();
        if let Some(&(top, height)) = s.tops.get(s.current) {
            drop(s);
            self.scrollRectToVisible(rect(0.0, top - 8.0, 10.0, height + 33.0));
        }
    }

    fn press(&self, at: NSPoint, modifiers: NSEventModifierFlags) {
        let mut s = self.ivars().borrow_mut();
        let hit = s.tops.iter().position(|(top, height)| {
            at.y >= top - 8.0
                && at.y < top + height + 25.0
                && at.x >= THUMB_X - 8.0
                && at.x < THUMB_X + THUMB + 8.0
        });
        let Some(slot) = hit else {
            s.selected.clear();
            drop(s);
            self.setNeedsDisplay(true);
            return;
        };
        let mut jump = false;
        if modifiers.contains(NSEventModifierFlags::Command) {
            if !s.selected.remove(&slot) {
                s.selected.insert(slot);
            }
            s.anchor = slot;
        } else if modifiers.contains(NSEventModifierFlags::Shift) && !s.selected.is_empty() {
            s.selected = (s.anchor.min(slot)..=s.anchor.max(slot)).collect();
        } else {
            s.selected = BTreeSet::from([slot]);
            s.anchor = slot;
            jump = true;
        }
        drop(s);
        self.setNeedsDisplay(true);
        if jump {
            super::go_to(slot);
        }
    }

    #[allow(non_upper_case_globals)]
    fn key(&self, event: &NSEvent) -> bool {
        let Some(character) = event
            .charactersIgnoringModifiers()
            .and_then(|s| s.to_string().chars().next())
        else {
            return false;
        };
        let (current, count) = {
            let s = self.ivars().borrow();
            (s.current, s.pages.len())
        };
        let extend = event.modifierFlags().contains(NSEventModifierFlags::Shift);
        let go = |slot: usize| {
            let mut s = self.ivars().borrow_mut();
            if extend && !s.selected.is_empty() {
                s.selected = (s.anchor.min(slot)..=s.anchor.max(slot)).collect();
            } else {
                s.selected = BTreeSet::from([slot]);
                s.anchor = slot;
            }
            drop(s);
            self.setNeedsDisplay(true);
            super::go_to(slot);
        };
        match character as u32 {
            NSUpArrowFunctionKey => go(current.saturating_sub(1)),
            NSDownArrowFunctionKey => go((current + 1).min(count.saturating_sub(1))),
            0x7F | 0x08 | NSDeleteFunctionKey => super::delete_selected(),
            0x1B => {
                self.ivars().borrow_mut().selected.clear();
                self.setNeedsDisplay(true);
            }
            _ => return false,
        }
        true
    }

    fn paint(&self, dirty: NSRect) {
        let theme = theme(self);
        let marks = prefs::marks(theme);
        color(paper(theme)).set();
        NSRectFill(dirty);
        let visible = self.visible(dirty);
        let s = self.ivars().borrow();
        for slot in visible {
            let page = s.pages[slot];
            let (top, height) = s.tops[slot];
            let frame = rect(THUMB_X, top, THUMB, height);
            if s.selected.contains(&slot) {
                color(grey(theme, 0xD4, 0x4F)).set();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                    rect(THUMB_X - 8.0, top - 8.0, THUMB + 16.0, height + 33.0),
                    4.0,
                    4.0,
                )
                .fill();
            }
            color(paper(theme)).set();
            NSRectFill(frame);
            let thumb = s
                .cache
                .iter()
                .rev()
                .find(|thumb| thumb.key.page == page.index && thumb.key.theme == theme);
            if let Some(thumb) = thumb {
                unsafe {
                    thumb
                        .image
                        .drawInRect_fromRect_operation_fraction_respectFlipped_hints(
                            frame,
                            rect(0.0, 0.0, 0.0, 0.0),
                            NSCompositingOperation::SourceOver,
                            1.0,
                            true,
                            None,
                        );
                }
            } else if s.unreadable.contains(&page.index) {
                label("Can’t be read", 11.0, Weight::Regular, secondary(theme))
                    .draw(THUMB_X + 20.0, top + 13.0);
            }
            let current = slot == s.current;
            let line = if current { 2.0 } else { 1.0 };
            color(if current {
                marks.accent
            } else {
                grey(theme, 0xC8, 0x56)
            })
            .set();
            let edge = NSBezierPath::bezierPathWithRect(rect(
                frame.origin.x + line / 2.0,
                frame.origin.y + line / 2.0,
                THUMB - line,
                height - line,
            ));
            edge.setLineWidth(line);
            edge.stroke();
            let (weight, tint) = if current || s.selected.contains(&slot) {
                (Weight::Semibold, ink(theme))
            } else {
                (Weight::Regular, secondary(theme))
            };
            styled(
                &(slot + 1).to_string(),
                11.0,
                weight,
                tint,
                Some(16.0),
                NSTextAlignment::Center,
                NSLineBreakMode::ByClipping,
            )
            .draw_in(rect(THUMB_X, top + height + 5.0, THUMB, 16.0));
        }
    }
}

struct Placed {
    row: Row,
    top: f64,
    height: f64,
    number_x: f64,
    title_x: f64,
    truncated: bool,
}

pub(super) struct ContentsState {
    outline: Option<Outline>,
    slots: Vec<Option<usize>>,
    rows: Vec<Placed>,
    current: Option<usize>,
    slot: Option<usize>,
    cursor: Option<usize>,
    hovered: Option<usize>,
    leaving: Option<usize>,
    hover: f64,
    leave: f64,
    top: f64,
    limit_title: bool,
}

pub(super) struct ContentsIvars {
    state: RefCell<ContentsState>,
    tracking: RefCell<Option<Retained<NSTrackingArea>>>,
    items: Items,
}

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoContents"]
    #[ivars = ContentsIvars]
    pub(super) struct Contents;

    impl Contents {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool { true }

        #[unsafe(method_id(accessibilityChildren))]
        fn accessibility_children(&self) -> Option<Retained<NSArray<Item>>> {
            let s = self.ivars().state.borrow();
            let items = s
                .rows
                .iter()
                .map(|placed| {
                    let name = match &placed.row.number {
                        Some(number) => format!("{number} {}", placed.row.title),
                        None => placed.row.title.clone(),
                    };
                    let frame = rect(0.0, placed.top - 4.0, SIDEBAR - 1.0, placed.height + 8.0);
                    let current = s.current == Some(placed.row.entry);
                    Entry { name, frame, current, enabled: placed.row.slot.is_some() }
                })
                .collect::<Vec<_>>();
            Some(list_items(&self.ivars().items, self, &items, super::choose_content))
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool { true }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) { self.paint(dirty); }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { objc2::msg_send![super(self), viewDidChangeEffectiveAppearance] }
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking(&self) {
            unsafe { objc2::msg_send![super(self), updateTrackingAreas] }
            track(
                self,
                &self.ivars().tracking,
                NSTrackingAreaOptions::MouseMoved | NSTrackingAreaOptions::MouseEnteredAndExited,
            );
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            self.hover(self.row_at(at.y));
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _: &NSEvent) { self.hover(None); }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if let Some(window) = self.window() { window.makeFirstResponder(Some(self)); }
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            self.ivars().state.borrow_mut().cursor = None;
            if let Some(row) = self.row_at(at.y) { self.choose(row); }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if !self.key(event) {
                unsafe { objc2::msg_send![super(self), keyDown: event] }
            }
        }

        #[unsafe(method(becomeFirstResponder))]
        fn become_first(&self) -> bool {
            if arrived_by_keyboard(self) {
                let mut s = self.ivars().state.borrow_mut();
                let at = s.rows.iter().position(|placed| Some(placed.row.entry) == s.current);
                s.cursor = at.or(Some(0));
            }
            self.setNeedsDisplay(true);
            unsafe { objc2::msg_send![super(self), becomeFirstResponder] }
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first(&self) -> bool {
            self.ivars().state.borrow_mut().cursor = None;
            self.setNeedsDisplay(true);
            unsafe { objc2::msg_send![super(self), resignFirstResponder] }
        }

        #[unsafe(method(advanceMotion:))]
        fn advance_motion(&self, seconds: f64) -> bool {
            let mut s = self.ivars().state.borrow_mut();
            let step = seconds / FADE;
            s.hover = (s.hover + step).min(1.0);
            s.leave = (s.leave - step).max(0.0);
            self.setNeedsDisplay(true);
            s.hover < 1.0 || s.leave > 0.0
        }
    }
);

impl Contents {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let state = ContentsState {
            outline: None,
            slots: Vec::new(),
            rows: Vec::new(),
            current: None,
            slot: Some(0),
            cursor: None,
            hovered: None,
            leaving: None,
            hover: 1.0,
            leave: 0.0,
            top: 8.0,
            limit_title: false,
        };
        let this = mtm.alloc::<Self>().set_ivars(ContentsIvars {
            state: RefCell::new(state),
            tracking: RefCell::default(),
            items: Items::default(),
        });
        unsafe { objc2::msg_send![super(this), initWithFrame: rect(0.0, 0.0, SIDEBAR - 1.0, 10.0)] }
    }

    fn set_pages(&self, pages: &[Page]) {
        let count = pages.iter().map(|page| page.index + 1).max().unwrap_or(0);
        let mut s = self.ivars().state.borrow_mut();
        s.slots = vec![None; count];
        for (slot, page) in pages.iter().enumerate() {
            s.slots[page.index] = Some(slot);
        }
        drop(s);
        self.follow(true);
    }

    fn set_outline(&self, outline: Outline) {
        self.ivars().state.borrow_mut().outline = Some(outline);
        self.follow(true);
    }

    fn set_headings(&self, entries: Vec<OutlineEntry>, slot: Option<usize>, limit_title: bool) {
        let mut s = self.ivars().state.borrow_mut();
        s.slots = (0..entries.len()).map(Some).collect();
        s.outline = Some(Outline::new(entries));
        s.slot = slot;
        s.top = 16.0;
        s.limit_title = limit_title;
        drop(s);
        self.follow(true);
    }

    fn set_slot(&self, slot: Option<usize>) {
        let mut s = self.ivars().state.borrow_mut();
        if s.slot != slot {
            s.slot = slot;
            drop(s);
            self.follow(false);
        }
    }

    fn follow(&self, force: bool) {
        let mut s = self.ivars().state.borrow_mut();
        let Some(outline) = &s.outline else { return };
        let current = s
            .slot
            .and_then(|slot| outline.at_page(slot, |page| s.slots.get(page).copied().flatten()));
        if force || current != s.current {
            s.current = current;
            drop(s);
            self.place();
        }
    }

    fn place(&self) {
        let mut s = self.ivars().state.borrow_mut();
        let Some(outline) = &s.outline else { return };
        let rows = outline.rows(s.current, |page| s.slots.get(page).copied().flatten());
        let mut columns = [22.0_f64, 34.0, 40.0];
        for row in &rows {
            if let Some(number) = &row.number {
                let column = &mut columns[row.level.min(2)];
                *column = column.max(text_width(number, 13.0, Weight::Semibold).ceil() + 6.0);
            }
        }
        let starts = [20.0, 20.0 + columns[0], 20.0 + columns[0] + columns[1]];
        let mut y = s.top;
        let placed = rows
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                if row.part && index > 0 {
                    y += 10.0;
                }
                let number_x = starts[row.level.min(2)];
                let column = columns[row.level.min(2)];
                let title_x = if row.number.is_some() {
                    number_x + column
                } else {
                    number_x
                };
                let text = title(&row.title, Weight::Semibold, Theme::Light);
                let height = text.height(220.0 - title_x).max(17.0);
                let truncated = s.limit_title && height > 34.0;
                let height = if truncated { 34.0 } else { height };
                let top = y;
                y += height + 8.0;
                Placed {
                    row,
                    top,
                    height,
                    number_x,
                    title_x,
                    truncated,
                }
            })
            .collect::<Vec<_>>();
        let current = placed
            .iter()
            .find(|placed| Some(placed.row.entry) == s.current)
            .map(|placed| rect(0.0, placed.top - 8.0, 10.0, placed.height + 16.0));
        s.cursor = s.cursor.filter(|&cursor| cursor < placed.len());
        s.rows = placed;
        s.hovered = None;
        s.leaving = None;
        drop(s);
        self.setFrameSize(NSSize::new(SIDEBAR - 1.0, y + 12.0));
        if let Some(current) = current {
            self.scrollRectToVisible(current);
        }
        self.setNeedsDisplay(true);
    }

    fn row_at(&self, y: f64) -> Option<usize> {
        let s = self.ivars().state.borrow();
        s.rows.iter().position(|placed| {
            placed.row.slot.is_some()
                && y >= placed.top - 4.0
                && y < placed.top + placed.height + 4.0
        })
    }

    fn hover(&self, row: Option<usize>) {
        let mut s = self.ivars().state.borrow_mut();
        if s.hovered == row {
            return;
        }
        s.leaving = s.hovered;
        s.leave = s.hover;
        s.hovered = row;
        s.hover = 0.0;
        drop(s);
        motion::start(self);
    }

    fn choose(&self, index: usize) {
        let mut s = self.ivars().state.borrow_mut();
        let Some(placed) = s.rows.get(index) else {
            return;
        };
        let (entry, Some(slot)) = (placed.row.entry, placed.row.slot) else {
            return;
        };
        s.current = Some(entry);
        s.slot = Some(slot);
        drop(s);
        self.place();
        super::go_to(slot);
    }

    #[allow(non_upper_case_globals)]
    fn key(&self, event: &NSEvent) -> bool {
        let Some(character) = event
            .charactersIgnoringModifiers()
            .and_then(|s| s.to_string().chars().next())
        else {
            return false;
        };
        let mut s = self.ivars().state.borrow_mut();
        let last = s.rows.len().saturating_sub(1);
        let cursor = s.cursor;
        match character as u32 {
            NSUpArrowFunctionKey => s.cursor = Some(cursor.map_or(0, |at| at.saturating_sub(1))),
            NSDownArrowFunctionKey => s.cursor = Some(cursor.map_or(0, |at| (at + 1).min(last))),
            0x0D | 0x03 | 0x20 => {
                if let Some(cursor) = cursor {
                    let entry = s.rows.get(cursor).map(|placed| placed.row.entry);
                    drop(s);
                    self.choose(cursor);
                    let mut s = self.ivars().state.borrow_mut();
                    s.cursor = s
                        .rows
                        .iter()
                        .position(|placed| Some(placed.row.entry) == entry);
                }
                return true;
            }
            _ => return false,
        }
        let target = s
            .cursor
            .and_then(|cursor| s.rows.get(cursor))
            .map(|placed| rect(0.0, placed.top - 8.0, 10.0, placed.height + 16.0));
        drop(s);
        if let Some(target) = target {
            self.scrollRectToVisible(target);
        }
        self.setNeedsDisplay(true);
        true
    }

    fn paint(&self, dirty: NSRect) {
        let theme = theme(self);
        color(paper(theme)).set();
        NSRectFill(dirty);
        let focused = is_focused(self);
        let accent = prefs::marks(theme).accent;
        let s = self.ivars().state.borrow();
        for (index, placed) in s.rows.iter().enumerate() {
            if placed.top + placed.height + 4.0 < dirty.origin.y {
                continue;
            }
            if placed.top - 4.0 > dirty.origin.y + dirty.size.height {
                break;
            }
            let (weight, tint) = if s.current == Some(placed.row.entry) {
                (Weight::Semibold, accent)
            } else {
                let amount = if s.hovered == Some(index) {
                    s.hover
                } else if s.leaving == Some(index) {
                    s.leave
                } else {
                    0.0
                };
                (Weight::Regular, secondary(theme).mix(ink(theme), amount))
            };
            let line = |text: &str| {
                styled(
                    text,
                    13.0,
                    weight,
                    tint,
                    Some(17.0),
                    NSTextAlignment::Left,
                    NSLineBreakMode::ByWordWrapping,
                )
            };
            if let Some(number) = &placed.row.number {
                line(number).draw(placed.number_x, placed.top);
            }
            let frame = rect(
                placed.title_x,
                placed.top,
                220.0 - placed.title_x,
                placed.height,
            );
            let title = line(&placed.row.title);
            if placed.truncated {
                title.draw_truncated(frame);
            } else {
                title.draw_in(frame);
            }
            if focused && s.cursor == Some(index) {
                focus_ring(
                    rect(
                        placed.number_x - 5.0,
                        placed.top - 3.0,
                        230.0 - placed.number_x,
                        placed.height + 6.0,
                    ),
                    theme,
                );
            }
        }
    }
}

fn title(text: &str, weight: Weight, theme: Theme) -> Text {
    styled(
        text,
        13.0,
        weight,
        ink(theme),
        Some(17.0),
        NSTextAlignment::Left,
        NSLineBreakMode::ByWordWrapping,
    )
}

pub(super) struct SidebarState {
    pub pages: Retained<Pages>,
    contents: Retained<Contents>,
    pages_scroll: Retained<NSScrollView>,
    contents_scroll: Retained<NSScrollView>,
    pages_word: Retained<Control>,
    contents_word: Retained<Control>,
    undo: Retained<Control>,
    flowing: bool,
    outlined: Cell<bool>,
    footer: Cell<usize>,
    rise: Cell<Spring>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoSidebar"]
    #[ivars = SidebarState]
    pub(super) struct Sidebar;

    impl Sidebar {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool { true }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _: NSRect) {
            let theme = theme(self);
            let bounds = self.bounds();
            color(paper(theme)).set();
            NSRectFill(bounds);
            color(hairline(theme)).set();
            NSRectFill(rect(SIDEBAR - 1.0, 0.0, 1.0, bounds.size.height));
            let count = self.ivars().footer.get();
            let rise = self.ivars().rise.get().at.round();
            if rise > 0.0 {
                let text = if count == 1 { "1 page deleted".into() } else { format!("{count} pages deleted") };
                label(&text, 13.0, Weight::Regular, secondary(theme))
                    .draw(20.0, bounds.size.height - rise + 17.0);
            }
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { objc2::msg_send![super(self), viewDidChangeEffectiveAppearance] }
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(showPages:))]
        fn show_pages(&self, _: Option<&AnyObject>) { self.choose(false); }

        #[unsafe(method(showContents:))]
        fn show_contents(&self, _: Option<&AnyObject>) { self.choose(true); }

        #[unsafe(method(advanceMotion:))]
        fn advance_motion(&self, seconds: f64) -> bool {
            let mut rise = self.ivars().rise.get();
            let moving = rise.advance(seconds);
            self.ivars().rise.set(rise);
            self.arrange();
            moving
        }

        #[unsafe(method(hideFooter:))]
        fn hide_footer(&self, _: Option<&AnyObject>) { self.set_footer(0); }
    }
);

impl Sidebar {
    pub fn new(
        mtm: MainThreadMarker,
        app: &App,
        pages: Vec<Page>,
        height: f64,
        flowing: bool,
    ) -> Retained<Self> {
        let list = Pages::new(mtm);
        let contents = Contents::new(mtm);
        let scroll = |view: &NSView| {
            let scroll =
                NSScrollView::initWithFrame(mtm.alloc(), rect(0.0, 0.0, SIDEBAR - 1.0, height));
            scroll.setScrollerStyle(NSScrollerStyle::Overlay);
            scroll.setHasVerticalScroller(true);
            scroll.setAutohidesScrollers(true);
            scroll.setDrawsBackground(false);
            scroll.setDocumentView(Some(view));
            scroll
        };
        let pages_scroll = scroll(&list);
        let contents_scroll = scroll(&contents);
        let clip = pages_scroll.contentView();
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &list,
                sel!(clipDidScroll:),
                Some(NSViewBoundsDidChangeNotification),
                Some(&clip),
            );
        }
        clip.setPostsBoundsChangedNotifications(true);
        let pages_word = Control::word(mtm, "Pages", 20.0, 42.0 - STRIP, None, sel!(showPages:));
        let next = 20.0 + pages_word.frame().size.width - 16.0 + 16.0;
        let contents_word = Control::word(
            mtm,
            "Contents",
            next,
            42.0 - STRIP,
            None,
            sel!(showContents:),
        );
        let undo = Control::link(mtm, "Undo", 20.0, 0.0, Some(app), sel!(undoDeletion:));
        let state = SidebarState {
            pages: list,
            contents,
            pages_scroll,
            contents_scroll,
            pages_word,
            contents_word,
            undo,
            flowing,
            outlined: Cell::new(false),
            footer: Cell::new(0),
            rise: Cell::default(),
        };
        let view: Retained<Self> = unsafe {
            objc2::msg_send![
                super(mtm.alloc::<Self>().set_ivars(state)),
                initWithFrame: rect(0.0, STRIP, SIDEBAR, height)
            ]
        };
        let s = view.ivars();
        unsafe {
            s.pages_word.setTarget(Some(&view));
            s.contents_word.setTarget(Some(&view));
        }
        for child in [&s.pages_word, &s.contents_word, &s.undo] {
            view.addSubview(child);
        }
        view.addSubview(&s.pages_scroll);
        view.addSubview(&s.contents_scroll);
        describe(&s.pages, ns_string!("Pages"));
        describe(&s.contents, ns_string!("Contents"));
        view.set_pages(pages);
        view
    }

    pub fn set_pages(&self, pages: Vec<Page>) {
        self.ivars().contents.set_pages(&pages);
        self.ivars().pages.set_pages(
            pages,
            if self.ivars().outlined.get() {
                8.0
            } else {
                16.0
            },
        );
        self.arrange();
    }

    pub fn set_outline(&self, entries: Vec<OutlineEntry>, pages: Vec<Page>) {
        let outline = Outline::new(entries);
        self.ivars().outlined.set(!outline.is_empty());
        self.ivars().contents.set_outline(outline);
        self.set_pages(pages);
        self.ivars().pages.reveal_current();
    }

    pub fn set_current(&self, slot: usize) {
        self.ivars().pages.set_current(slot);
        self.ivars().contents.set_slot(Some(slot));
    }

    pub fn set_headings(
        &self,
        entries: Vec<OutlineEntry>,
        current: Option<usize>,
        limit_title: bool,
    ) {
        self.ivars()
            .contents
            .set_headings(entries, current, limit_title);
    }

    pub fn set_heading(&self, current: Option<usize>) {
        self.ivars().contents.set_slot(current);
    }

    pub fn opened(&self) {
        self.ivars().pages.reveal_current();
        self.ivars().contents.place();
    }

    pub fn choose_content(&self, row: usize) {
        self.ivars().contents.choose(row);
    }

    pub fn set_footer(&self, count: usize) {
        super::control::cancel_later(self, sel!(hideFooter:));
        let mut rise = self.ivars().rise.get();
        rise.goal = if count > 0 { FOOTER } else { 0.0 };
        self.ivars().rise.set(rise);
        if count > 0 {
            self.ivars().footer.set(count);
            later(self, sel!(hideFooter:), 8.0);
        }
        motion::start(self);
    }

    fn choose(&self, contents: bool) {
        prefs::set_shows_contents(contents);
        self.arrange();
        super::pump();
    }

    pub fn refit(&self) {
        let s = self.ivars();
        let words = s.pages_word.frame();
        s.contents_word.setFrameOrigin(NSPoint::new(
            words.origin.x + words.size.width,
            words.origin.y,
        ));
        s.contents.place();
        self.arrange();
    }

    pub fn arrange(&self) {
        let s = self.ivars();
        let height = self.bounds().size.height;
        let outlined = s.outlined.get();
        let contents = s.flowing || (outlined && prefs::shows_contents());
        let top = if outlined { 64.0 - STRIP } else { 0.0 };
        let footer = s.rise.get().at.round();
        let frame = rect(0.0, top, SIDEBAR - 1.0, (height - top - footer).max(0.0));
        s.pages_scroll.setFrame(frame);
        s.contents_scroll.setFrame(frame);
        s.pages_scroll.setHidden(contents);
        s.contents_scroll.setHidden(!contents);
        s.pages_word.setHidden(!outlined);
        s.contents_word.setHidden(!outlined);
        s.pages_word.set_current(!contents);
        s.contents_word.set_current(contents);
        s.undo.setHidden(footer == 0.0);
        s.undo
            .setFrameOrigin(NSPoint::new(12.0, height - footer + 31.0));
        self.setNeedsDisplay(true);
    }
}
