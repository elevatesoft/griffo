use std::ffi::c_void;

use objc2::{
    Encoding, MainThreadMarker, MainThreadOnly, RefEncode, class, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, MessageReceiver},
    sel,
};
use objc2_app_kit::{NSBezierPath, NSBitmapImageRep, NSView, NSWindingRule};
use objc2_foundation::{NSPoint, ns_string};

use super::layout::rect;

pub(super) const REVEAL: f64 = 0.6;

#[repr(C)]
struct CGPath(c_void);
unsafe impl RefEncode for CGPath {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGPath", &[]));
}

#[repr(C)]
struct CGImage(c_void);
unsafe impl RefEncode for CGImage {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoOutgoingTheme"]
    #[ivars = ()]
    pub(super) struct Outgoing;

    impl Outgoing {
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, _: NSPoint) -> Option<Retained<NSView>> { None }

        #[unsafe(method(isAccessibilityElement))]
        fn accessible(&self) -> bool { false }
    }
);

impl Outgoing {
    pub fn cover(mtm: MainThreadMarker, root: &NSView) -> Option<Retained<Self>> {
        let bounds = root.bounds();
        let picture: Retained<NSBitmapImageRep> =
            root.bitmapImageRepForCachingDisplayInRect(bounds)?;
        let picture = root
            .window()
            .and_then(|window| window.colorSpace())
            .and_then(|space| picture.bitmapImageRepByRetaggingWithColorSpace(&space))
            .unwrap_or(picture);
        root.cacheDisplayInRect_toBitmapImageRep(bounds, &picture);
        let view: Retained<Self> =
            unsafe { msg_send![super(mtm.alloc::<Self>().set_ivars(())), initWithFrame: bounds] };
        view.setWantsLayer(true);
        unsafe {
            let image: *mut CGImage = msg_send![&*picture, CGImage];
            let layer: Option<Retained<AnyObject>> = msg_send![&*view, layer];
            let layer = layer.filter(|_| !image.is_null())?;
            let _: () = msg_send![&*layer, setContents: image.cast::<AnyObject>()];
        }
        root.addSubview(&view);
        Some(view)
    }

    pub fn run(&self, centre: NSPoint, opening: bool, elapsed: f64) {
        let Some(layer): Option<Retained<AnyObject>> = (unsafe { msg_send![self, layer] }) else {
            return;
        };
        let size = self.bounds().size;
        let centre = NSPoint::new(centre.x, size.height - centre.y);
        let radius = centre
            .x
            .max(size.width - centre.x)
            .hypot(centre.y.max(size.height - centre.y))
            + 2.0;
        let hole = |radius: f64| {
            let path = NSBezierPath::bezierPathWithRect(rect(
                -radius - size.width,
                -radius - size.height,
                (radius + size.width) * 3.0,
                (radius + size.height) * 3.0,
            ));
            path.appendBezierPathWithOvalInRect(rect(
                centre.x - radius,
                centre.y - radius,
                radius * 2.0,
                radius * 2.0,
            ));
            path.setWindingRule(NSWindingRule::EvenOdd);
            path
        };
        let (small, large) = (hole(0.5), hole(radius));
        let (start, end) = if opening {
            (small, large)
        } else {
            (large, small)
        };
        unsafe {
            let start: *mut CGPath = msg_send![&*start, CGPath];
            let end: *mut CGPath = msg_send![&*end, CGPath];
            let mask: Retained<AnyObject> = msg_send![class!(CAShapeLayer), layer];
            let _: () = msg_send![&*mask, setFrame: self.bounds()];
            let scale = self
                .window()
                .map_or(1.0, |window| window.backingScaleFactor());
            let _: () = msg_send![&*mask, setContentsScale: scale];
            let _: () = msg_send![&*mask, setFillRule: ns_string!("even-odd")];
            let _: () = msg_send![&*mask, setPath: end];
            let _: () = msg_send![&*layer, setMask: &*mask];
            let grow: Retained<AnyObject> =
                msg_send![class!(CABasicAnimation), animationWithKeyPath: ns_string!("path")];
            let timing: *mut AnyObject = class!(CAMediaTimingFunction).send_message(
                sel!(functionWithControlPoints::::),
                (0.76_f32, 0.0_f32, 0.24_f32, 1.0_f32),
            );
            let process: Retained<AnyObject> = msg_send![class!(NSProcessInfo), processInfo];
            let now: f64 = msg_send![&*process, systemUptime];
            let _: () = msg_send![&*grow, setTimingFunction: timing];
            let _: () = msg_send![&*grow, setDuration: REVEAL];
            let _: () = msg_send![&*grow, setBeginTime: now - elapsed];
            let _: () = msg_send![&*grow, setFromValue: start.cast::<AnyObject>()];
            let _: () = msg_send![&*grow, setToValue: end.cast::<AnyObject>()];
            let _: () = msg_send![&*mask, addAnimation: &*grow, forKey: ns_string!("reveal")];
        }
    }
}
