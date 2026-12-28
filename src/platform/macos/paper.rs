use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class, rc::Retained, sel};
use objc2_app_kit::{
    NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSAutoresizingMaskOptions, NSButton, NSColor, NSFont, NSFontWeightSemibold,
    NSForegroundColorAttributeName, NSRectFill, NSTextField, NSUnderlineStyleAttributeName, NSView,
};
use objc2_foundation::{
    NSArray, NSMutableAttributedString, NSNumber, NSRange, NSRect, NSString, ns_string,
};

use crate::document::Theme;

use super::{App, layout::rect};

pub(super) const STRIP: f64 = 32.0;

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

pub(super) fn gray(theme: Theme, light: u8, dark: u8) -> Retained<NSColor> {
    let value = match theme {
        Theme::Light => light,
        Theme::Dark => dark,
    };
    NSColor::colorWithSRGBRed_green_blue_alpha(
        f64::from(value) / 255.0,
        f64::from(value) / 255.0,
        f64::from(value) / 255.0,
        1.0,
    )
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoTitleStrip"]
    #[ivars = ()]
    pub(super) struct TitleStrip;

    impl TitleStrip {
        #[unsafe(method(isOpaque))]
        fn opaque(&self) -> bool { true }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn can_move_window(&self) -> bool { true }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _: NSRect) {
            gray(theme(self), 0xFF, 0x1A).set();
            NSRectFill(self.bounds());
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { objc2::msg_send![super(self), viewDidChangeEffectiveAppearance] }
            self.setNeedsDisplay(true);
        }
    }
);

impl TitleStrip {
    pub fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        unsafe { objc2::msg_send![super(mtm.alloc::<Self>().set_ivars(())), initWithFrame: frame] }
    }
}

pub(super) struct Notice {
    title: Option<Retained<NSTextField>>,
    detail: Retained<NSTextField>,
    button: Retained<NSButton>,
    action: Retained<NSString>,
}

impl Notice {
    pub fn new(view: &NSView, target: &App, error: Option<(&str, &str, bool)>) -> Self {
        let mtm = view.mtm();
        let label = |text: &str, x: f64, y: f64, strong: bool| {
            let label = NSTextField::labelWithString(&NSString::from_str(text), mtm);
            let font = if strong {
                NSFont::systemFontOfSize_weight(13.0, unsafe { NSFontWeightSemibold })
            } else {
                NSFont::systemFontOfSize(13.0)
            };
            label.setFont(Some(&font));
            label.setFrame(rect(
                x,
                y,
                (view.bounds().size.width - x - 44.0).max(64.0),
                20.0,
            ));
            label.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
            view.addSubview(&label);
            label
        };
        let (title, detail, action, selector, y) = if let Some((name, message, keynote)) = error {
            (
                Some(label(name, 54.0, 56.0, true)),
                label(message, 54.0, 76.0, false),
                if keynote {
                    ns_string!("Open in Keynote")
                } else {
                    ns_string!("Show in Finder")
                },
                sel!(revealDocument:),
                108.0,
            )
        } else {
            (
                None,
                label("⌘O", 171.0, 56.0, false),
                ns_string!("Open a document"),
                sel!(openDocument:),
                56.0,
            )
        };
        let button = unsafe {
            NSButton::buttonWithTitle_target_action(action, Some(target), Some(selector), mtm)
        };
        button.setBordered(false);
        button.setFont(Some(&NSFont::systemFontOfSize(13.0)));
        button.sizeToFit();
        button.setFrame(rect(56.0, y, button.frame().size.width, 20.0));
        view.addSubview(&button);
        Self {
            title,
            detail,
            button,
            action: action.into(),
        }
    }

    pub fn tint(&self, theme: Theme) {
        let ink = gray(theme, 0x00, 0xE6);
        if let Some(title) = &self.title {
            title.setTextColor(Some(&ink));
        }
        self.detail.setTextColor(Some(&gray(theme, 0x6B, 0x9A)));
        let title = NSMutableAttributedString::initWithString(
            NSMutableAttributedString::alloc(),
            &self.action,
        );
        let range = NSRange::new(0, self.action.length());
        unsafe {
            title.addAttribute_value_range(
                NSUnderlineStyleAttributeName,
                &NSNumber::new_i32(1),
                range,
            );
            title.addAttribute_value_range(NSForegroundColorAttributeName, &ink, range);
        }
        self.button.setAttributedTitle(&title);
    }
}
