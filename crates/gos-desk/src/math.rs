use core::ops::{Add, AddAssign, Mul, Sub};

/// `libm`'s square root is far slower than the instruction every x86_64 has.
#[inline(always)]
pub fn sqrt(x: f32) -> f32 {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: SSE is part of x86_64.
    unsafe {
        use core::arch::x86_64::{_mm_cvtss_f32, _mm_set_ss, _mm_sqrt_ss};
        _mm_cvtss_f32(_mm_sqrt_ss(_mm_set_ss(x)))
    }
    #[cfg(not(target_arch = "x86_64"))]
    libm::sqrtf(x)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct V3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

pub const fn v3(x: f32, y: f32, z: f32) -> V3 {
    V3 { x, y, z }
}

impl V3 {
    pub fn dot(self, o: V3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    pub fn len(self) -> f32 {
        sqrt(self.dot(self))
    }

    /// Rotate about a coordinate axis (0 = x, 1 = y, 2 = z).
    pub fn turned(self, axis: usize, angle: f32) -> V3 {
        let (s, c) = (libm::sinf(angle), libm::cosf(angle));
        match axis {
            0 => v3(self.x, self.y * c - self.z * s, self.y * s + self.z * c),
            1 => v3(self.x * c + self.z * s, self.y, self.z * c - self.x * s),
            _ => v3(self.x * c - self.y * s, self.x * s + self.y * c, self.z),
        }
    }
}

pub const AXES: [V3; 3] = [v3(1.0, 0.0, 0.0), v3(0.0, 1.0, 0.0), v3(0.0, 0.0, 1.0)];

impl Add for V3 {
    type Output = V3;
    fn add(self, o: V3) -> V3 {
        v3(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl AddAssign for V3 {
    fn add_assign(&mut self, o: V3) {
        *self = *self + o;
    }
}

impl Sub for V3 {
    type Output = V3;
    fn sub(self, o: V3) -> V3 {
        v3(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

impl Mul<f32> for V3 {
    type Output = V3;
    fn mul(self, k: f32) -> V3 {
        v3(self.x * k, self.y * k, self.z * k)
    }
}

/// Distance from a point to a line segment, in pixels.
pub fn distance_to(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (ex, ey) = (b.0 - a.0, b.1 - a.1);
    let t = (((p.0 - a.0) * ex + (p.1 - a.1) * ey) / (ex * ex + ey * ey).max(1e-3)).clamp(0.0, 1.0);
    let (dx, dy) = (a.0 + ex * t - p.0, a.1 + ey * t - p.1);
    sqrt(dx * dx + dy * dy)
}
