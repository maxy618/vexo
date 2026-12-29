#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring {
    pub pos: f32,
    pub vel: f32,
    pub target: f32,
    pub stiffness: f32,
    pub damping: f32,
}

impl Spring {
    pub const fn new(initial: f32, stiffness: f32, damping: f32) -> Self {
        Self {
            pos: initial,
            vel: 0.0,
            target: initial,
            stiffness,
            damping,
        }
    }

    pub fn impulse(&mut self, dv: f32) {
        self.vel += dv;
    }

    pub fn step(&mut self, dt: f32) {
        let clamped = dt.clamp(0.0, 0.05);
        if clamped <= 0.0 {
            return;
        }
        let steps = ((clamped / 0.00833).ceil() as usize).clamp(1, 8);
        let h = clamped / steps as f32;
        for _ in 0..steps {
            let force = (self.target - self.pos) * self.stiffness;
            self.vel += (force - self.vel * self.damping) * h;
            self.pos += self.vel * h;
            if self.pos.abs() > 80.0 {
                self.pos = self.pos.clamp(-80.0, 80.0);
                self.vel = 0.0;
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Rng {
    state: u64,
}

impl Rng {
    pub const fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                seed
            },
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)
    }

    pub fn range(&mut self, min: f32, max: f32) -> f32 {
        min + self.next_f32() * (max - min)
    }

    pub fn bool_with(&mut self, prob: f32) -> bool {
        self.next_f32() < prob
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_converges_and_handles_impulse_without_exploding() {
        let mut s = Spring::new(0.0, 180.0, 18.0);
        s.target = 10.0;
        s.impulse(-25.0);
        for _ in 0..120 {
            s.step(0.033);
            assert!(s.pos.is_finite() && s.pos.abs() < 50.0);
        }
        assert!((s.pos - 10.0).abs() < 0.2);
    }

    #[test]
    fn rng_is_deterministic_and_in_range() {
        let mut a = Rng::new(42);
        let mut b = Rng::new(42);
        for _ in 0..20 {
            let va = a.range(-2.0, 2.0);
            let vb = b.range(-2.0, 2.0);
            assert_eq!(va, vb);
            assert!((-2.0..=2.0).contains(&va));
        }
    }
}
