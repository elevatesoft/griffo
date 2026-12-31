const PULL: f64 = 24.0;

pub(crate) fn toward(at: f64, goal: f64, step: f64) -> f64 {
    at + (goal - at).clamp(-step, step)
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Spring {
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
