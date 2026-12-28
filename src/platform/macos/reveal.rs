use std::ffi::c_void;

use objc2::{
    Encoding, MainThreadMarker, MainThreadOnly, RefEncode, class, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, MessageReceiver},
    sel,
};
use objc2_app_kit::{NSBezierPath, NSBitmapImageRep, NSView, NSWindingRule};
use objc2_foundation::{NSNumber, NSPoint, NSString, ns_string};

use super::{layout::rect, prefs};

const REVEAL: f64 = 0.6;
const FADE: f64 = 0.35;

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

    pub fn open(&self, centre: NSPoint) -> f64 {
        let Some(layer): Option<Retained<AnyObject>> = (unsafe { msg_send![self, layer] }) else {
            return 0.0;
        };
        if prefs::reduce_motion() {
            let zero = NSNumber::new_f64(0.0);
            unsafe {
                let fade = animation(ns_string!("opacity"), FADE, [0.42, 0.0, 0.58, 1.0]);
                let _: () = msg_send![&*fade, setFromValue: &*NSNumber::new_f64(1.0)];
                let _: () = msg_send![&*fade, setToValue: &*zero];
                let _: () = msg_send![&*layer, setOpacity: 0.0_f32];
                let _: () = msg_send![&*layer, addAnimation: &*fade, forKey: ns_string!("fade")];
            }
            return FADE;
        }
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
        let (start, end) = (hole(0.5), hole(radius));
        unsafe {
            let start: *mut CGPath = msg_send![&*start, CGPath];
            let end: *mut CGPath = msg_send![&*end, CGPath];
            let mask: Retained<AnyObject> = msg_send![class!(CAShapeLayer), layer];
            let _: () = msg_send![&*mask, setFrame: self.bounds()];
            let _: () = msg_send![&*mask, setFillRule: ns_string!("even-odd")];
            let _: () = msg_send![&*mask, setPath: end];
            let _: () = msg_send![&*layer, setMask: &*mask];
            let grow = animation(ns_string!("path"), REVEAL, [0.76, 0.0, 0.24, 1.0]);
            let _: () = msg_send![&*grow, setFromValue: start.cast::<AnyObject>()];
            let _: () = msg_send![&*grow, setToValue: end.cast::<AnyObject>()];
            let _: () = msg_send![&*mask, addAnimation: &*grow, forKey: ns_string!("reveal")];
        }
        REVEAL
    }
}

unsafe fn animation(key: &NSString, seconds: f64, curve: [f32; 4]) -> Retained<AnyObject> {
    unsafe {
        let animation: Retained<AnyObject> =
            msg_send![class!(CABasicAnimation), animationWithKeyPath: key];
        let [a, b, c, d] = curve;
        let timing: *mut AnyObject = class!(CAMediaTimingFunction)
            .send_message(sel!(functionWithControlPoints::::), (a, b, c, d));
        let _: () = msg_send![&*animation, setTimingFunction: timing];
        let _: () = msg_send![&*animation, setDuration: seconds];
        animation
    }
}
