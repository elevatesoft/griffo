use std::cell::{Cell, RefCell};

use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class,
    rc::Retained,
    runtime::{AnyObject, NSObjectProtocol, ProtocolObject, Sel},
    sel,
};
use objc2_app_kit::{
    NSBackingStoreType, NSColorPanel, NSColorSpace, NSControl, NSControlTextEditingDelegate,
    NSFontAttributeName, NSForegroundColorAttributeName, NSRectFill, NSScrollView, NSScrollerStyle,
    NSTextField, NSTextFieldDelegate, NSTextView, NSView, NSViewBoundsDidChangeNotification,
    NSWindow, NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{
    NSMutableAttributedString, NSNotification, NSNotificationCenter, NSPoint, NSRange, NSRect,
    NSSize, NSString, ns_string,
};

use crate::colors::{ACCENTS, Appearance, Choice, Pick, Prefs, Rgb, SELECTS, by_theme, ink, paper};
use crate::document::Theme;

use super::{
    control::{Control, Field, Kind, cancel_later, describe, later},
    font_list::FontList,
    layout::rect,
    margins::Mode,
    motion::{self, Spring},
    paper::{Weight, color, hairline, label, secondary, text_width, theme},
    prefs, typeface,
};

const MOTION: f64 = 100.0;
const MARGINS: f64 = MOTION + 40.0;
const ROWS: [f64; 2] = [MARGINS + 40.0, MARGINS + 80.0];
const FONT: f64 = MARGINS + 120.0;
const FONT_TAG: isize = 2;
const CLOSED: f64 = FONT + 44.0;
const OPEN: f64 = CLOSED + 216.0;
const MARGIN_CHOICES: [(&str, Mode); 3] = [
    ("Original", Mode::Original),
    ("Top and bottom", Mode::Vertical),
    ("All sides", Mode::All),
];

struct Row {
    dots: Vec<Retained<Control>>,
    swatch: Retained<Control>,
    field: Retained<Field>,
}

struct Fonts {
    field: Retained<Field>,
    pinned: Retained<FontList>,
    list: Retained<FontList>,
    scroll: Retained<NSScrollView>,
}

#[derive(Default)]
pub(super) struct SettingsState {
    fonts: RefCell<Option<Fonts>>,
    installed: RefCell<Vec<String>>,
    families: RefCell<Vec<Option<String>>>,
    active: Cell<usize>,
    open: Cell<bool>,
    height: Cell<Spring>,
    words: RefCell<Vec<Retained<Control>>>,
    margin_words: RefCell<Vec<Retained<Control>>>,
    motion: RefCell<Vec<Retained<Control>>>,
    corner: RefCell<Option<Retained<Control>>>,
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

        #[unsafe(method(showAbout:))]
        fn show_about(&self, _: Option<&AnyObject>) { super::show_panel(true); }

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

        #[unsafe(method(pickPageMargins:))]
        fn pick_page_margins(&self, sender: &NSControl) {
            if let Some((_, mode)) = MARGIN_CHOICES.get(sender.tag() as usize) {
                super::set_page_margins(*mode);
                self.refresh();
            }
        }

        #[unsafe(method(pickMotion:))]
        fn pick_motion(&self, sender: &NSControl) {
            super::set_reduce_motion(sender.tag() == 1);
            self.refresh();
        }

        #[unsafe(method(advanceMotion:))]
        fn advance_motion(&self, seconds: f64) -> bool { self.grow(seconds) }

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

        #[unsafe(method(openFonts:))]
        fn open_fonts(&self, _: Option<&AnyObject>) { self.open(); }

        #[unsafe(method(listDidScroll:))]
        fn list_did_scroll(&self, _: &NSNotification) { self.setNeedsDisplay(true); }
    }

    unsafe impl NSControlTextEditingDelegate for Settings {
        #[unsafe(method(controlTextDidBeginEditing:))]
        fn did_begin(&self, notification: &NSNotification) {
            if !edits_font(notification) { self.begin(notification); }
        }

        #[unsafe(method(controlTextDidChange:))]
        fn did_change(&self, notification: &NSNotification) {
            if edits_font(notification) {
                self.filter();
                return;
            }
            self.begin(notification);
            self.typed();
        }

        #[unsafe(method(controlTextDidEndEditing:))]
        fn did_end(&self, notification: &NSNotification) {
            if edits_font(notification) {
                self.close();
                return;
            }
            cancel_later(self, sel!(settleHex:));
            self.ivars().editing.set(None);
            self.ivars().invalid.set(None);
            self.refresh();
        }

        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn command(&self, field: &NSControl, _: &NSTextView, command: Sel) -> bool {
            if field.tag() == FONT_TAG {
                return self.font_command(command).into();
            }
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
    if row == 0 { &ACCENTS } else { &SELECTS }
}

fn pick(prefs: &mut Prefs, row: usize) -> &mut Pick {
    if row == 0 {
        &mut prefs.accent
    } else {
        &mut prefs.select
    }
}

pub(super) fn window(mtm: MainThreadMarker) -> (Retained<NSWindow>, Retained<Settings>) {
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            mtm.alloc(),
            rect(0.0, 0.0, 492.0, CLOSED),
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
    (window, view)
}

pub(super) fn set_height(view: &NSView, height: f64) {
    let Some(window) = view.window() else { return };
    let mut frame = window.frame();
    frame.origin.y += frame.size.height - height;
    frame.size.height = height;
    if let Some(screen) = window.screen() {
        frame.origin.y = frame.origin.y.max(screen.visibleFrame().origin.y);
    }
    window.setFrame_display(frame, true);
}

pub(super) fn paint_title(text: &str, theme: Theme) {
    let title = label(text, 13.0, Weight::Semibold, ink(theme));
    title.draw(((492.0 - title.width()) / 2.0).round(), 8.0);
}

pub(super) fn place_corner(word: &Control, text: &str) {
    let width = text_width(text, 13.0, Weight::Regular);
    word.setFrameOrigin(NSPoint::new((468.0 - width).round(), 2.0));
}

fn field_text(text: &str, tint: Rgb) -> Retained<NSMutableAttributedString> {
    let string = NSMutableAttributedString::initWithString(
        NSMutableAttributedString::alloc(),
        &NSString::from_str(text),
    );
    let range = NSRange::new(0, string.length());
    let face = typeface::face(13.0, Weight::Regular);
    unsafe {
        string.addAttribute_value_range(NSFontAttributeName, &face.font, range);
        string.addAttribute_value_range(NSForegroundColorAttributeName, &color(tint), range);
    }
    string
}

fn edits_font(notification: &NSNotification) -> bool {
    notification
        .object()
        .and_then(|object| object.downcast::<NSTextField>().ok())
        .is_some_and(|field| field.tag() == FONT_TAG)
}

pub(super) fn focused(field: &Field) {
    if field.tag() == FONT_TAG {
        super::with_settings(|settings| later(settings, sel!(openFonts:), 0.0));
    }
}

pub(super) fn point_at(index: usize) {
    super::with_settings(|settings| {
        if let Some(fonts) = settings.ivars().fonts.borrow().as_ref() {
            settings.activate(fonts, index, false);
        }
    });
}

pub(super) fn choose_font(index: usize) {
    super::with_settings(|settings| settings.choose(index));
}

pub(super) fn choose_first(row: usize) {
    choose_font(row);
}

pub(super) fn choose_later(row: usize) {
    choose_font(row + 1);
}

impl Settings {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let view: Retained<Self> = unsafe {
            objc2::msg_send![
                super(mtm.alloc::<Self>().set_ivars(SettingsState::default())),
                initWithFrame: rect(0.0, 0.0, 492.0, CLOSED)
            ]
        };
        view.ivars().height.set(Spring::resting(CLOSED));
        let words = |names: &[&str], top: f64, action| {
            names
                .iter()
                .enumerate()
                .map(|(tag, name)| {
                    let word = Control::word(mtm, name, 152.0, top, Some(&view), action);
                    word.setTag(tag as isize);
                    view.addSubview(&word);
                    word
                })
                .collect()
        };
        *view.ivars().words.borrow_mut() =
            words(&["System", "Light", "Dark"], 60.0, sel!(pickAppearance:));
        *view.ivars().motion.borrow_mut() = words(&["Off", "On"], MOTION, sel!(pickMotion:));
        *view.ivars().margin_words.borrow_mut() = words(
            &MARGIN_CHOICES.map(|(name, _)| name),
            MARGINS,
            sel!(pickPageMargins:),
        );
        let names = [
            ["Black or white", "Red", "Orange", "Green", "Blue", "Violet"],
            ["Gray", "Yellow", "Orange", "Green", "Blue", "Pink"],
        ];
        for (row, top) in ROWS.into_iter().enumerate() {
            let part = ["accent", "select"][row];
            let dot = |name: &str, centre: f64, tag: usize, action| {
                let dot = Control::new(
                    mtm,
                    Kind::Dot,
                    &format!("{name} {part} color"),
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
                &format!("Hex {part} color"),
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
        view.add_fonts();
        let corner = Control::corner(mtm, "About", Some(&view), sel!(showAbout:));
        describe(&corner, ns_string!("About Griffo"));
        view.addSubview(&corner);
        *view.ivars().corner.borrow_mut() = Some(corner);
        view.refresh();
        view
    }

    fn add_fonts(&self) {
        let mtm = self.mtm();
        let field = Field::new(mtm, "Interface font", rect(150.0, FONT, 320.0, 17.0));
        field.setTag(FONT_TAG);
        unsafe { field.setDelegate(Some(ProtocolObject::from_ref(self))) };
        self.addSubview(&field);
        let pinned = FontList::new(mtm);
        pinned.setFrameOrigin(NSPoint::new(0.0, FONT + 26.0));
        let list = FontList::new(mtm);
        let scroll = NSScrollView::initWithFrame(mtm.alloc(), rect(0.0, 0.0, 492.0, 10.0));
        scroll.setScrollerStyle(NSScrollerStyle::Overlay);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDrawsBackground(false);
        scroll.setAutomaticallyAdjustsContentInsets(false);
        scroll.setDocumentView(Some(&list));
        let clip = scroll.contentView();
        clip.setPostsBoundsChangedNotifications(true);
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                self,
                sel!(listDidScroll:),
                Some(NSViewBoundsDidChangeNotification),
                Some(&clip),
            );
        }
        pinned.setHidden(true);
        scroll.setHidden(true);
        self.addSubview(&pinned);
        self.addSubview(&scroll);
        *self.ivars().fonts.borrow_mut() = Some(Fonts {
            field,
            pinned,
            list,
            scroll,
        });
    }

    fn open(&self) {
        let s = self.ivars();
        if s.open.replace(true) {
            return;
        }
        *s.installed.borrow_mut() = typeface::installed(self.mtm());
        if let Some(fonts) = s.fonts.borrow().as_ref() {
            fonts.field.setStringValue(ns_string!(""));
        }
        self.head_for(OPEN);
        self.filter();
        if let Some(fonts) = s.fonts.borrow().as_ref() {
            fonts.scroll.flashScrollers();
        }
    }

    fn close(&self) {
        let s = self.ivars();
        if !s.open.replace(false) {
            return;
        }
        self.head_for(CLOSED);
        self.refresh();
    }

    pub fn leave(&self) {
        self.stop_editing();
        self.ivars().height.set(Spring::resting(CLOSED));
        self.grow(f64::INFINITY);
    }

    pub fn arrive(&self) {
        set_height(self, CLOSED);
        self.refresh();
        self.stop_editing();
    }

    fn head_for(&self, height: f64) {
        let mut spring = self.ivars().height.get();
        spring.goal = height;
        self.ivars().height.set(spring);
        motion::start(self);
    }

    fn grow(&self, seconds: f64) -> bool {
        let s = self.ivars();
        let mut height = s.height.get();
        let moving = height.advance(seconds);
        s.height.set(height);
        set_height(self, height.at.clamp(CLOSED, OPEN).round());
        if !moving
            && !s.open.get()
            && let Some(fonts) = s.fonts.borrow().as_ref()
        {
            fonts.pinned.setHidden(true);
            fonts.scroll.setHidden(true);
        }
        moving
    }

    fn filter(&self) {
        let s = self.ivars();
        let fonts = s.fonts.borrow();
        let Some(fonts) = fonts.as_ref().filter(|_| s.open.get()) else {
            return;
        };
        let query = fonts.field.stringValue().to_string();
        let pinned = usize::from(query.trim().is_empty());
        let families = typeface::search(&s.installed.borrow(), &query);
        fonts.pinned.setHidden(pinned == 0);
        fonts.pinned.set_families(vec![None], 0);
        let top = FONT + 26.0 + if pinned == 1 { 34.0 } else { 0.0 };
        fonts
            .scroll
            .setFrame(rect(0.0, top, 492.0, (OPEN - top).max(0.0)));
        fonts
            .list
            .set_families(families.get(pinned..).unwrap_or_default().to_vec(), pinned);
        fonts.list.scrollPoint(NSPoint::new(0.0, 0.0));
        fonts.scroll.setHidden(false);
        let chosen = typeface::chosen().map(|(name, _)| name);
        let active = if pinned == 1 {
            families.iter().position(|family| *family == chosen)
        } else {
            None
        };
        *s.families.borrow_mut() = families;
        self.activate(fonts, active.unwrap_or(0), true);
    }

    fn activate(&self, fonts: &Fonts, index: usize, reveal: bool) {
        self.ivars().active.set(index);
        fonts.pinned.set_active(Some(index), false);
        fonts.list.set_active(Some(index), reveal);
        self.setNeedsDisplay(true);
    }

    fn font_command(&self, command: Sel) -> bool {
        let s = self.ivars();
        let count = s.families.borrow().len();
        let active = s.active.get();
        let step = |index: usize| {
            if let Some(fonts) = s.fonts.borrow().as_ref() {
                self.activate(fonts, index, true);
            }
        };
        if command == sel!(insertNewline:) {
            self.choose(active);
        } else if command == sel!(cancelOperation:) {
            self.stop_editing();
        } else if command == sel!(moveUp:) {
            step(active.saturating_sub(1));
        } else if command == sel!(moveDown:) {
            step((active + 1).min(count.saturating_sub(1)));
        } else {
            return false;
        }
        true
    }

    fn choose(&self, index: usize) {
        let family = self.ivars().families.borrow().get(index).cloned();
        let Some(family) = family else { return };
        self.stop_editing();
        typeface::choose(family);
        super::refit(self);
        super::font_changed();
        self.refresh();
    }

    fn change(&self, row: usize, change: impl FnOnce(&mut Pick)) {
        prefs::update(|prefs| change(pick(prefs, row)));
        super::prefs_changed();
        self.refresh();
    }

    pub fn refresh(&self) {
        let theme = theme(self);
        let mut prefs = prefs::get();
        let margins = Mode::get();
        for (words, chosen, top) in [
            (&self.ivars().words, prefs.appearance as usize, 60.0),
            (
                &self.ivars().motion,
                usize::from(prefs.reduce_motion),
                MOTION,
            ),
        ] {
            let mut x = 144.0;
            for (index, word) in words.borrow().iter().enumerate() {
                word.set_current(index == chosen);
                word.setFrameOrigin(NSPoint::new(x, top - 6.0));
                x += word.frame().size.width + 4.0;
            }
        }
        if let Some(corner) = self.ivars().corner.borrow().as_ref() {
            place_corner(corner, "About");
        }
        let mut x = 144.0;
        for (word, (name, mode)) in self
            .ivars()
            .margin_words
            .borrow()
            .iter()
            .zip(MARGIN_CHOICES)
        {
            let current = mode == margins;
            let weight = if current {
                Weight::Medium
            } else {
                Weight::Regular
            };
            let width = text_width(name, 13.0, weight);
            word.set_current(current);
            word.setFrameOrigin(NSPoint::new(x, MARGINS - 6.0));
            word.setFrameSize(NSSize::new(width.ceil() + 16.0, 28.0));
            x += width + 20.0;
        }
        self.name_font();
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

    fn name_font(&self) {
        let fonts = self.ivars().fonts.borrow();
        let Some(fonts) = fonts.as_ref().filter(|_| !self.ivars().open.get()) else {
            return;
        };
        let theme = theme(self);
        let (name, missing) = match typeface::chosen() {
            Some((name, installed)) => (name, !installed),
            None => ("System font".into(), false),
        };
        let text = NSMutableAttributedString::new();
        text.appendAttributedString(&field_text(&name, ink(theme)));
        if missing {
            text.appendAttributedString(&field_text(" — not installed", secondary(theme)));
        }
        fonts
            .field
            .setPlaceholderAttributedString(Some(&field_text(&name, secondary(theme))));
        fonts.field.setAttributedStringValue(&text);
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
            label(text, size, Weight::Regular, tint).draw(x, y);
        };
        paint_title("Settings", theme);
        text("Appearance", 13.0, ink(theme), 24.0, 60.0);
        text("Reduce motion", 13.0, ink(theme), 24.0, MOTION);
        text("Page margins", 13.0, ink(theme), 24.0, MARGINS);
        text("Accent color", 13.0, ink(theme), 24.0, ROWS[0]);
        text("Select color", 13.0, ink(theme), 24.0, ROWS[1]);
        text("Interface font", 13.0, ink(theme), 24.0, FONT);
        let open = self.ivars().open.get();
        color(if open { ink(theme) } else { hairline(theme) }).set();
        let thick = if open { 2.0 } else { 1.0 };
        NSRectFill(rect(152.0, FONT + 18.0, 316.0, thick));
        if let Some(fonts) = self.ivars().fonts.borrow().as_ref()
            && !fonts.pinned.isHidden()
            && fonts.scroll.contentView().bounds().origin.y > 0.0
        {
            color(hairline(theme)).set();
            NSRectFill(rect(152.0, FONT + 57.0, 316.0, 1.0));
        }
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
                text("Not a hex color", 11.0, secondary(theme), 392.0, top + 21.0);
            }
        }
    }
}
