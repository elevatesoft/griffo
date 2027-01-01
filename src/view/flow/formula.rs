use std::{cell::RefCell, collections::HashMap, ptr::null_mut};

use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{
    NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSBezierPath,
    NSColor, NSForegroundColorAttributeName, NSLayoutManager, NSTextAttachment,
    NSTextAttachmentCell, NSTextAttachmentCellProtocol, NSView,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString};

use crate::{
    colors::{Rgb, formula, paper},
    document::{Theme, flow::Math},
    math::{Drawing, Formula, Shape, Step, outline},
};

const PAD: f64 = 1.0;

pub(super) struct FormulaCell {
    pub(super) source: String,
    pub(super) cell: Retained<Cell>,
}

struct State {
    formula: Formula,
    drawing: RefCell<Drawing>,
    size: f64,
    inset: f64,
    source: Retained<NSString>,
}

define_class!(
    #[unsafe(super(NSTextAttachmentCell))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoFormulaCell"]
    #[ivars = State]
    pub(super) struct Cell;

    unsafe impl NSObjectProtocol for Cell {}

    unsafe impl NSTextAttachmentCellProtocol for Cell {
        #[unsafe(method(cellSize))]
        fn cell_size(&self) -> NSSize {
            let drawing = self.ivars().drawing.borrow();
            NSSize::new(
                drawing.width.max(0.0) + 2.0 * PAD,
                above(&drawing) + below(&drawing),
            )
        }

        #[unsafe(method(cellBaselineOffset))]
        fn cell_baseline_offset(&self) -> NSPoint {
            NSPoint::new(0.0, -below(&self.ivars().drawing.borrow()))
        }

        #[unsafe(method(wantsToTrackMouse))]
        fn tracks_mouse(&self, _: MainThreadMarker) -> bool {
            false
        }

        #[unsafe(method(drawWithFrame:inView:))]
        fn draw_cell(&self, frame: NSRect, view: Option<&NSView>, _: MainThreadMarker) {
            self.draw_formula(frame, view, None);
        }

        #[unsafe(method(drawWithFrame:inView:characterIndex:))]
        fn draw_at(&self, frame: NSRect, view: Option<&NSView>, _: usize, _: MainThreadMarker) {
            self.draw_formula(frame, view, None);
        }

        #[unsafe(method(drawWithFrame:inView:characterIndex:layoutManager:))]
        fn draw_at_match(
            &self,
            frame: NSRect,
            view: Option<&NSView>,
            index: usize,
            manager: &NSLayoutManager,
            _: MainThreadMarker,
        ) {
            let foreground = unsafe {
                manager.temporaryAttribute_atCharacterIndex_effectiveRange(
                    NSForegroundColorAttributeName, index, null_mut())
            }.and_then(|color| color.downcast::<NSColor>().ok());
            self.draw_formula(frame, view, foreground.as_deref());
        }
    }

    impl Cell {
        #[unsafe(method_id(accessibilityLabel))]
        fn accessibility_label(&self) -> Retained<NSString> {
            self.ivars().source.clone()
        }
    }
);

impl FormulaCell {
    pub(super) fn new(
        mtm: MainThreadMarker,
        math: Math,
        drawing: Drawing,
        inset: f64,
    ) -> (Self, Retained<NSTextAttachment>) {
        let cell: Retained<Cell> = unsafe {
            msg_send![
                super(mtm.alloc::<Cell>().set_ivars(State {
                    formula: math.formula,
                    drawing: RefCell::new(drawing),
                    size: size(math.display),
                    inset,
                    source: NSString::from_str(&math.source),
                })),
                init
            ]
        };
        let attachment = NSTextAttachment::new();
        attachment.setAttachmentCell(Some(ProtocolObject::from_ref(&*cell)));
        (
            Self {
                source: math.source,
                cell,
            },
            attachment,
        )
    }
}

impl Cell {
    pub(super) fn resize(&self, width: f64) {
        let state = self.ivars();
        if let Some(drawing) = state
            .formula
            .draw(state.size, usable(width - state.inset.min(width * 0.9)))
        {
            *state.drawing.borrow_mut() = drawing;
        }
    }

    fn draw_formula(&self, frame: NSRect, view: Option<&NSView>, highlight: Option<&NSColor>) {
        let dark = view.is_some_and(|view| {
            view.effectiveAppearance()
                .bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[
                    unsafe { NSAppearanceNameAqua },
                    unsafe { NSAppearanceNameDarkAqua },
                ]))
                .is_some_and(|name| &*name == unsafe { NSAppearanceNameDarkAqua })
        });
        let theme = if dark { Theme::Dark } else { Theme::Light };
        let drawing = self.ivars().drawing.borrow();
        let flipped = view.is_some_and(NSView::isFlipped);
        let baseline = if flipped {
            frame.origin.y + above(&drawing)
        } else {
            frame.origin.y + below(&drawing)
        };
        let point = |x, y| {
            NSPoint::new(
                frame.origin.x + PAD + x,
                baseline + if flipped { y } else { -y },
            )
        };
        let rect = |x, y, width, height| {
            let start = point(x, if flipped { y } else { y + height });
            NSRect::new(start, NSSize::new(width, height))
        };
        let mut backgrounds = Vec::new();
        let mut colors = HashMap::new();
        for &(shape, requested) in &drawing.shapes {
            let sample = match shape {
                Shape::Glyph { x, y, size, .. } => (x + 0.2 * size, y - 0.25 * size),
                Shape::Rule {
                    x,
                    y,
                    width,
                    height,
                } => (x + width / 2.0, y + height / 2.0),
                Shape::Line { from, to } => ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0),
                Shape::Fill {
                    x,
                    y,
                    width,
                    height,
                } => {
                    if highlight.is_none()
                        && let Some(value) = requested
                    {
                        let [_, r, g, b] = value.to_be_bytes();
                        let shade = Rgb(r, g, b);
                        backgrounds.push((x, y, x + width, y + height, shade));
                        super::color(shade).setFill();
                        NSBezierPath::fillRect(rect(x, y, width, height));
                    }
                    continue;
                }
            };
            if let Some(color) = highlight {
                color.set();
            } else {
                let (x, y) = sample;
                let background = backgrounds
                    .iter()
                    .rev()
                    .find(|&&(l, t, r, b, _)| x > l && x < r && y > t && y < b)
                    .map_or_else(|| paper(theme), |&(_, _, _, _, color)| color);
                colors
                    .entry((requested, background.0, background.1, background.2))
                    .or_insert_with(|| super::color(formula(requested, background, theme)))
                    .set();
            }
            match shape {
                Shape::Glyph { glyph, x, y, size } => {
                    let scale = size / 1000.0;
                    let path = NSBezierPath::bezierPath();
                    let place = |a, b| point(x + a * scale, y - b * scale);
                    outline(glyph, |step| match step {
                        Step::Move(a, b) => path.moveToPoint(place(a, b)),
                        Step::Line(a, b) => path.lineToPoint(place(a, b)),
                        Step::Curve([a, b, c, d, e, f]) => {
                            path.curveToPoint_controlPoint1_controlPoint2(
                                place(e, f),
                                place(a, b),
                                place(c, d),
                            );
                        }
                    });
                    path.fill();
                }
                Shape::Rule {
                    x,
                    y,
                    width,
                    height,
                } => {
                    NSBezierPath::fillRect(rect(x, y, width, height));
                }
                Shape::Line { from, to } => {
                    let path = NSBezierPath::bezierPath();
                    path.moveToPoint(point(from.0, from.1));
                    path.lineToPoint(point(to.0, to.1));
                    path.setLineWidth(1.0);
                    path.stroke();
                }
                Shape::Fill { .. } => {}
            }
        }
    }
}

fn above(drawing: &Drawing) -> f64 {
    drawing.ascent.max(0.0).ceil() + PAD
}

fn below(drawing: &Drawing) -> f64 {
    drawing.descent.max(0.0).ceil() + PAD
}

pub(super) fn size(display: bool) -> f64 {
    if display { 22.0 } else { 18.0 }
}

pub(super) fn usable(width: f64) -> f64 {
    (width - 2.0 * PAD).max(1.0)
}
