use std::cell::{Cell, RefCell};

use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, rc::Retained, sel,
};
use objc2_app_kit::{
    NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSAttributedStringNSExtendedStringDrawing, NSAttributedStringNSStringDrawing, NSBezierPath,
    NSColor, NSFontAttributeName, NSForegroundColorAttributeName, NSLineBreakMode,
    NSMutableParagraphStyle, NSParagraphStyleAttributeName, NSRectFill, NSStringDrawingOptions,
    NSTextAlignment, NSView,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSMutableAttributedString, NSPoint, NSRange, NSRect, NSSize,
    NSString,
};

use crate::{
    colors::{Rgb, ink, paper},
    document::Theme,
};

use super::{
    App,
    control::{Control, FRAME, Field, Kind, describe, later},
    layout::rect,
    typeface::{Face, face},
};

pub(super) const STRIP: f64 = 32.0;
pub(super) const SIDEBAR: f64 = 240.0;

pub(super) fn theme(view: &NSView) -> Theme {
    let names = unsafe { NSArray::from_slice(&[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]) };
    let appearance = view
        .effectiveAppearance()
        .bestMatchFromAppearancesWithNames(&names);
    if appearance.as_deref() == Some(unsafe { NSAppearanceNameDarkAqua }) {
        Theme::Dark
    } else {
        Theme::Light
    }
}

pub(super) fn grey(theme: Theme, light: u8, dark: u8) -> Rgb {
    let value = match theme {
        Theme::Light => light,
        Theme::Dark => dark,
    };
    Rgb(value, value, value)
}

pub(super) fn secondary(theme: Theme) -> Rgb {
    grey(theme, 0x6B, 0x9A)
}

pub(super) fn icon(theme: Theme) -> Rgb {
    grey(theme, 0x48, 0xC0)
}

pub(super) fn hairline(theme: Theme) -> Rgb {
    grey(theme, 0xDA, 0x3D)
}

pub(super) fn color(value: Rgb) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(
        f64::from(value.0) / 255.0,
        f64::from(value.1) / 255.0,
        f64::from(value.2) / 255.0,
        1.0,
    )
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Weight {
    Regular,
    Medium,
    Semibold,
}

pub(super) struct Text {
    string: Retained<NSAttributedString>,
    drop: f64,
}

impl Text {
    pub fn width(&self) -> f64 {
        self.string.size().width
    }

    pub fn height(&self, width: f64) -> f64 {
        self.string
            .boundingRectWithSize_options_context(
                NSSize::new(width, 10_000.0),
                NSStringDrawingOptions::UsesLineFragmentOrigin,
                None,
            )
            .size
            .height
            .ceil()
    }

    pub fn draw(&self, x: f64, y: f64) {
        self.string.drawAtPoint(NSPoint::new(x, y + self.drop));
    }

    pub fn draw_in(&self, frame: NSRect) {
        self.string.drawInRect(rect(
            frame.origin.x,
            frame.origin.y + self.drop,
            frame.size.width,
            frame.size.height,
        ));
    }

    pub fn draw_truncated(&self, mut frame: NSRect) {
        frame.origin.y += self.drop;
        self.string.drawWithRect_options_context(
            frame,
            NSStringDrawingOptions::UsesLineFragmentOrigin
                | NSStringDrawingOptions::TruncatesLastVisibleLine,
            None,
        );
    }
}

pub(super) fn label(text: &str, size: f64, weight: Weight, tint: Rgb) -> Text {
    styled(
        text,
        size,
        weight,
        tint,
        None,
        NSTextAlignment::Left,
        NSLineBreakMode::ByWordWrapping,
    )
}

pub(super) fn styled(
    text: &str,
    size: f64,
    weight: Weight,
    tint: Rgb,
    line: Option<f64>,
    align: NSTextAlignment,
    breaks: NSLineBreakMode,
) -> Text {
    compose(text, size, &face(size, weight), tint, line, align, breaks)
}

pub(super) fn compose(
    text: &str,
    size: f64,
    face: &Face,
    tint: Rgb,
    line: Option<f64>,
    align: NSTextAlignment,
    breaks: NSLineBreakMode,
) -> Text {
    let line = line.or(face.drop.map(|_| if size > 12.0 { 16.0 } else { 14.0 }));
    let string = NSMutableAttributedString::initWithString(
        NSMutableAttributedString::alloc(),
        &NSString::from_str(text),
    );
    let range = NSRange::new(0, string.length());
    let style = NSMutableParagraphStyle::new();
    style.setAlignment(align);
    style.setLineBreakMode(breaks);
    if let Some(line) = line {
        style.setMinimumLineHeight(line);
        style.setMaximumLineHeight(line);
    }
    unsafe {
        string.addAttribute_value_range(NSFontAttributeName, &face.font, range);
        string.addAttribute_value_range(NSForegroundColorAttributeName, &color(tint), range);
        string.addAttribute_value_range(NSParagraphStyleAttributeName, &style, range);
    }
    Text {
        string: Retained::into_super(string),
        drop: face.drop.unwrap_or(0.0),
    }
}

pub(super) fn text_width(text: &str, size: f64, weight: Weight) -> f64 {
    label(text, size, weight, Rgb(0, 0, 0)).width()
}

pub(super) struct StripState {
    pub sidebar: RefCell<Option<Retained<Control>>>,
    pub switch: RefCell<Option<Retained<Control>>>,
    pub field: RefCell<Option<Retained<Field>>>,
    name: RefCell<String>,
    edited: Cell<bool>,
    saving: Cell<bool>,
    status: RefCell<String>,
    finding: Cell<bool>,
    inset: Cell<f64>,
    shown: Cell<bool>,
    alpha: Cell<f64>,
    ticking: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoTitleStrip"]
    #[ivars = StripState]
    pub(super) struct TitleStrip;

    impl TitleStrip {
        #[unsafe(method(isOpaque))]
        fn opaque(&self) -> bool { true }

        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool { true }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn can_move_window(&self) -> bool { true }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _: NSRect) { self.paint(); }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { objc2::msg_send![super(self), viewDidChangeEffectiveAppearance] }
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(tick:))]
        fn tick(&self, _: Option<&objc2::runtime::AnyObject>) {
            let s = self.ivars();
            let goal = f64::from(u8::from(s.shown.get()));
            let step = FRAME / 0.1;
            s.alpha.set(s.alpha.get() + (goal - s.alpha.get()).clamp(-step, step));
            self.setNeedsDisplay(true);
            if s.alpha.get() == goal {
                s.ticking.set(false);
            } else {
                later(self, sel!(tick:), FRAME);
            }
        }
    }
);

impl TitleStrip {
    pub fn new(mtm: MainThreadMarker, frame: NSRect, app: &App, sidebar: bool) -> Retained<Self> {
        let state = StripState {
            sidebar: RefCell::default(),
            switch: RefCell::default(),
            field: RefCell::default(),
            name: RefCell::default(),
            edited: Cell::new(false),
            saving: Cell::new(false),
            status: RefCell::default(),
            finding: Cell::new(false),
            inset: Cell::new(0.0),
            shown: Cell::new(false),
            alpha: Cell::new(0.0),
            ticking: Cell::new(false),
        };
        let strip: Retained<Self> = unsafe {
            objc2::msg_send![super(mtm.alloc::<Self>().set_ivars(state)), initWithFrame: frame]
        };
        let switch = Control::new(
            mtm,
            Kind::Switch,
            "Switch to dark",
            rect(78.0, 4.0, 24.0, 24.0),
            Some(app),
            sel!(toggleTheme:),
        );
        strip.addSubview(&switch);
        *strip.ivars().switch.borrow_mut() = Some(switch);
        if sidebar {
            strip.enable_sidebar(app);
        }
        strip
    }

    pub fn enable_sidebar(&self, app: &App) {
        let s = self.ivars();
        if s.sidebar.borrow().is_some() {
            return;
        }
        let button = Control::new(
            self.mtm(),
            Kind::Sidebar,
            "Show sidebar",
            rect(78.0, 4.0, 24.0, 24.0),
            Some(app),
            sel!(toggleSidebar:),
        );
        self.addSubview(&button);
        *s.sidebar.borrow_mut() = Some(button);
        if let Some(switch) = s.switch.borrow().as_ref() {
            switch.setFrameOrigin(NSPoint::new(106.0, 4.0));
        }
    }

    pub fn switch_centre(&self) -> NSPoint {
        let frame = self
            .ivars()
            .switch
            .borrow()
            .as_ref()
            .map_or(rect(78.0, 4.0, 24.0, 24.0), |switch| switch.frame());
        NSPoint::new(frame.origin.x + 12.0, frame.origin.y + 12.0)
    }

    pub fn set_title(&self, name: &str, edited: bool) {
        *self.ivars().name.borrow_mut() = name.into();
        self.ivars().edited.set(edited);
        self.setNeedsDisplay(true);
    }

    pub fn set_saving(&self, saving: bool) {
        self.ivars().saving.set(saving);
        self.setNeedsDisplay(true);
    }

    pub fn set_status(&self, status: String) {
        if *self.ivars().status.borrow() != status {
            *self.ivars().status.borrow_mut() = status;
            self.setNeedsDisplay(true);
        }
    }

    pub fn set_inset(&self, inset: f64) {
        self.ivars().inset.set(inset);
        if let Some(sidebar) = self.ivars().sidebar.borrow().as_ref() {
            let name = if inset > 0.0 {
                "Hide sidebar"
            } else {
                "Show sidebar"
            };
            let name = NSString::from_str(name);
            if sidebar.title() != name {
                sidebar.setTitle(&name);
                describe(sidebar, &name);
            }
        }
        if let Some(field) = self.ivars().field.borrow().as_ref() {
            field.place(self.title_frame());
        }
        self.setNeedsDisplay(true);
    }

    pub fn show(&self, shown: bool) {
        self.ivars().shown.set(shown);
        if super::prefs::reduce_motion() {
            self.ivars().alpha.set(f64::from(u8::from(shown)));
            self.setNeedsDisplay(true);
        } else if !self.ivars().ticking.replace(true) {
            later(self, sel!(tick:), FRAME);
        }
    }

    pub fn set_field(&self, field: Option<Retained<Field>>) {
        if let Some(old) = self.ivars().field.borrow_mut().take() {
            old.removeFromSuperview();
        }
        self.ivars().finding.set(field.is_some());
        if let Some(field) = field {
            field.place(self.title_frame());
            self.addSubview(&field);
            *self.ivars().field.borrow_mut() = Some(field);
        }
        self.setNeedsDisplay(true);
    }

    fn title_frame(&self) -> NSRect {
        let inset = self.ivars().inset.get();
        let width = self.bounds().size.width - inset;
        let margin: f64 = if inset > 0.0 { 96.0 } else { 142.0 };
        let margin = margin.min(width * 0.35);
        rect(inset + margin, 8.0, width - 2.0 * margin, 17.0)
    }

    fn paint(&self) {
        let s = self.ivars();
        let theme = theme(self);
        let bounds = self.bounds();
        color(paper(theme)).set();
        NSRectFill(bounds);
        if s.inset.get() > 0.0 {
            color(hairline(theme)).set();
            NSRectFill(rect(s.inset.get() - 1.0, 0.0, 1.0, bounds.size.height));
        }
        let finding = s.finding.get();
        let saving = s.saving.get();
        let alpha = if finding || saving {
            1.0
        } else {
            s.alpha.get()
        };
        if alpha == 0.0 {
            return;
        }
        let fade = |tint: Rgb| paper(theme).mix(tint, alpha);
        let status = s.status.borrow();
        let status = label(&status, 13.0, Weight::Regular, fade(secondary(theme)));
        let width = status.width();
        status.draw(bounds.size.width - 16.0 - width, 8.0);
        if finding {
            return;
        }
        let edited = if saving {
            " — Saving…"
        } else if s.edited.get() {
            " — Edited"
        } else {
            ""
        };
        let frame = self.title_frame();
        let edited = label(edited, 13.0, Weight::Regular, fade(secondary(theme)));
        let edited_width = edited.width().ceil();
        let room = (frame.size.width - edited_width).max(0.0);
        let name = styled(
            &s.name.borrow(),
            13.0,
            Weight::Medium,
            fade(ink(theme)),
            None,
            NSTextAlignment::Left,
            NSLineBreakMode::ByTruncatingMiddle,
        );
        let name_width = name.width().ceil().min(room);
        let x = frame.origin.x + ((frame.size.width - name_width - edited_width) / 2.0).round();
        name.draw_in(rect(x, 8.0, name_width, 17.0));
        edited.draw(x + name_width, 8.0);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Sheet {
    Blank,
    Torn,
    Folded,
}

pub(super) struct Message {
    pub name: String,
    pub detail: String,
    pub action: String,
    pub sheet: Sheet,
}

pub(super) struct Notice {
    message: Option<Message>,
    link: Retained<Control>,
}

impl Notice {
    pub fn new(view: &NSView, target: &App, message: Option<Message>) -> Self {
        let mtm = view.mtm();
        let link = match &message {
            None => Control::link(
                mtm,
                "Open a document",
                56.0,
                59.0,
                Some(target),
                sel!(openDocument:),
            ),
            Some(message) => Control::link(
                mtm,
                &message.action,
                56.0,
                56.0,
                Some(target),
                sel!(revealDocument:),
            ),
        };
        view.addSubview(&link);
        Self { message, link }
    }

    pub fn paint(&self, width: f64, height: f64, theme: Theme) {
        let Some(message) = &self.message else {
            let x = self.link.frame().origin.x + self.link.frame().size.width - 8.0 + 11.0;
            label("⌘O", 13.0, Weight::Regular, secondary(theme)).draw(x, 59.0);
            return;
        };
        paint_sheet(message.sheet, width, height, theme);
        let room = (width - 112.0).clamp(64.0, 368.0);
        let line = |text: &str, weight, tint, breaks| {
            styled(
                text,
                13.0,
                weight,
                tint,
                Some(20.0),
                NSTextAlignment::Left,
                breaks,
            )
        };
        line(
            &message.name,
            Weight::Semibold,
            ink(theme),
            NSLineBreakMode::ByTruncatingMiddle,
        )
        .draw_in(rect(56.0, 54.0, room, 20.0));
        let detail = line(
            &message.detail,
            Weight::Regular,
            secondary(theme),
            NSLineBreakMode::ByWordWrapping,
        );
        let height = detail.height(room);
        detail.draw_in(rect(56.0, 75.0, room, height));
        let origin = NSPoint::new(48.0, 75.0 + height + 9.0);
        if self.link.frame().origin != origin {
            self.link.setFrameOrigin(origin);
        }
    }
}

const TORN: [(f64, f64); 9] = [
    (0., 404.),
    (45., 396.),
    (98., 380.),
    (151., 372.),
    (225., 369.),
    (305., 381.),
    (363., 366.),
    (426., 346.),
    (480., 338.),
];
const BEHIND: [(f64, f64); 12] = [
    (0., 414.),
    (55., 401.),
    (98., 388.),
    (124., 388.),
    (151., 374.),
    (167., 371.),
    (267., 378.),
    (305., 388.),
    (331., 389.),
    (379., 366.),
    (426., 351.),
    (480., 339.),
];

fn paint_sheet(sheet: Sheet, width: f64, height: f64, theme: Theme) {
    let flap = grey(theme, 0xEB, 0x33);
    let behind = grey(theme, 0xCF, 0x4F);
    let fill = |edge: Vec<(f64, f64)>, bottom: f64, tint: Rgb| {
        let path = NSBezierPath::bezierPath();
        path.moveToPoint(NSPoint::new(0.0, bottom));
        for (x, y) in edge {
            path.lineToPoint(NSPoint::new(x / 480.0 * width, y - STRIP));
        }
        path.lineToPoint(NSPoint::new(width, bottom));
        path.closePath();
        color(tint).set();
        path.fill();
    };
    match sheet {
        Sheet::Blank => {}
        Sheet::Torn => {
            fill(rough(&TORN, 7), height, flap);
            fill(rough(&BEHIND, 40), height, behind);
        }
        Sheet::Folded => {
            fill(vec![(0., 246.), (480., 232.)], 372.0 - STRIP, flap);
            color(behind).set();
            NSRectFill(rect(0.0, 372.0 - STRIP, width, height - 372.0 + STRIP));
        }
    }
}

fn rough(points: &[(f64, f64)], seed: u32) -> Vec<(f64, f64)> {
    let mut state = seed;
    let mut edge = Vec::new();
    for pair in points.windows(2) {
        let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
        let steps = ((x1 - x0) / 5.0).ceil().max(1.0) as u32;
        for step in 0..steps {
            let at = f64::from(step) / f64::from(steps);
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let jitter = f64::from(state >> 16 & 0xFF) / 255.0 * 2.4 - 1.2;
            edge.push((x0 + (x1 - x0) * at, y0 + (y1 - y0) * at + jitter));
        }
    }
    edge.extend(points.last());
    edge
}
