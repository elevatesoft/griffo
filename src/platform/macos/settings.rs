use std::cell::{Cell, RefCell};

use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class,
    rc::Retained,
    runtime::{AnyObject, NSObjectProtocol, ProtocolObject, Sel},
    sel,
};
use objc2_app_kit::{
    NSAttributedStringNSStringDrawing, NSBackingStoreType, NSColorPanel, NSColorSpace, NSControl,
    NSControlTextEditingDelegate, NSRectFill, NSTextField, NSTextFieldDelegate, NSTextView, NSView,
    NSWindow, NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{NSNotification, NSPoint, NSRect, NSString, ns_string};

use crate::colors::{
    ACCENTS, Appearance, Choice, HIGHLIGHTS, Pick, Prefs, Rgb, by_theme, ink, paper,
};

use super::{
    control::{Control, Field, Kind, cancel_later, later},
    layout::rect,
    paper::{Weight, color, hairline, label, secondary, theme},
    prefs,
};

const ROWS: [f64; 2] = [100.0, 140.0];

struct Row {
    dots: Vec<Retained<Control>>,
    swatch: Retained<Control>,
    field: Retained<Field>,
}

#[derive(Default)]
pub(super) struct SettingsState {
    words: RefCell<Vec<Retained<Control>>>,
    rows: RefCell<Vec<Row>>,
    editing: Cell<Option<usize>>,
    invalid: Cell<Option<usize>>,
    length: Cell<usize>,
    panel: Cell<Option<usize>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoSettings"]
    #[ivars = SettingsState]
    pub(super) struct Settings;

    unsafe impl NSObjectProtocol for Settings {}

    impl Settings {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool { true }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _: NSRect) { self.paint(); }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { objc2::msg_send![super(self), viewDidChangeEffectiveAppearance] }
            self.refresh();
        }

        #[unsafe(method(cancelOperation:))]
        fn cancel(&self, _: Option<&AnyObject>) {
            if let Some(window) = self.window() { window.performClose(None); }
        }

        #[unsafe(method(pickAppearance:))]
        fn pick_appearance(&self, sender: &NSControl) {
            let appearance = match sender.tag() {
                1 => Appearance::Light,
                2 => Appearance::Dark,
                _ => Appearance::System,
            };
            super::set_appearance(appearance);
            self.refresh();
        }

        #[unsafe(method(pickPreset:))]
        fn pick_preset(&self, sender: &NSControl) {
            let (row, index) = ((sender.tag() / 10) as usize, (sender.tag() % 10) as usize);
            self.stop_editing();
            self.change(row, |pick| pick.choice = Choice::Preset(index));
        }

        #[unsafe(method(pickCustom:))]
        fn pick_custom(&self, sender: &NSControl) {
            let row = sender.tag() as usize;
            self.stop_editing();
            let pick = *pick(&mut prefs::get(), row);
            if pick.custom.is_some() {
                self.change(row, |pick| pick.choice = Choice::Custom);
            }
            let panel = NSColorPanel::sharedColorPanel(self.mtm());
            self.ivars().panel.set(None);
            panel.setShowsAlpha(false);
            panel.setContinuous(true);
            unsafe {
                panel.setTarget(Some(self));
                panel.setAction(Some(sel!(panelChanged:)));
            }
            panel.setColor(&color(pick.custom.unwrap_or(pick.typed(presets(row), theme(self)))));
            self.ivars().panel.set(Some(row));
            panel.makeKeyAndOrderFront(None);
        }

        #[unsafe(method(panelChanged:))]
        fn panel_changed(&self, panel: &NSColorPanel) {
            let Some(row) = self.ivars().panel.get() else { return };
            let Some(chosen) = panel.color().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())
            else { return };
            let byte = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
            let chosen = Rgb(
                byte(chosen.redComponent()),
                byte(chosen.greenComponent()),
                byte(chosen.blueComponent()),
            );
            self.change(row, |pick| {
                pick.custom = Some(chosen);
                pick.choice = Choice::Custom;
            });
        }

        #[unsafe(method(settleHex:))]
        fn settle_hex(&self, _: Option<&AnyObject>) { self.commit(false); }
    }

    unsafe impl NSControlTextEditingDelegate for Settings {
        #[unsafe(method(controlTextDidBeginEditing:))]
        fn did_begin(&self, notification: &NSNotification) { self.begin(notification); }

        #[unsafe(method(controlTextDidChange:))]
        fn did_change(&self, notification: &NSNotification) {
            self.begin(notification);
            self.typed();
        }

        #[unsafe(method(controlTextDidEndEditing:))]
        fn did_end(&self, _: &NSNotification) {
            cancel_later(self, sel!(settleHex:));
            self.ivars().editing.set(None);
            self.ivars().invalid.set(None);
            self.refresh();
        }

        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn command(&self, _: &NSControl, _: &NSTextView, command: Sel) -> bool {
            if command == sel!(insertNewline:) {
                self.commit(true);
                true
            } else if command == sel!(cancelOperation:) {
                if let Some(window) = self.window() { window.performClose(None); }
                true
            } else {
                false
            }
        }
    }

    unsafe impl NSTextFieldDelegate for Settings {}
);

fn presets(row: usize) -> &'static [(Rgb, Rgb); 6] {
    if row == 0 { &ACCENTS } else { &HIGHLIGHTS }
}

fn pick(prefs: &mut Prefs, row: usize) -> &mut Pick {
    if row == 0 {
        &mut prefs.accent
    } else {
        &mut prefs.highlight
    }
}

pub(super) fn window(mtm: MainThreadMarker) -> Retained<NSWindow> {
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            mtm.alloc(),
            rect(0.0, 0.0, 492.0, 184.0),
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::FullSizeContentView,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(ns_string!("Settings"));
    window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    window.setTitlebarAppearsTransparent(true);
    let view = Settings::new(mtm);
    window.setContentView(Some(&view));
    window.setInitialFirstResponder(Some(&view));
    window.center();
    window
}

impl Settings {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let view: Retained<Self> = unsafe {
            objc2::msg_send![
                super(mtm.alloc::<Self>().set_ivars(SettingsState::default())),
                initWithFrame: rect(0.0, 0.0, 492.0, 184.0)
            ]
        };
        let mut x = 152.0;
        for (tag, name) in ["System", "Light", "Dark"].into_iter().enumerate() {
            let word = Control::word(mtm, name, x, 60.0, Some(&view), sel!(pickAppearance:));
            word.setTag(tag as isize);
            x += word.frame().size.width - 16.0 + 20.0;
            view.addSubview(&word);
            view.ivars().words.borrow_mut().push(word);
        }
        let names = [
            ["Black or white", "Red", "Orange", "Green", "Blue", "Violet"],
            ["Grey", "Yellow", "Orange", "Green", "Blue", "Pink"],
        ];
        for (row, top) in ROWS.into_iter().enumerate() {
            let part = ["accent", "highlight"][row];
            let dot = |name: &str, centre: f64, tag: usize, action| {
                let dot = Control::new(
                    mtm,
                    Kind::Dot,
                    &format!("{name} {part}"),
                    rect(centre - 15.0, top + 8.0 - 15.0, 30.0, 30.0),
                    Some(&view),
                    action,
                );
                dot.setTag(tag as isize);
                view.addSubview(&dot);
                dot
            };
            let dots = names[row]
                .into_iter()
                .enumerate()
                .map(|(index, name)| {
                    dot(
                        name,
                        160.0 + 32.0 * index as f64,
                        row * 10 + index,
                        sel!(pickPreset:),
                    )
                })
                .collect();
            let swatch = dot("Custom", 364.0, row, sel!(pickCustom:));
            let field = Field::new(
                mtm,
                &format!("Hex {part} colour"),
                rect(390.0, top, 82.0, 17.0),
            );
            field.setTag(row as isize);
            unsafe { field.setDelegate(Some(ProtocolObject::from_ref(&*view))) };
            view.addSubview(&field);
            view.ivars().rows.borrow_mut().push(Row {
                dots,
                swatch,
                field,
            });
        }
        view.refresh();
        view
    }

    fn change(&self, row: usize, change: impl FnOnce(&mut Pick)) {
        prefs::update(|prefs| change(pick(prefs, row)));
        super::prefs_changed();
        self.refresh();
    }

    pub fn refresh(&self) {
        let theme = theme(self);
        let mut prefs = prefs::get();
        let chosen = prefs.appearance as usize;
        for (index, word) in self.ivars().words.borrow().iter().enumerate() {
            word.set_current(index == chosen);
        }
        for (index, row) in self.ivars().rows.borrow().iter().enumerate() {
            let pick = *pick(&mut prefs, index);
            for (preset, dot) in row.dots.iter().enumerate() {
                dot.set_fill(Some(by_theme(presets(index)[preset], theme)));
                dot.set_current(pick.choice == Choice::Preset(preset));
            }
            row.swatch.set_fill(pick.custom);
            row.swatch.set_current(pick.choice == Choice::Custom);
            if self.ivars().editing.get() != Some(index) {
                let value = pick.typed(presets(index), theme).to_string();
                row.field.setStringValue(&NSString::from_str(&value));
            }
        }
        self.setNeedsDisplay(true);
    }

    fn stop_editing(&self) {
        if let Some(window) = self.window() {
            window.makeFirstResponder(Some(self));
        }
    }

    fn begin(&self, notification: &NSNotification) {
        let field = notification
            .object()
            .and_then(|object| object.downcast::<NSTextField>().ok());
        if let Some(field) = field {
            let row = field.tag() as usize;
            if self.ivars().editing.replace(Some(row)) != Some(row) {
                self.ivars().length.set(7);
            }
        }
        self.setNeedsDisplay(true);
    }

    fn text(&self) -> Option<(usize, String)> {
        let row = self.ivars().editing.get()?;
        let rows = self.ivars().rows.borrow();
        Some((row, rows[row].field.stringValue().to_string()))
    }

    fn typed(&self) {
        let Some((row, text)) = self.text() else {
            return;
        };
        let digits = text.trim().trim_start_matches('#').len();
        let pasted = text.len() > self.ivars().length.replace(text.len()) + 1;
        self.ivars().invalid.set(None);
        cancel_later(self, sel!(settleHex:));
        match Rgb::parse(&text) {
            Some(value) if digits == 6 || pasted => self.enter(row, value),
            _ => later(self, sel!(settleHex:), 0.5),
        }
        self.setNeedsDisplay(true);
    }

    fn enter(&self, row: usize, value: Rgb) {
        let theme = theme(self);
        self.change(row, |pick| pick.enter(value, presets(row), theme));
    }

    fn commit(&self, returned: bool) {
        cancel_later(self, sel!(settleHex:));
        let Some((row, text)) = self.text() else {
            return;
        };
        if text.trim().is_empty() {
            if returned {
                self.change(row, |pick| pick.choice = Choice::Preset(0));
                self.stop_editing();
            }
            return;
        }
        match Rgb::parse(&text) {
            Some(value) => {
                self.enter(row, value);
                if returned {
                    self.stop_editing();
                }
            }
            None => self.ivars().invalid.set(Some(row)),
        }
        self.setNeedsDisplay(true);
    }

    fn paint(&self) {
        let theme = theme(self);
        color(paper(theme)).set();
        NSRectFill(self.bounds());
        let text = |text: &str, size: f64, tint: Rgb, x: f64, y: f64| {
            label(text, size, Weight::Regular, tint).drawAtPoint(NSPoint::new(x, y));
        };
        let title = label("Settings", 13.0, Weight::Semibold, ink(theme));
        let x = ((self.bounds().size.width - title.size().width) / 2.0).round();
        title.drawAtPoint(NSPoint::new(x, 8.0));
        text("Appearance", 13.0, ink(theme), 24.0, 60.0);
        text("Accent colour", 13.0, ink(theme), 24.0, ROWS[0]);
        text("Highlight colour", 13.0, ink(theme), 24.0, ROWS[1]);
        for (row, top) in ROWS.into_iter().enumerate() {
            let editing = self
                .ivars()
                .rows
                .borrow()
                .get(row)
                .is_some_and(|row| row.field.currentEditor().is_some());
            let (tint, height) = if editing {
                (ink(theme), 2.0)
            } else {
                (hairline(theme), 1.0)
            };
            color(tint).set();
            NSRectFill(rect(392.0, top + 18.0, 76.0, height));
            if self.ivars().invalid.get() == Some(row) {
                text(
                    "Not a hex colour",
                    11.0,
                    secondary(theme),
                    392.0,
                    top + 21.0,
                );
            }
        }
    }
}
