use std::cell::{Cell, RefCell};

use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, rc::Retained,
    runtime::NSObjectProtocol,
};
use objc2_app_kit::{
    NSBezierPath, NSEvent, NSLineBreakMode, NSTextAlignment, NSTrackingArea, NSTrackingAreaOptions,
    NSView,
};
use objc2_foundation::{NSArray, NSRect, NSSize};

use crate::colors::ink;

use super::{
    control::{Entry, Item, Items, list_items, track},
    layout::rect,
    paper::{Weight, color, compose, grey, secondary, theme},
    settings,
    typeface::{Face, family_face, system},
};

pub(super) const ROW: f64 = 28.0;

pub(super) struct FontListState {
    families: RefCell<Vec<Option<String>>>,
    faces: RefCell<Vec<Option<Face>>>,
    base: Cell<usize>,
    active: Cell<Option<usize>>,
    items: Items,
    tracking: RefCell<Option<Retained<NSTrackingArea>>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoFontList"]
    #[ivars = FontListState]
    pub(super) struct FontList;

    unsafe impl NSObjectProtocol for FontList {}

    impl FontList {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool { true }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) { self.paint(dirty); }

        #[unsafe(method_id(accessibilityChildren))]
        fn accessibility_children(&self) -> Option<Retained<NSArray<Item>>> {
            let s = self.ivars();
            let base = s.base.get();
            let entries = s
                .families
                .borrow()
                .iter()
                .enumerate()
                .map(|(row, family)| Entry {
                    name: family.clone().unwrap_or_else(|| "System font".into()),
                    frame: rect(144.0, row as f64 * ROW, 332.0, ROW),
                    current: s.active.get() == Some(base + row),
                    action: None,
                    enabled: true,
                })
                .collect::<Vec<_>>();
            let press = if base == 0 { settings::choose_first } else { settings::choose_later };
            Some(list_items(&s.items, self, &entries, press))
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking(&self) {
            unsafe { objc2::msg_send![super(self), updateTrackingAreas] }
            track(self, &self.ivars().tracking, NSTrackingAreaOptions::MouseMoved);
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            if let Some(row) = self.row_at(event) { settings::point_at(row); }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if let Some(row) = self.row_at(event) { settings::choose_font(row); }
        }
    }
);

impl FontList {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(FontListState {
            families: RefCell::default(),
            faces: RefCell::default(),
            base: Cell::new(0),
            active: Cell::new(None),
            items: Items::default(),
            tracking: RefCell::default(),
        });
        unsafe { objc2::msg_send![super(this), initWithFrame: rect(0.0, 0.0, 492.0, ROW)] }
    }

    pub fn set_families(&self, families: Vec<Option<String>>, base: usize) {
        let s = self.ivars();
        self.setFrameSize(NSSize::new(492.0, families.len().max(1) as f64 * ROW));
        *s.faces.borrow_mut() = vec![None; families.len()];
        *s.families.borrow_mut() = families;
        s.base.set(base);
        self.setNeedsDisplay(true);
    }

    pub fn set_active(&self, active: Option<usize>, reveal: bool) {
        let s = self.ivars();
        s.active.set(active);
        self.setNeedsDisplay(true);
        let row = active.and_then(|active| active.checked_sub(s.base.get()));
        if let Some(row) = row.filter(|&row| reveal && row < s.families.borrow().len()) {
            self.scrollRectToVisible(rect(0.0, row as f64 * ROW, 10.0, ROW));
        }
    }

    fn row_at(&self, event: &NSEvent) -> Option<usize> {
        let at = self.convertPoint_fromView(event.locationInWindow(), None);
        let row = (at.y / ROW).floor();
        let count = self.ivars().families.borrow().len();
        ((144.0..476.0).contains(&at.x) && row >= 0.0 && (row as usize) < count)
            .then(|| self.ivars().base.get() + row as usize)
    }

    fn paint(&self, dirty: NSRect) {
        let s = self.ivars();
        let theme = theme(self);
        let plain = || Face {
            font: system(13.0, Weight::Regular),
            drop: None,
        };
        let draw = |text: &str, face: &Face, tint, row: usize| {
            compose(
                text,
                13.0,
                face,
                tint,
                None,
                NSTextAlignment::Left,
                NSLineBreakMode::ByClipping,
            )
            .draw(152.0, row as f64 * ROW + 6.0);
        };
        let families = s.families.borrow();
        if families.is_empty() {
            let face = super::typeface::face(13.0, Weight::Regular);
            draw("No matching font", &face, secondary(theme), 0);
            return;
        }
        let first = (dirty.origin.y / ROW).floor().max(0.0) as usize;
        let last = ((dirty.origin.y + dirty.size.height) / ROW).ceil() as usize;
        let rows = first..last.min(families.len());
        for row in rows {
            if s.active.get() == Some(s.base.get() + row) {
                color(grey(theme, 0xD4, 0x4F)).set();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                    rect(144.0, row as f64 * ROW, 332.0, ROW),
                    4.0,
                    4.0,
                )
                .fill();
            }
            let family = families[row].as_deref();
            let face = s.faces.borrow_mut()[row]
                .get_or_insert_with(|| family.and_then(family_face).unwrap_or_else(plain))
                .clone();
            draw(family.unwrap_or("System font"), &face, ink(theme), row);
        }
    }
}
