//! Movement: springs and the like.

/// Something that swings to where it's sent.
#[derive(Debug, Clone, Copy)]
pub struct Spring {
    pub at: f32,
    pub speed: f32,
    pub to: f32,
    /// Swings per second.
    pub pace: f32,
    /// 1 stops without going past; less swings.
    pub damping: f32,
}

impl Spring {
    pub const fn new(at: f32, pace: f32, damping: f32) -> Spring {
        Spring {
            at,
            speed: 0.0,
            to: at,
            pace,
            damping,
        }
    }

    pub fn jump(&mut self, to: f32) {
        (self.at, self.to, self.speed) = (to, to, 0.0);
    }

    pub fn step(&mut self, dt: f32) {
        // Small steps, so a late frame can't throw it off.
        let n = (dt * 240.0).ceil().max(1.0);
        let h = dt / n;
        let w = self.pace * std::f32::consts::TAU;
        for _ in 0..n as usize {
            let pull = (self.to - self.at) * w * w - self.speed * 2.0 * self.damping * w;
            self.speed += pull * h;
            self.at += self.speed * h;
        }
    }

    pub fn is_still(&self) -> bool {
        (self.at - self.to).abs() < 0.002 && self.speed.abs() < 0.002
    }
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// 0 before `from`, 1 after `to`, smooth in between.
pub fn ease(t: f32, from: f32, to: f32) -> f32 {
    let x = ((t - from) / (to - from)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Pixels as [`super::gfx::Gpu::picture`] takes them.
#[derive(Clone, PartialEq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl std::fmt::Debug for Pixels {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}×{} pixels", self.width, self.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn springs_arrive() {
        let mut s = Spring::new(0.0, 3.0, 0.5);
        s.to = 100.0;
        let mut most = 0.0f32;
        for _ in 0..300 {
            s.step(1.0 / 60.0);
            most = most.max(s.at);
        }
        assert!(s.is_still(), "{s:?}");
        assert!(most > 105.0, "it swings past");
        // One frame that took two seconds.
        let mut s = Spring::new(0.0, 5.0, 0.4);
        s.to = 1.0;
        s.step(2.0);
        assert!((s.at - 1.0).abs() < 0.1);
    }
}
