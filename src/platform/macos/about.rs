use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    time::{Duration, Instant},
};

use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class,
    rc::Retained,
    runtime::{AnyObject, NSObjectProtocol},
    sel,
};
use objc2_app_kit::{
    NSBackgroundColorAttributeName, NSBezierPath, NSColor, NSDownArrowFunctionKey, NSEvent,
    NSEventModifierFlags, NSFontAttributeName, NSForegroundColorAttributeName,
    NSMutableParagraphStyle, NSPageDownFunctionKey, NSPageUpFunctionKey,
    NSParagraphStyleAttributeName, NSRectFill, NSScrollView, NSScrollerStyle,
    NSStandardKeyBindingResponding, NSTextView, NSTrackingArea, NSTrackingAreaOptions,
    NSUpArrowFunctionKey, NSView, NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSBundle, NSDictionary, NSMutableAttributedString, NSPoint,
    NSRange, NSRect, NSSize, NSString, NSURL, ns_string,
};

use crate::{
    colors::{Rgb, ink, paper},
    document::Theme,
};

use super::{
    control::{Control, Entry, Item, Items, describe, list_items, track},
    font_list::ROW,
    layout::rect,
    motion::{self, Spring},
    paper::{Weight, color, grey, label, secondary, theme},
    prefs, settings, typeface,
};

const WIDTH: f64 = 492.0;
const SHORT: f64 = 304.0;
const TALL: f64 = 520.0;
const STRIP: f64 = 32.0;
const GAP: f64 = 8.0;
const REPOSITORY: &str = "https://github.com/elevatesoft/griffo";
const PROBLEM: &str = "https://github.com/elevatesoft/griffo/issues/new";

struct Parts {
    links: [Retained<Control>; 3],
    to_settings: Retained<Control>,
    to_about: Retained<Control>,
    summary: Retained<NSView>,
    list: Retained<Licenses>,
    scroll: Retained<NSScrollView>,
}

#[derive(Default)]
pub(super) struct AboutState {
    parts: RefCell<Option<Parts>>,
    licenses: Cell<bool>,
    height: Cell<Spring>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoAbout"]
    #[ivars = AboutState]
    pub(super) struct About;

    unsafe impl NSObjectProtocol for About {}

    impl About {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool { true }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _: NSRect) { self.paint(); }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { objc2::msg_send![super(self), viewDidChangeEffectiveAppearance] }
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(advanceMotion:))]
        fn advance_motion(&self, seconds: f64) -> bool {
            let mut height = self.ivars().height.get();
            let moving = height.advance(seconds);
            self.ivars().height.set(height);
            settings::set_height(self, height.at.clamp(SHORT, TALL).round());
            moving
        }

        #[unsafe(method(cancelOperation:))]
        fn cancel(&self, _: Option<&AnyObject>) {
            if !self.ivars().licenses.get() {
                super::show_panel(false);
            } else if !self.list().is_some_and(|list| list.close()) {
                self.show(false);
            }
        }

        #[unsafe(method(showSettings:))]
        fn show_settings(&self, _: Option<&AnyObject>) { super::show_panel(false); }

        #[unsafe(method(showAbout:))]
        fn show_about(&self, _: Option<&AnyObject>) { self.show(false); }

        #[unsafe(method(showLicenses:))]
        fn show_licenses(&self, _: Option<&AnyObject>) { self.show(true); }

        #[unsafe(method(openRepository:))]
        fn open_repository(&self, _: Option<&AnyObject>) { browse(REPOSITORY); }

        #[unsafe(method(reportProblem:))]
        fn report_problem(&self, _: Option<&AnyObject>) { browse(PROBLEM); }
    }
);

fn browse(address: &str) {
    if let Some(url) = NSURL::URLWithString(&NSString::from_str(address)) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}

fn version() -> String {
    NSBundle::mainBundle()
        .objectForInfoDictionaryKey(ns_string!("GriffoDisplayVersion"))
        .and_then(|version| version.downcast::<NSString>().ok())
        .map_or_else(|| env!("CARGO_PKG_VERSION").into(), |it| it.to_string())
}

fn about_lines() -> [String; 3] {
    [
        "Griffo".into(),
        format!("Version {}", version()),
        "MIT License, © 2026 Elevatesoft".into(),
    ]
}

impl About {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let view: Retained<Self> = unsafe {
            objc2::msg_send![
                super(mtm.alloc::<Self>().set_ivars(AboutState::default())),
                initWithFrame: rect(0.0, 0.0, WIDTH, SHORT)
            ]
        };
        let links = [
            (
                "elevatesoft/griffo",
                180.0,
                sel!(openRepository:),
                Some(REPOSITORY),
            ),
            (
                "Report a problem",
                220.0,
                sel!(reportProblem:),
                Some(PROBLEM),
            ),
            (
                "Griffo and open-source libraries",
                260.0,
                sel!(showLicenses:),
                None,
            ),
        ]
        .map(|(text, top, action, address)| {
            let link = Control::address(mtm, text, 152.0, top, Some(&view), action);
            link.setToolTip(address.map(NSString::from_str).as_deref());
            view.addSubview(&link);
            link
        });
        let corner = |text: &str, name, action| {
            let word = Control::word(mtm, text, 0.0, 8.0, Some(&view), action);
            describe(&word, name);
            view.addSubview(&word);
            word
        };
        let to_settings = corner(
            "Settings",
            ns_string!("Back to Settings"),
            sel!(showSettings:),
        );
        let to_about = corner("About", ns_string!("Back to About"), sel!(showAbout:));

        let summary = NSView::initWithFrame(mtm.alloc(), rect(152.0, 76.0, 316.0, 56.0));
        unsafe {
            let words = NSString::from_str(&about_lines().join(", "));
            let _: () = objc2::msg_send![&*summary, setAccessibilityElement: true];
            let _: () =
                objc2::msg_send![&*summary, setAccessibilityRole: ns_string!("AXStaticText")];
            let _: () = objc2::msg_send![&*summary, setAccessibilityValue: &*words];
        }
        view.addSubview(&summary);

        let list = Licenses::new(mtm);
        let scroll =
            NSScrollView::initWithFrame(mtm.alloc(), rect(0.0, STRIP, WIDTH, TALL - STRIP));
        scroll.setScrollerStyle(NSScrollerStyle::Overlay);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDrawsBackground(false);
        scroll.setAutomaticallyAdjustsContentInsets(false);
        scroll.setDocumentView(Some(&list));
        view.addSubview(&scroll);

        *view.ivars().parts.borrow_mut() = Some(Parts {
            links,
            to_settings,
            to_about,
            summary,
            list,
            scroll,
        });
        view
    }

    fn list(&self) -> Option<Retained<Licenses>> {
        let parts = self.ivars().parts.borrow();
        parts.as_ref().map(|parts| parts.list.clone())
    }

    pub fn arrive(&self) {
        super::refit(self);
        self.ivars().height.set(Spring::resting(SHORT));
        settings::set_height(self, SHORT);
        self.show(false);
    }

    fn show(&self, licenses: bool) {
        let s = self.ivars();
        s.licenses.set(licenses);
        let parts = s.parts.borrow();
        let Some(parts) = parts.as_ref() else { return };
        for link in &parts.links {
            link.setHidden(licenses);
        }
        parts.summary.setHidden(licenses);
        parts.to_settings.setHidden(licenses);
        parts.to_about.setHidden(!licenses);
        parts.scroll.setHidden(!licenses);
        settings::place_corner(&parts.to_settings, "Settings");
        settings::place_corner(&parts.to_about, "About");
        if licenses {
            parts.list.arrive();
        } else {
            parts.list.close();
        }
        if let Some(window) = self.window() {
            window.setTitle(&NSString::from_str(self.title()));
            unsafe {
                parts.links[0].setNextKeyView(Some(&parts.links[1]));
                parts.links[1].setNextKeyView(Some(&parts.links[2]));
                parts.links[2].setNextKeyView(Some(&parts.to_settings));
                parts.to_settings.setNextKeyView(Some(&parts.links[0]));
                self.setNextKeyView(Some(&parts.links[0]));
                parts.list.setNextKeyView(Some(&parts.to_about));
                parts.to_about.setNextKeyView(Some(&parts.list));
            }
            if licenses {
                window.makeFirstResponder(Some(&parts.list));
                parts.scroll.flashScrollers();
            } else {
                window.makeFirstResponder(Some(self));
            }
        }
        let mut height = s.height.get();
        height.goal = if licenses { TALL } else { SHORT };
        s.height.set(height);
        if height.moving() {
            motion::start(self);
        }
        self.setNeedsDisplay(true);
    }

    fn title(&self) -> &'static str {
        if self.ivars().licenses.get() {
            "Licenses"
        } else {
            "About"
        }
    }

    fn paint(&self) {
        let theme = theme(self);
        color(paper(theme)).set();
        NSRectFill(self.bounds());
        settings::paint_title(self.title(), theme);
        if self.ivars().licenses.get() {
            return;
        }
        paint_icon(24.0, 56.0, 96.0 / 1024.0, theme);
        let lines = about_lines();
        for (index, line) in lines.iter().enumerate() {
            let (weight, tint) = if index == 0 {
                (Weight::Semibold, ink(theme))
            } else {
                (Weight::Regular, secondary(theme))
            };
            label(line, 13.0, weight, tint).draw(152.0, 76.0 + 20.0 * index as f64);
        }
        for (text, top) in [("GitHub", 180.0), ("Problems", 220.0), ("Licenses", 260.0)] {
            label(text, 13.0, Weight::Regular, ink(theme)).draw(24.0, top);
        }
    }
}

type Curve = [(f64, f64); 3];

const CORNER: [Curve; 3] = [
    [(733.17, 0.0), (791.98, 0.0), (855.27, 20.02)],
    [(924.39, 45.17), (978.83, 99.61), (1003.98, 168.73)],
    [(1024.0, 232.02), (1024.0, 290.83), (1024.0, 408.44)],
];
const FEATHERS: [[Curve; 2]; 3] = [
    [
        [(360.82, 765.25), (532.59, 756.25), (661.41, 749.5)],
        [(647.54, 895.55), (455.44, 927.41), (232.0, 772.0)],
    ],
    [
        [(389.71, 691.64), (599.99, 584.5), (757.69, 504.15)],
        [(803.73, 659.48), (578.02, 801.3), (232.0, 772.0)],
    ],
    [
        [(377.37, 592.48), (571.2, 353.12), (716.58, 173.6)],
        [(821.6, 308.19), (622.93, 593.17), (232.0, 772.0)],
    ],
];

fn paint_icon(left: f64, top: f64, scale: f64, theme: Theme) {
    let at =
        |(x, y): (f64, f64), down: f64| NSPoint::new(left + x * scale, top + (y + down) * scale);
    let curve = |path: &NSBezierPath, [first, second, end]: Curve, down: f64| {
        path.curveToPoint_controlPoint1_controlPoint2(
            at(end, down),
            at(first, down),
            at(second, down),
        );
    };
    let sheet = |down: f64| {
        let path = NSBezierPath::bezierPath();
        path.moveToPoint(at((408.44, 0.0), down));
        for turns in 0..4 {
            let turn = |point| (0..turns).fold(point, |(x, y), _| (1024.0 - y, x));
            path.lineToPoint(at(turn((615.56, 0.0)), down));
            for part in CORNER {
                curve(&path, part.map(turn), down);
            }
        }
        path.closePath();
        path
    };
    if theme == Theme::Light {
        let shadow = sheet(8.0);
        NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, 1.0 / 255.0).set();
        for ring in 1..=24 {
            shadow.setLineWidth(4.5 * f64::from(ring) * scale);
            shadow.stroke();
        }
    }
    color(paper(theme)).set();
    sheet(0.0).fill();
    color(ink(theme)).set();
    for feather in FEATHERS {
        let path = NSBezierPath::bezierPath();
        path.moveToPoint(at((232.0, 772.0), 0.0));
        for part in feather {
            curve(&path, part, 0.0);
        }
        path.fill();
    }
}

struct Library {
    name: String,
    license: String,
    file: Option<PathBuf>,
}

fn libraries() -> Vec<Library> {
    let folder = NSBundle::mainBundle()
        .resourcePath()
        .map(|path| PathBuf::from(path.to_string()).join("Licenses"));
    folder
        .and_then(|folder| {
            let index = NSString::from_str(folder.join("Index.plist").to_str()?);
            let rows: Option<Retained<NSArray>> = unsafe {
                objc2::msg_send![objc2::class!(NSArray), arrayWithContentsOfFile: &*index]
            };
            let rows = rows?
                .to_vec()
                .into_iter()
                .filter_map(|row| {
                    let row = row.downcast::<NSDictionary>().ok()?;
                    let text = |key: &NSString| {
                        let value = row.objectForKey(key)?;
                        Some(value.downcast::<NSString>().ok()?.to_string())
                    };
                    Some(Library {
                        name: text(ns_string!("Name"))?,
                        license: text(ns_string!("License"))?,
                        file: Some(folder.join(text(ns_string!("File"))?)),
                    })
                })
                .collect::<Vec<_>>();
            (!rows.is_empty()).then_some(rows)
        })
        .unwrap_or_else(|| {
            vec![Library {
                name: "Griffo".into(),
                license: "MIT".into(),
                file: None,
            }]
        })
}

impl Library {
    fn text(&self) -> String {
        match &self.file {
            Some(file) => std::fs::read_to_string(file)
                .unwrap_or_else(|_| "This license can’t be read. Its file is missing.".into()),
            None => include_str!("../../../LICENSE")
                .trim()
                .split("\n\n")
                .map(|part| part.replace('\n', " "))
                .collect::<Vec<_>>()
                .join("\n\n"),
        }
    }
}

pub(super) struct LicensesState {
    libraries: RefCell<Vec<Library>>,
    active: Cell<usize>,
    open: Cell<Option<usize>>,
    height: Cell<f64>,
    text: Retained<NSTextView>,
    typed: RefCell<(String, Option<Instant>)>,
    items: Items,
    tracking: RefCell<Option<Retained<NSTrackingArea>>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoLicenses"]
    #[ivars = LicensesState]
    pub(super) struct Licenses;

    unsafe impl NSObjectProtocol for Licenses {}

    impl Licenses {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool { true }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool { true }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) { self.paint(dirty); }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { objc2::msg_send![super(self), viewDidChangeEffectiveAppearance] }
            self.tint();
            self.setNeedsDisplay(true);
        }

        #[unsafe(method_id(accessibilityChildren))]
        fn accessibility_children(&self) -> Option<Retained<NSArray<AnyObject>>> {
            let s = self.ivars();
            let entries = s
                .libraries
                .borrow()
                .iter()
                .enumerate()
                .map(|(row, library)| Entry {
                    name: format!("{}, {}", library.name, library.license),
                    frame: rect(16.0, self.top(row), 460.0, ROW),
                    current: s.open.get() == Some(row),
                    action: None,
                    enabled: true,
                })
                .collect::<Vec<_>>();
            let rows = list_items(&s.items, self, &entries, toggle);
            let mut children: Vec<Retained<AnyObject>> = rows
                .to_vec()
                .into_iter()
                .map(|row: Retained<Item>| Retained::into_super(Retained::into_super(Retained::into_super(row))))
                .collect();
            if let Some(open) = s.open.get() {
                let text: &AnyObject = &s.text;
                children.insert(open + 1, text.retain());
            }
            Some(NSArray::from_retained_slice(&children))
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking(&self) {
            unsafe { objc2::msg_send![super(self), updateTrackingAreas] }
            track(self, &self.ivars().tracking, NSTrackingAreaOptions::MouseMoved);
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            if let Some(row) = self.row_at(event) { self.activate(row, false); }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if let Some(window) = self.window() { window.makeFirstResponder(Some(self)); }
            if let Some(row) = self.row_at(event) { self.toggle(row); }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if !self.key(event) {
                unsafe { objc2::msg_send![super(self), keyDown: event] }
            }
        }
    }
);

fn toggle(row: usize) {
    super::with_about(|about| {
        if let Some(list) = about.list() {
            list.toggle(row);
        }
    });
}

fn styled(text: &str) -> Retained<NSMutableAttributedString> {
    let whole = NSMutableAttributedString::new();
    let face = typeface::face(13.0, Weight::Regular);
    let blocks: Vec<&str> = text.trim().split("\n\n").collect();
    let lines = blocks.iter().enumerate().flat_map(|(index, block)| {
        let count = block.lines().count();
        let more = index + 1 < blocks.len();
        block
            .lines()
            .enumerate()
            .map(move |(line, words)| (words, line + 1 == count && more))
    });
    for (line, gap) in lines {
        if whole.length() > 0 {
            whole.appendAttributedString(&NSAttributedString::from_nsstring(ns_string!("\n")));
        }
        let part = NSMutableAttributedString::initWithString(
            NSMutableAttributedString::alloc(),
            &NSString::from_str(line),
        );
        let style = NSMutableParagraphStyle::new();
        style.setMinimumLineHeight(20.0);
        style.setMaximumLineHeight(20.0);
        if gap {
            style.setParagraphSpacing(12.0);
        }
        let range = NSRange::new(0, part.length());
        unsafe {
            part.addAttribute_value_range(NSFontAttributeName, &face.font, range);
            part.addAttribute_value_range(NSParagraphStyleAttributeName, &style, range);
        }
        whole.appendAttributedString(&part);
    }
    whole
}

impl Licenses {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let text = NSTextView::initWithFrame(mtm.alloc(), rect(24.0, 0.0, 436.0, 20.0));
        text.setEditable(false);
        text.setSelectable(true);
        text.setDrawsBackground(false);
        text.setTextContainerInset(NSSize::new(0.0, 0.0));
        text.setHidden(true);
        if let Some(container) = unsafe { text.textContainer() } {
            container.setLineFragmentPadding(0.0);
        }
        let this = mtm.alloc::<Self>().set_ivars(LicensesState {
            libraries: RefCell::default(),
            active: Cell::new(0),
            open: Cell::new(None),
            height: Cell::new(0.0),
            text,
            typed: RefCell::default(),
            items: Items::default(),
            tracking: RefCell::default(),
        });
        let this: Retained<Self> = unsafe {
            objc2::msg_send![super(this), initWithFrame: rect(0.0, 0.0, WIDTH, TALL - STRIP)]
        };
        this.addSubview(&this.ivars().text);
        this
    }

    fn arrive(&self) {
        let s = self.ivars();
        if s.libraries.borrow().is_empty() {
            *s.libraries.borrow_mut() = libraries();
        }
        s.active.set(0);
        self.fit();
        self.scrollPoint(NSPoint::new(0.0, 0.0));
    }

    fn top(&self, row: usize) -> f64 {
        let s = self.ivars();
        let text = match s.open.get() {
            Some(open) if open < row => s.height.get() + GAP * 2.0,
            _ => 0.0,
        };
        GAP + row as f64 * ROW + text
    }

    fn fit(&self) {
        let count = self.ivars().libraries.borrow().len();
        let height = (self.top(count) + GAP).max(TALL - STRIP);
        self.setFrameSize(NSSize::new(WIDTH, height));
        self.setNeedsDisplay(true);
    }

    fn close(&self) -> bool {
        let s = self.ivars();
        let Some(open) = s.open.take() else {
            return false;
        };
        if let Some(window) = self.window() {
            window.makeFirstResponder(Some(self));
        }
        s.text.setHidden(true);
        s.text.setString(ns_string!(""));
        self.fit();
        self.activate(open, true);
        true
    }

    fn toggle(&self, row: usize) {
        let s = self.ivars();
        let before = self.top(row);
        let seen = self.visibleRect().origin.y;
        let was = s.open.get();
        self.close();
        if was != Some(row) {
            let text = s.libraries.borrow().get(row).map(Library::text);
            let Some(text) = text else { return };
            let text = styled(&text);
            s.open.set(Some(row));
            if let Some(storage) = unsafe { s.text.textStorage() } {
                storage.setAttributedString(&text);
            }
            self.tint();
            let used = unsafe { s.text.layoutManager().zip(s.text.textContainer()) }.map(
                |(manager, container)| {
                    manager.ensureLayoutForTextContainer(&container);
                    manager.usedRectForTextContainer(&container).size.height
                },
            );
            s.height.set(used.unwrap_or(20.0).ceil());
            let drop = typeface::face(13.0, Weight::Regular).drop.unwrap_or(0.0);
            s.text.setFrame(rect(
                24.0,
                self.top(row) + ROW + GAP + drop,
                436.0,
                s.height.get(),
            ));
            s.text.setHidden(false);
            self.fit();
        }
        self.scrollPoint(NSPoint::new(0.0, seen + self.top(row) - before));
        self.activate(row, true);
    }

    fn tint(&self) {
        let text = &self.ivars().text;
        let theme = theme(self);
        let marks = prefs::marks(theme);
        text.setTextColor(Some(&color(ink(theme))));
        let (back, fore) = (color(marks.select), color(marks.select_ink));
        let keys = unsafe {
            [
                NSBackgroundColorAttributeName,
                NSForegroundColorAttributeName,
            ]
        };
        let colors =
            NSDictionary::from_slices(&keys, &[&**back as &AnyObject, &**fore as &AnyObject]);
        unsafe { text.setSelectedTextAttributes(&colors) };
    }

    fn activate(&self, row: usize, reveal: bool) {
        self.ivars().active.set(row);
        self.setNeedsDisplay(true);
        if reveal {
            self.scrollRectToVisible(rect(0.0, self.top(row) - GAP, 10.0, ROW + GAP));
        }
    }

    fn row_at(&self, event: &NSEvent) -> Option<usize> {
        let at = self.convertPoint_fromView(event.locationInWindow(), None);
        let count = self.ivars().libraries.borrow().len();
        (16.0..476.0)
            .contains(&at.x)
            .then(|| (0..count).find(|&row| (self.top(row)..self.top(row) + ROW).contains(&at.y)))
            .flatten()
    }

    #[allow(non_upper_case_globals)]
    fn key(&self, event: &NSEvent) -> bool {
        let s = self.ivars();
        let modified = NSEventModifierFlags::Command | NSEventModifierFlags::Control;
        if event.modifierFlags().intersects(modified) {
            return false;
        }
        let Some(character) = event
            .charactersIgnoringModifiers()
            .and_then(|s| s.to_string().chars().next())
        else {
            return false;
        };
        let last = s.libraries.borrow().len().saturating_sub(1);
        let active = s.active.get();
        let page = |down: bool| {
            if let Some(scroll) = self.enclosingScrollView() {
                unsafe {
                    if down {
                        scroll.pageDown(None);
                    } else {
                        scroll.pageUp(None);
                    }
                }
            }
        };
        let typing = s
            .typed
            .borrow()
            .1
            .is_some_and(|last| last.elapsed() < Duration::from_secs(1));
        match character as u32 {
            NSUpArrowFunctionKey => self.activate(active.saturating_sub(1), true),
            NSDownArrowFunctionKey => self.activate((active + 1).min(last), true),
            NSPageUpFunctionKey => page(false),
            NSPageDownFunctionKey => page(true),
            0x0D | 0x03 => self.toggle(active),
            0x20 if !typing => self.toggle(active),
            code if character.is_control() || (0xF700..=0xF8FF).contains(&code) => return false,
            _ => {
                let mut typed = s.typed.borrow_mut();
                if !typing {
                    typed.0.clear();
                }
                typed.0.extend(character.to_lowercase());
                typed.1 = Some(Instant::now());
                let found = s
                    .libraries
                    .borrow()
                    .iter()
                    .position(|library| library.name.to_lowercase().starts_with(&typed.0));
                if let Some(row) = found {
                    self.activate(row, true);
                }
            }
        }
        true
    }

    fn paint(&self, dirty: NSRect) {
        let s = self.ivars();
        let theme = theme(self);
        let draw = |text: &str, tint: Rgb, x: f64, top: f64| {
            label(text, 13.0, Weight::Regular, tint).draw(x, top + 6.0);
        };
        for (row, library) in s.libraries.borrow().iter().enumerate() {
            let top = self.top(row);
            if top + ROW < dirty.origin.y {
                continue;
            }
            if top > dirty.origin.y + dirty.size.height {
                break;
            }
            let active = s.active.get() == row;
            if active {
                color(grey(theme, 0xD4, 0x4F)).set();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                    rect(16.0, top, 460.0, ROW),
                    4.0,
                    4.0,
                )
                .fill();
            }
            draw(&library.name, ink(theme), 24.0, top);
            let tint = if active { ink(theme) } else { secondary(theme) };
            draw(&library.license, tint, 316.0, top);
        }
    }
}
