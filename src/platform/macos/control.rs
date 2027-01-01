use std::cell::{Cell, RefCell};

use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class,
    rc::{Retained, Weak},
    runtime::{AnyObject, NSObjectProtocol, ProtocolObject, Sel},
    sel,
};
use objc2_app_kit::{
    NSAccessibilityCustomAction, NSAccessibilityElement, NSBackgroundColorAttributeName,
    NSBezierPath, NSButton, NSCursor, NSEvent, NSEventMask, NSEventType, NSFocusRingType,
    NSForegroundColorAttributeName, NSGraphicsContext, NSLineCapStyle, NSScrollView,
    NSScrollerStyle, NSTextField, NSTextView, NSTrackingArea, NSTrackingAreaOptions, NSView,
    NSWindingRule,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSObject, NSPoint, NSRect, NSSize, NSString, ns_string,
};

use crate::{
    colors::{Rgb, ink},
    document::Theme,
};

use super::{
    layout::rect,
    motion,
    paper::{Weight, color, icon, label, secondary, text_width, theme},
    prefs, typeface,
};

pub(super) const FADE: f64 = 0.1;
const MORPH: f64 = 0.28;

pub(super) enum Kind {
    Sidebar,
    Switch,
    Word(String),
    Link(String),
    Address(String),
    Dot,
}

pub(super) struct ControlState {
    kind: Kind,
    current: Cell<bool>,
    fill: Cell<Option<Rgb>>,
    hovered: Cell<bool>,
    hover: Cell<f64>,
    dark: Cell<Option<bool>>,
    morphing: Cell<Option<f64>>,
    tracking: RefCell<Option<Retained<NSTrackingArea>>>,
}

define_class!(
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoControl"]
    #[ivars = ControlState]
    pub(super) struct Control;

    impl Control {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _: NSRect) { self.paint(); }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn can_move_window(&self) -> bool { false }

        #[unsafe(method(acceptsFirstMouse:))]
        fn first_mouse(&self, _: Option<&NSEvent>) -> bool { true }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking(&self) {
            unsafe { objc2::msg_send![super(self), updateTrackingAreas] }
            track(self, &self.ivars().tracking, NSTrackingAreaOptions::MouseEnteredAndExited);
        }

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor(&self) {
            if matches!(self.ivars().kind, Kind::Address(_)) {
                self.addCursorRect_cursor(self.bounds(), &NSCursor::pointingHandCursor());
            }
        }

        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _: &NSEvent) { self.set_hovered(true); }

        #[unsafe(method(mouseExited:))]
        fn exited(&self, _: &NSEvent) { self.set_hovered(false); }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { objc2::msg_send![super(self), viewDidChangeEffectiveAppearance] }
            if matches!(self.ivars().kind, Kind::Switch) { self.follow_theme(); }
            self.redraw();
        }

        #[unsafe(method(viewDidMoveToWindow))]
        fn moved_to_window(&self) {
            unsafe { objc2::msg_send![super(self), viewDidMoveToWindow] }
            if matches!(self.ivars().kind, Kind::Switch) { self.follow_theme(); }
        }

        #[unsafe(method(becomeFirstResponder))]
        fn become_first(&self) -> bool {
            self.redraw();
            unsafe { objc2::msg_send![super(self), becomeFirstResponder] }
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first(&self) -> bool {
            self.redraw();
            unsafe { objc2::msg_send![super(self), resignFirstResponder] }
        }

        #[unsafe(method(advanceMotion:))]
        fn advance_motion(&self, seconds: f64) -> bool { self.advance(seconds) }
    }
);

impl Control {
    pub fn new(
        mtm: MainThreadMarker,
        kind: Kind,
        name: &str,
        frame: NSRect,
        target: Option<&AnyObject>,
        action: Sel,
    ) -> Retained<Self> {
        let on_press = matches!(kind, Kind::Word(_));
        let state = ControlState {
            kind,
            current: Cell::new(false),
            fill: Cell::new(None),
            hovered: Cell::new(false),
            hover: Cell::new(0.0),
            dark: Cell::new(None),
            morphing: Cell::new(None),
            tracking: RefCell::default(),
        };
        let view: Retained<Self> = unsafe {
            objc2::msg_send![super(mtm.alloc::<Self>().set_ivars(state)), initWithFrame: frame]
        };
        let name = NSString::from_str(name);
        view.setTitle(&name);
        view.setBordered(false);
        view.setFocusRingType(NSFocusRingType::None);
        describe(&view, &name);
        unsafe {
            view.setTarget(target);
            view.setAction(Some(action));
        }
        if on_press {
            view.sendActionOn(NSEventMask::LeftMouseDown);
        }
        view
    }

    pub fn word(
        mtm: MainThreadMarker,
        text: &str,
        x: f64,
        y: f64,
        target: Option<&AnyObject>,
        action: Sel,
    ) -> Retained<Self> {
        let width = text_width(text, 13.0, Weight::Medium).ceil();
        Self::new(
            mtm,
            Kind::Word(text.into()),
            text,
            rect(x - 8.0, y - 6.0, width + 16.0, 28.0),
            target,
            action,
        )
    }

    pub fn corner(
        mtm: MainThreadMarker,
        text: &str,
        target: Option<&AnyObject>,
        action: Sel,
    ) -> Retained<Self> {
        let word = Self::word(mtm, text, 0.0, 8.0, target, action);
        word.sendActionOn(NSEventMask::LeftMouseUp);
        word
    }

    pub fn link(
        mtm: MainThreadMarker,
        text: &str,
        x: f64,
        y: f64,
        target: Option<&AnyObject>,
        action: Sel,
    ) -> Retained<Self> {
        let width = text_width(text, 13.0, Weight::Regular).ceil();
        Self::new(
            mtm,
            Kind::Link(text.into()),
            text,
            rect(x - 8.0, y - 6.0, width + 16.0, 28.0),
            target,
            action,
        )
    }

    pub fn address(
        mtm: MainThreadMarker,
        text: &str,
        x: f64,
        y: f64,
        target: Option<&AnyObject>,
        action: Sel,
    ) -> Retained<Self> {
        let width = text_width(text, 13.0, Weight::Regular).ceil();
        Self::new(
            mtm,
            Kind::Address(text.into()),
            text,
            rect(x - 8.0, y - 6.0, width + 16.0, 28.0),
            target,
            action,
        )
    }

    pub fn refit(&self) {
        let (text, weight) = match &self.ivars().kind {
            Kind::Word(text) => (text, Weight::Medium),
            Kind::Link(text) | Kind::Address(text) => (text, Weight::Regular),
            _ => return,
        };
        let width = text_width(text, 13.0, weight).ceil() + 16.0;
        self.setFrameSize(NSSize::new(width, 28.0));
    }

    pub fn set_current(&self, current: bool) {
        self.ivars().current.set(current);
        let value = objc2_foundation::NSNumber::new_bool(current);
        let _: () = unsafe { objc2::msg_send![self, setAccessibilityValue: &*value] };
        self.redraw();
    }

    pub fn set_fill(&self, fill: Option<Rgb>) {
        self.ivars().fill.set(fill);
        self.redraw();
    }

    fn fine(&self) -> bool {
        self.window()
            .is_some_and(|window| window.backingScaleFactor() > 1.0)
    }

    fn redraw(&self) {
        let view: &NSView = self;
        view.setNeedsDisplay(true);
    }

    fn set_hovered(&self, hovered: bool) {
        self.ivars().hovered.set(hovered);
        motion::start(self);
    }

    fn follow_theme(&self) {
        self.turn(theme(self) == Theme::Dark);
    }

    pub fn turn(&self, dark: bool) {
        let name = if dark {
            "Switch to light"
        } else {
            "Switch to dark"
        };
        let name = NSString::from_str(name);
        self.setTitle(&name);
        describe(self, &name);
        self.setToolTip(Some(&name));
        let before = self.ivars().dark.replace(Some(dark));
        if before.is_some_and(|before| before != dark) {
            let done = self.ivars().morphing.get().map_or(1.0, |t| ease(t / MORPH));
            self.ivars().morphing.set(Some(MORPH * (1.0 - done.cbrt())));
            motion::start(self);
        }
    }

    fn advance(&self, seconds: f64) -> bool {
        let s = self.ivars();
        let goal = f64::from(u8::from(s.hovered.get()));
        s.hover
            .set(motion::toward(s.hover.get(), goal, seconds / FADE));
        let morphing = s.morphing.get().map(|t| t + seconds);
        s.morphing.set(morphing.filter(|&t| t < MORPH));
        self.redraw();
        s.hover.get() != goal || s.morphing.get().is_some()
    }

    fn paint(&self) {
        let s = self.ivars();
        let theme = theme(self);
        let bounds = self.bounds();
        let middle = NSPoint::new(bounds.size.width / 2.0, bounds.size.height / 2.0);
        let tint = |rest: Rgb| {
            if self.isHighlighted() {
                secondary(theme)
            } else {
                rest.mix(ink(theme), s.hover.get())
            }
        };
        let focus = match &s.kind {
            Kind::Sidebar => {
                paint_sidebar(middle, tint(icon(theme)), self.fine());
                rect(0.0, 0.0, bounds.size.width, bounds.size.height)
            }
            Kind::Switch => {
                let dark = s.dark.get().unwrap_or(theme == Theme::Dark);
                paint_switch(
                    middle,
                    tint(icon(theme)),
                    dark,
                    s.morphing.get(),
                    self.fine(),
                );
                rect(0.0, 0.0, bounds.size.width, bounds.size.height)
            }
            Kind::Word(text) => {
                let (weight, tint) = if s.current.get() || self.isHighlighted() {
                    (Weight::Medium, ink(theme))
                } else {
                    (Weight::Regular, tint(secondary(theme)))
                };
                label(text, 13.0, weight, tint).draw(8.0, 6.0);
                rect(3.0, 3.0, bounds.size.width - 6.0, 22.0)
            }
            Kind::Link(text) | Kind::Address(text) => {
                let tint = if self.isHighlighted() {
                    secondary(theme)
                } else {
                    ink(theme)
                };
                label(text, 13.0, Weight::Regular, tint).draw(8.0, 6.0);
                color(tint).set();
                let (top, thick) = match s.kind {
                    Kind::Address(_) if s.hovered.get() && !self.isHighlighted() => (22.0, 2.0),
                    Kind::Address(_) => (22.0, 1.0),
                    _ => (21.0, 1.0),
                };
                objc2_app_kit::NSRectFill(rect(8.0, top, bounds.size.width - 16.0, thick));
                rect(3.0, 3.0, bounds.size.width - 6.0, 22.0)
            }
            Kind::Dot => {
                let circle = |radius: f64| {
                    NSBezierPath::bezierPathWithOvalInRect(rect(
                        middle.x - radius,
                        middle.y - radius,
                        radius * 2.0,
                        radius * 2.0,
                    ))
                };
                if let Some(fill) = s.fill.get() {
                    color(fill).set();
                    circle(8.0).fill();
                } else {
                    color(secondary(theme)).set();
                    circle(7.5).stroke();
                }
                if s.current.get() {
                    color(ink(theme)).set();
                    let ring = circle(11.0);
                    ring.setLineWidth(2.0);
                    ring.stroke();
                }
                rect(0.0, 0.0, bounds.size.width, bounds.size.height)
            }
        };
        if is_focused(self) {
            focus_ring(focus, theme);
        }
    }
}

pub(super) fn is_focused(view: &NSView) -> bool {
    view.window().is_some_and(|window| {
        window.isKeyWindow()
            && window.firstResponder().is_some_and(|first| {
                std::ptr::addr_eq(Retained::as_ptr(&first), std::ptr::from_ref(view))
            })
    })
}

pub(super) fn focus_ring(frame: NSRect, theme: Theme) {
    let inset = rect(
        frame.origin.x + 1.0,
        frame.origin.y + 1.0,
        frame.size.width - 2.0,
        frame.size.height - 2.0,
    );
    color(prefs::marks(theme).accent).set();
    let ring = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(inset, 4.0, 4.0);
    ring.setLineWidth(2.0);
    ring.stroke();
}

define_class!(
    #[unsafe(super(NSTextField))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoField"]
    #[ivars = Cell<NSRect>]
    pub(super) struct Field;

    impl Field {
        #[unsafe(method(becomeFirstResponder))]
        fn become_first(&self) -> bool {
            let accepted: bool = unsafe { objc2::msg_send![super(self), becomeFirstResponder] };
            self.style_editor();
            super::settings::focused(self);
            accepted
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { objc2::msg_send![super(self), viewDidChangeEffectiveAppearance] }
            self.style_editor();
        }
    }
);

impl Field {
    pub fn new(mtm: MainThreadMarker, name: &str, frame: NSRect) -> Retained<Self> {
        let field: Retained<Self> = unsafe {
            objc2::msg_send![super(mtm.alloc::<Self>().set_ivars(Cell::new(frame))), initWithFrame: frame]
        };
        field.setBordered(false);
        field.setDrawsBackground(false);
        field.setFocusRingType(NSFocusRingType::None);
        describe(&field, &NSString::from_str(name));
        field.place(frame);
        field.style_editor();
        field
    }

    pub fn place(&self, frame: NSRect) {
        self.ivars().set(frame);
        let baseline = || -> f64 { unsafe { objc2::msg_send![self, firstBaselineOffsetFromTop] } };
        let system = typeface::system(13.0, Weight::Regular);
        self.setFont(Some(&system));
        let face = typeface::face(13.0, Weight::Regular);
        if face.drop.is_none() {
            self.setFrame(frame);
            return;
        }
        self.setFrameSize(frame.size);
        let middle = baseline() - typeface::capital(&system) / 2.0;
        self.setFont(Some(&face.font));
        let down = middle - (baseline() - typeface::capital(&face.font) / 2.0);
        let size: NSSize = unsafe { objc2::msg_send![self, intrinsicContentSize] };
        let height = size.height.ceil();
        self.setFrame(rect(
            frame.origin.x,
            frame.origin.y + down.round(),
            frame.size.width,
            height.max(frame.size.height),
        ));
    }

    pub fn refit(&self) {
        self.place(self.ivars().get());
    }

    fn style_editor(&self) {
        let theme = theme(self);
        let marks = prefs::marks(theme);
        self.setTextColor(Some(&color(ink(theme))));
        if let Some(parent) = unsafe { self.superview() } {
            parent.setNeedsDisplay(true);
        }
        let editor = self
            .currentEditor()
            .and_then(|editor| editor.downcast::<NSTextView>().ok());
        if let Some(editor) = editor {
            editor.setInsertionPointColor(Some(&color(ink(theme))));
            let (back, fore) = (color(marks.select), color(marks.select_ink));
            let keys = unsafe {
                [
                    NSBackgroundColorAttributeName,
                    NSForegroundColorAttributeName,
                ]
            };
            let colors =
                NSDictionary::from_slices(&keys, &[&**back as &AnyObject, &**fore as &AnyObject]);
            unsafe { editor.setSelectedTextAttributes(&colors) };
        }
    }
}

pub(super) struct Entry {
    pub name: String,
    pub frame: NSRect,
    pub current: bool,
    pub action: Option<String>,
    pub enabled: bool,
}

pub(super) type Items = RefCell<Vec<Retained<Item>>>;

pub(super) struct ItemState {
    index: usize,
    name: String,
    frame: Cell<NSRect>,
    enabled: Cell<bool>,
    view: Weak<NSView>,
    press: fn(&NSView, usize),
    action: RefCell<Option<String>>,
}

define_class!(
    #[unsafe(super(NSAccessibilityElement))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoListItem"]
    #[ivars = ItemState]
    pub(super) struct Item;

    unsafe impl NSObjectProtocol for Item {}

    impl Item {
        #[unsafe(method(accessibilityPerformPress))]
        fn press(&self) -> bool {
            let enabled = self.ivars().enabled.get();
            if enabled && let Some(view) = self.ivars().view.load() {
                (self.ivars().press)(&view, self.ivars().index);
            }
            enabled
        }

        #[unsafe(method(isAccessibilityEnabled))]
        fn is_enabled(&self) -> bool {
            self.ivars().enabled.get()
        }

        #[unsafe(method(deletePages:))]
        fn delete_pages(&self, _: Option<&AnyObject>) -> bool {
            if let Some(view) = self.ivars().view.load() {
                super::delete_from(&view, self.ivars().index);
            }
            true
        }

        #[unsafe(method(accessibilityFrame))]
        fn frame(&self) -> NSRect {
            let frame = self.ivars().frame.get();
            let Some(view) = self.ivars().view.load() else {
                return frame;
            };
            let frame = view.convertRect_toView(frame, None);
            view.window()
                .map_or(frame, |window| window.convertRectToScreen(frame))
        }
    }
);

impl Item {
    fn new(
        view: &NSView,
        index: usize,
        entry: &Entry,
        press: fn(&NSView, usize),
    ) -> Retained<Self> {
        let this = view.mtm().alloc::<Self>().set_ivars(ItemState {
            index,
            name: entry.name.clone(),
            frame: Cell::new(entry.frame),
            enabled: Cell::new(entry.enabled),
            view: Weak::new(view),
            press,
            action: RefCell::default(),
        });
        unsafe {
            let item: Retained<Self> = objc2::msg_send![super(this), init];
            let _: () = objc2::msg_send![&*item, setAccessibilityRole: ns_string!("AXButton")];
            let _: () = objc2::msg_send![&*item, setAccessibilityParent: view];
            describe(&item, &NSString::from_str(&entry.name));
            item
        }
    }
}

impl Item {
    fn offer(&self, action: Option<&str>) {
        if self.ivars().action.borrow().as_deref() == action {
            return;
        }
        *self.ivars().action.borrow_mut() = action.map(String::from);
        let actions = action.map(|name| unsafe {
            NSAccessibilityCustomAction::initWithName_target_selector(
                NSAccessibilityCustomAction::alloc(),
                &NSString::from_str(name),
                ProtocolObject::from_ref(self),
                sel!(deletePages:),
            )
        });
        let actions = NSArray::from_retained_slice(actions.as_slice());
        let _: () = unsafe { objc2::msg_send![self, setAccessibilityCustomActions: &*actions] };
    }
}

pub(super) fn list_items(
    cache: &Items,
    view: &NSView,
    entries: &[Entry],
    press: fn(&NSView, usize),
) -> Retained<NSArray<Item>> {
    let mut items = cache.borrow_mut();
    let same = items.len() == entries.len()
        && items
            .iter()
            .zip(entries)
            .all(|(item, entry)| item.ivars().name == entry.name);
    if !same {
        *items = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| Item::new(view, index, entry, press))
            .collect();
    }
    for (item, entry) in items.iter().zip(entries) {
        item.ivars().frame.set(entry.frame);
        item.ivars().enabled.set(entry.enabled);
        let _: () = unsafe { objc2::msg_send![&**item, setAccessibilitySelected: entry.current] };
        item.offer(entry.action.as_deref());
    }
    NSArray::from_retained_slice(&items)
}

pub(super) fn describe(view: &NSObject, name: &NSString) {
    let _: () = unsafe { objc2::msg_send![view, setAccessibilityLabel: name] };
}

define_class!(
    #[unsafe(super(NSScrollView))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoScroll"]
    struct Scroll;

    impl Scroll {
        #[unsafe(method(setScrollerStyle:))]
        fn stay_overlaid(&self, _: NSScrollerStyle) {
            let _: () = unsafe {
                objc2::msg_send![super(self), setScrollerStyle: NSScrollerStyle::Overlay]
            };
        }
    }
);

pub(super) fn scroll_view(mtm: MainThreadMarker, frame: NSRect) -> Retained<NSScrollView> {
    let scroll: Retained<Scroll> = unsafe {
        objc2::msg_send![super(mtm.alloc::<Scroll>().set_ivars(())), initWithFrame: frame]
    };
    scroll.setScrollerStyle(NSScrollerStyle::Overlay);
    scroll.setAutohidesScrollers(true);
    scroll.into_super()
}

pub(super) fn arrived_by_keyboard(view: &NSView) -> bool {
    view.window()
        .and_then(|window| window.currentEvent())
        .is_some_and(|event| event.r#type() == NSEventType::KeyDown)
}

pub(super) fn later(object: &NSObject, action: Sel, delay: f64) {
    unsafe {
        objc2::msg_send![object, performSelector: action, withObject: None::<&AnyObject>, afterDelay: delay]
    }
}

pub(super) fn cancel_later(object: &NSObject, action: Sel) {
    unsafe {
        objc2::msg_send![
            objc2::class!(NSObject),
            cancelPreviousPerformRequestsWithTarget: object,
            selector: action,
            object: None::<&AnyObject>
        ]
    }
}

pub(super) fn track(
    view: &NSView,
    slot: &RefCell<Option<Retained<NSTrackingArea>>>,
    events: NSTrackingAreaOptions,
) {
    if slot.borrow().is_some() {
        return;
    }
    let area = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            objc2::AnyThread::alloc(),
            rect(0.0, 0.0, 0.0, 0.0),
            events
                | NSTrackingAreaOptions::ActiveInKeyWindow
                | NSTrackingAreaOptions::InVisibleRect,
            Some(view),
            None,
        )
    };
    view.addTrackingArea(&area);
    *slot.borrow_mut() = Some(area);
}

fn paint_sidebar(middle: NSPoint, tint: Rgb, fine: bool) {
    let (line, panel) = if fine { (1.4, 6.4) } else { (1.0, 6.0) };
    color(tint).set();
    let outline = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
        rect(
            middle.x - 7.0 + line / 2.0,
            middle.y - 6.0 + line / 2.0,
            14.0 - line,
            12.0 - line,
        ),
        3.3 - line / 2.0,
        3.3 - line / 2.0,
    );
    outline.setLineWidth(line);
    outline.stroke();
    NSGraphicsContext::saveGraphicsState_class();
    NSBezierPath::bezierPathWithRect(rect(middle.x - 8.0, middle.y - 8.0, panel, 16.0)).addClip();
    outline.fill();
    NSGraphicsContext::restoreGraphicsState_class();
}

fn ease(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

fn paint_switch(middle: NSPoint, tint: Rgb, dark: bool, elapsed: Option<f64>, fine: bool) {
    let toward = |progress: f64| if dark { progress } else { 1.0 - progress };
    let sun = toward(elapsed.map_or(1.0, |t| ease(t / MORPH)));
    let rays = toward(elapsed.map_or(1.0, |t| ease((t - if dark { 0.08 } else { 0.0 }) / 0.2)));
    let circle =
        |x: f64, y: f64, radius: f64| rect(x - radius, y - radius, radius * 2.0, radius * 2.0);
    let (moon, disc, bite) = if fine {
        (6.2, 3.844, 3.8)
    } else {
        (6.0, 4.0, 4.0)
    };
    NSGraphicsContext::saveGraphicsState_class();
    let clip = NSBezierPath::bezierPathWithRect(circle(middle.x, middle.y, 30.0));
    clip.appendBezierPathWithOvalInRect(circle(
        middle.x + 4.0 + 9.0 * sun,
        middle.y - bite - 9.0 * sun,
        5.0,
    ));
    clip.setWindingRule(NSWindingRule::EvenOdd);
    clip.addClip();
    color(tint).set();
    NSBezierPath::bezierPathWithOvalInRect(circle(middle.x, middle.y, moon + (disc - moon) * sun))
        .fill();
    NSGraphicsContext::restoreGraphicsState_class();
    if rays > 0.0 {
        color(tint).colorWithAlphaComponent(rays).set();
        let (line, near, far, cap) = if fine {
            (1.4, 0.6, 2.2, NSLineCapStyle::Round)
        } else {
            (2.0, 0.0, 3.0, NSLineCapStyle::Butt)
        };
        let straight = [
            (8.0, near, 8.0, far),
            (8.0, 16.0 - far, 8.0, 16.0 - near),
            (near, 8.0, far, 8.0),
            (16.0 - far, 8.0, 16.0 - near, 8.0),
        ];
        let slanted = [
            (2.8, 2.8, 3.9, 3.9),
            (12.1, 12.1, 13.2, 13.2),
            (2.8, 13.2, 3.9, 12.1),
            (12.1, 3.9, 13.2, 2.8),
        ];
        for (rays, line, cap) in [(straight, line, cap), (slanted, 1.4, NSLineCapStyle::Round)] {
            let path = NSBezierPath::bezierPath();
            path.setLineWidth(line);
            path.setLineCapStyle(cap);
            for (x0, y0, x1, y1) in rays {
                path.moveToPoint(NSPoint::new(middle.x - 8.0 + x0, middle.y - 8.0 + y0));
                path.lineToPoint(NSPoint::new(middle.x - 8.0 + x1, middle.y - 8.0 + y1));
            }
            path.stroke();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_app_kit::{NSBitmapImageRep, NSDeviceRGBColorSpace};

    fn alpha(scale: isize, paint: impl Fn(NSPoint)) -> impl Fn(isize, isize) -> u8 {
        let side = 24 * scale;
        let rep = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                objc2::AnyThread::alloc(), std::ptr::null_mut(), side, side, 8, 4, true, false,
                NSDeviceRGBColorSpace, side * 4, 32,
            )
        }
        .unwrap();
        rep.setSize(NSSize::new(24.0, 24.0));
        let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep).unwrap();
        NSGraphicsContext::saveGraphicsState_class();
        NSGraphicsContext::setCurrentContext(Some(&context));
        paint(NSPoint::new(12.0, 12.0));
        context.flushGraphics();
        NSGraphicsContext::restoreGraphicsState_class();
        move |x, y| unsafe { *rep.bitmapData().offset((y * side + x) * 4 + 3) }
    }

    #[test]
    fn icons_land_on_whole_pixels_at_1x() {
        let tint = Rgb(0, 0, 0);
        let sidebar = alpha(1, |middle| paint_sidebar(middle, tint, false));
        let row: Vec<_> = (4..20).map(|x| sidebar(x, 12)).collect();
        assert_eq!(
            row,
            [0, 255, 255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 255, 0]
        );
        assert_eq!(
            [5, 6, 7, 17, 18].map(|y| sidebar(14, y)),
            [0, 255, 0, 255, 0]
        );
        let sun = alpha(1, |middle| paint_switch(middle, tint, true, None, false));
        assert_eq!([10, 11, 12, 13].map(|x| sun(x, 5)), [0, 255, 255, 0]);
        assert_eq!([3, 4, 6, 7].map(|x| sun(x, 12)), [0, 255, 255, 0]);
    }
}
