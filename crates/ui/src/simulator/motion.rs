//! How the device comes to lie the way it is wanted: every turn goes through a
//! spring without bounce.

use std::f32::consts::{FRAC_PI_2, TAU};

use super::body::Pose;

/// How a device in 3D is first seen, in radians.
const REST: Pose = Pose { yaw: -0.38, pitch: 0.1, roll: 0.0 };
/// It may be tipped this far; around the vertical it turns freely.
const MOST_PITCH: f32 = 1.2;
/// A drag's pixel turns it this much.
const PER_PIXEL: f32 = 0.0065;

pub struct Motion {
    pub flat: bool,
    now: Pose,
    goal: Pose,
    speed: Pose,
    /// Under the pointer it follows more closely.
    dragged: bool,
    moving: bool,
}

/// The same angle as `angle`, whole turns away, nearest to `to`.
fn nearest(angle: f32, to: f32) -> f32 {
    angle + ((to - angle) / TAU).round() * TAU
}

impl Motion {
    /// It starts from the front, and turns to where it is seen from.
    pub fn new(flat: bool) -> Motion {
        let mut motion = Motion {
            flat,
            now: Pose::default(),
            goal: Pose::default(),
            speed: Pose::default(),
            dragged: false,
            moving: false,
        };
        motion.settle();
        motion
    }

    pub fn pose(&self) -> Pose {
        self.now
    }

    /// Back to how this view is first seen.
    pub fn settle(&mut self) {
        let rest = if self.flat { Pose::default() } else { REST };
        self.goal = Pose { yaw: nearest(rest.yaw, self.now.yaw), pitch: rest.pitch, roll: self.goal.roll };
    }

    /// Whether it is, or is about to be, as [`Motion::settle`] leaves it.
    pub fn settled(&self) -> bool {
        let rest = if self.flat { Pose::default() } else { REST };
        (self.goal.yaw - nearest(rest.yaw, self.goal.yaw)).abs() < 0.01 && (self.goal.pitch - rest.pitch).abs() < 0.01
    }

    /// To lie this many quarters counterclockwise, the short way round.
    pub fn roll_to(&mut self, quarters: u8) {
        self.goal.roll = nearest(f32::from(quarters) * FRAC_PI_2, self.goal.roll);
    }

    /// Without the way there.
    pub fn jump(&mut self) {
        self.now = self.goal;
        self.speed = Pose::default();
    }

    pub fn drag(&mut self, (x, y): (f32, f32)) {
        self.dragged = true;
        self.goal.yaw += x * PER_PIXEL;
        self.goal.pitch = (self.goal.pitch + y * PER_PIXEL).clamp(-MOST_PITCH, MOST_PITCH);
    }

    /// The drag's end: it turns on a little.
    pub fn let_go(&mut self) {
        self.dragged = false;
        self.goal.yaw += self.speed.yaw * 0.12;
        self.goal.pitch = (self.goal.pitch + self.speed.pitch * 0.12).clamp(-MOST_PITCH, MOST_PITCH);
    }

    /// Goes on for `time` seconds, or begins; whether it is still under way.
    pub fn step(&mut self, time: f32) -> bool {
        const STEP: f32 = 1.0 / 240.0;
        let pull = if self.dragged { 42.0 } else { 13.0 };
        // At rest no time passed: nothing was drawn.
        let mut left = time.clamp(0.0, if self.moving { 1.0 } else { 1.0 / 60.0 });
        while left > 0.0 {
            let step = left.min(STEP);
            left -= step;
            for (now, goal, speed) in [
                (&mut self.now.yaw, self.goal.yaw, &mut self.speed.yaw),
                (&mut self.now.pitch, self.goal.pitch, &mut self.speed.pitch),
                (&mut self.now.roll, self.goal.roll, &mut self.speed.roll),
            ] {
                *speed += (pull * pull * (goal - *now) - 2.0 * pull * *speed) * step;
                *now += *speed * step;
            }
        }
        let still = |now: f32, goal: f32, speed: f32| (goal - now).abs() < 5e-4 && speed.abs() < 5e-3;
        let moving = !(still(self.now.yaw, self.goal.yaw, self.speed.yaw)
            && still(self.now.pitch, self.goal.pitch, self.speed.pitch)
            && still(self.now.roll, self.goal.roll, self.speed.roll));
        if !moving {
            self.jump();
        }
        self.moving = moving;
        moving
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rest(motion: &mut Motion) -> u32 {
        (0..600).find(|_| !motion.step(1.0 / 60.0)).expect("it comes to rest")
    }

    #[test]
    fn it_settles_and_goes_the_short_way_round() {
        let mut motion = Motion::new(false);
        assert!(rest(&mut motion) < 90);
        assert_eq!(motion.pose(), REST);
        // From lying on the right to upside down is one quarter, not three.
        motion.roll_to(3);
        rest(&mut motion);
        assert!((motion.pose().roll + FRAC_PI_2).abs() < 1e-3);
        // Turned more than once around, the flat view is the nearest front.
        motion.drag((900.0, 9000.0));
        assert!(!motion.settled());
        rest(&mut motion);
        assert_eq!(motion.pose().pitch, MOST_PITCH);
        motion.let_go();
        motion.flat = true;
        motion.settle();
        rest(&mut motion);
        assert!(motion.settled() && (motion.pose().yaw - TAU).abs() < 1e-3, "{:?}", motion.pose());
    }
}
