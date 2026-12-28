use std::cell::RefCell;

use objc2::{MainThreadMarker, Message, class, msg_send, rc::Retained, runtime::AnyObject, sel};
use objc2_app_kit::NSScreen;
use objc2_foundation::{NSObject, ns_string};

use super::{
    control::{cancel_later, later},
    prefs,
};

const PULL: f64 = 24.0;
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
            let main: Retained<AnyObject> = msg_send![class!(NSRunLoop), mainRunLoop];
            let _: () = msg_send![&**link, addToRunLoop: &*main, forMode: ns_string!("kCFRunLoopCommonModes")];
        }
        watch(app);
        made = link;
    });
    made
}

pub(super) fn toward(at: f64, goal: f64, step: f64) -> f64 {
    at + (goal - at).clamp(-step, step)
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Spring {
    pub at: f64,
    pub goal: f64,
    speed: f64,
}

impl Spring {
    pub fn resting(at: f64) -> Self {
        Self {
            at,
            goal: at,
            speed: 0.0,
        }
    }

    pub fn moving(&self) -> bool {
        self.at != self.goal
    }

    pub fn advance(&mut self, seconds: f64) -> bool {
        let offset = self.at - self.goal;
        let push = self.speed + PULL * offset;
        let decay = (-PULL * seconds).exp();
        let next = (offset + push * seconds) * decay;
        let speed = (self.speed - PULL * push * seconds) * decay;
        if !seconds.is_finite() || (next.abs() < 0.25 && speed.abs() < 10.0) {
            *self = Self::resting(self.goal);
        } else {
            self.at = self.goal + next;
            self.speed = speed;
        }
        self.moving()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(spring: &mut Spring, rate: f64) -> f64 {
        let mut frames = 0.0;
        while spring.advance(1.0 / rate) {
            frames += 1.0;
            assert!(frames < rate, "still moving after a second");
        }
        frames / rate
    }

    #[test]
    fn a_reduced_step_arrives_at_once() {
        let mut spring = Spring {
            goal: 240.0,
            ..Spring::default()
        };
        assert!(!spring.advance(f64::INFINITY));
        assert_eq!(spring.at, 240.0);
        assert_eq!(toward(0.0, 1.0, f64::INFINITY), 1.0);
    }

    #[test]
    fn the_same_time_passes_at_any_refresh_rate() {
        let mut slow = Spring {
            goal: 240.0,
            ..Spring::default()
        };
        let mut fast = slow;
        for _ in 0..6 {
            slow.advance(1.0 / 60.0);
        }
        for _ in 0..12 {
            fast.advance(1.0 / 120.0);
        }
        assert!((slow.at - fast.at).abs() < 0.001);
        assert!(run(&mut slow, 60.0) < 0.4);
    }

    #[test]
    fn turning_back_keeps_going_from_the_same_place_and_speed() {
        let mut spring = Spring {
            goal: 240.0,
            ..Spring::default()
        };
        for _ in 0..6 {
            spring.advance(1.0 / 60.0);
        }
        let (at, speed) = (spring.at, spring.speed);
        spring.goal = 0.0;
        spring.advance(0.0001);
        assert!((spring.at - at).abs() < 0.2);
        assert!((spring.speed - speed).abs() < speed * 0.1);
        run(&mut spring, 60.0);
        assert_eq!(spring.at, 0.0);
    }
}
