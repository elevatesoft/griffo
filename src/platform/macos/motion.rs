use std::cell::RefCell;

use objc2::{MainThreadMarker, Message, msg_send, rc::Retained, runtime::AnyObject, sel};
use objc2_app_kit::NSScreen;
use objc2_foundation::{NSObject, NSRunLoop, NSRunLoopCommonModes};

use super::{
    control::{cancel_later, later},
    prefs,
};

pub(super) use crate::reader::motion::{Spring, toward};
const LONGEST: f64 = 0.025;
const STALLED: f64 = 0.25;

thread_local! {
    static CLOCK: RefCell<Clock> = RefCell::default();
}

#[derive(Default)]
struct Clock {
    link: Option<Retained<AnyObject>>,
    last: Option<f64>,
    seen: Option<f64>,
    moving: Vec<Retained<NSObject>>,
}

pub(super) fn start(object: &NSObject) {
    if prefs::reduce_motion() || !join(object) {
        advance(object, f64::INFINITY);
    }
}

pub(super) fn settle() {
    step_all(f64::INFINITY);
}

pub(super) fn check() {
    let stalled = CLOCK.with_borrow_mut(|clock| {
        let stalled = clock.seen == clock.last;
        clock.seen = clock.last;
        clock.link.is_some().then_some(stalled)
    });
    match stalled {
        Some(true) => settle(),
        Some(false) => super::with_app(watch),
        None => {}
    }
}

fn watch(app: &super::App) {
    cancel_later(app, sel!(checkMotion:));
    later(app, sel!(checkMotion:), STALLED);
}

pub(super) fn frame(link: &AnyObject) {
    let now: f64 = unsafe { msg_send![link, targetTimestamp] };
    let last = CLOCK.with_borrow_mut(|clock| clock.last.replace(now));
    let seconds = if prefs::reduce_motion() {
        f64::INFINITY
    } else if let Some(last) = last {
        (now - last).clamp(0.0, LONGEST)
    } else {
        let shown: f64 = unsafe { msg_send![link, timestamp] };
        (now - shown).clamp(0.0, LONGEST)
    };
    step_all(seconds);
}

fn join(object: &NSObject) -> bool {
    CLOCK.with_borrow_mut(|clock| {
        if clock.link.is_none() {
            clock.link = link();
            clock.last = None;
            clock.seen = None;
        }
        let running = clock.link.is_some();
        if running && !clock.moving.iter().any(|moving| **moving == *object) {
            clock.moving.push(object.retain());
        }
        running
    })
}

fn step_all(seconds: f64) {
    let moving = CLOCK.with_borrow_mut(|clock| std::mem::take(&mut clock.moving));
    for object in moving {
        if advance(&object, seconds) {
            join(&object);
        }
    }
    CLOCK.with_borrow_mut(|clock| {
        if clock.moving.is_empty()
            && let Some(link) = clock.link.take()
        {
            let _: () = unsafe { msg_send![&*link, invalidate] };
        }
    });
}

fn advance(object: &NSObject, seconds: f64) -> bool {
    unsafe { msg_send![object, advanceMotion: seconds] }
}

fn link() -> Option<Retained<AnyObject>> {
    let screen = NSScreen::mainScreen(MainThreadMarker::new()?)?;
    let mut made = None;
    super::with_app(|app| unsafe {
        let link: Option<Retained<AnyObject>> =
            msg_send![&*screen, displayLinkWithTarget: app, selector: sel!(motionFrame:)];
        if let Some(link) = &link {
            let main = NSRunLoop::mainRunLoop();
            let _: () = msg_send![&**link, addToRunLoop: &*main, forMode: NSRunLoopCommonModes];
        }
        watch(app);
        made = link;
    });
    made
}
