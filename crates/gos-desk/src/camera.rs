//! The scene camera: orbits a pivot, and flies like Unity's scene view.

use crate::canvas::Rect;
use crate::math::{v3, V3};

const FOCAL: f32 = 724.0;
pub const NEAR: f32 = 0.2;
const HOME_DISTANCE: f32 = 13.0;
const HOME_PITCH: f32 = 0.35;
const MAX_PITCH: f32 = 1.55;

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub pivot: V3,
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    /// World units per second while flying.
    pub speed: f32,
    velocity: V3,
}

/// Camera axes for one frame, so that projecting a point needs no trigonometry.
#[derive(Clone, Copy, Debug)]
pub struct View {
    eye: V3,
    pub right: V3,
    pub up: V3,
    /// Towards the viewer.
    pub back: V3,
    centre: (f32, f32),
}

#[derive(Clone, Copy, Debug)]
pub struct Projected {
    pub x: f32,
    pub y: f32,
    /// Distance from the eye along the view direction.
    pub depth: f32,
}

impl Projected {
    pub fn visible(self) -> bool {
        self.depth > NEAR
    }

    /// Pixels per world unit there.
    pub fn scale(self) -> f32 {
        FOCAL / self.depth
    }
}

impl Default for Camera {
    fn default() -> Self {
        Camera {
            pivot: V3::default(),
            yaw: 0.6,
            pitch: HOME_PITCH,
            distance: HOME_DISTANCE,
            speed: 6.0,
            velocity: V3::default(),
        }
    }
}

impl Camera {
    /// Start of the plain desktop, where a graph of radius `reach` has the whole
    /// screen.
    pub fn desktop(reach: f32) -> Self {
        Camera { yaw: 0.0, distance: 2.9 * reach, ..Camera::default() }
    }

    fn axes(&self) -> (V3, V3, V3) {
        let (sy, cy) = (libm::sinf(self.yaw), libm::cosf(self.yaw));
        let (sp, cp) = (libm::sinf(self.pitch), libm::cosf(self.pitch));
        (v3(cy, 0.0, sy), v3(sy * sp, cp, -cy * sp), v3(-sy * cp, sp, cy * cp))
    }

    pub fn eye(&self) -> V3 {
        self.pivot + self.axes().2 * self.distance
    }

    pub fn view(&self, area: Rect) -> View {
        let (right, up, back) = self.axes();
        let centre = (area.x as f32 + area.w as f32 / 2.0, area.y as f32 + area.h as f32 / 2.0);
        View { eye: self.eye(), right, up, back, centre }
    }

    /// Alt + left drag: turn around the pivot.
    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw += dx * 0.006;
        self.pitch = (self.pitch + dy * 0.006).clamp(-MAX_PITCH, MAX_PITCH);
    }

    /// Right drag: turn the head; the eye stays where it is.
    pub fn look(&mut self, dx: f32, dy: f32) {
        let eye = self.eye();
        self.orbit(dx * 0.7, dy * 0.7);
        self.pivot = eye - self.axes().2 * self.distance;
    }

    /// Middle drag: the point under the cursor follows it.
    pub fn pan(&mut self, dx: f32, dy: f32) {
        let (right, up, _) = self.axes();
        let k = self.distance / FOCAL;
        self.pivot += right * (-dx * k) + up * (dy * k);
    }

    /// Wheel, positive = closer.
    pub fn dolly(&mut self, steps: f32) {
        let nearer = self.distance * libm::powf(0.85, steps);
        // Close to the pivot, push it ahead instead of stopping there.
        if nearer < 1.0 && steps > 0.0 {
            self.pivot += self.axes().2 * (-0.5 * steps);
        }
        self.distance = nearer.clamp(1.0, 200.0);
    }

    /// Move the eye; `direction` is right, up, forward in -1..=1.  Speed eases in
    /// and out.  Returns whether the camera is still moving.
    pub fn fly(&mut self, direction: V3, fast: bool, seconds: f32) -> bool {
        let (right, up, back) = self.axes();
        let wanted = (right * direction.x + up * direction.y + back * -direction.z)
            * (self.speed * if fast { 4.0 } else { 1.0 });
        let ease = (seconds * 10.0).min(1.0);
        self.velocity += (wanted - self.velocity) * ease;
        if self.velocity.len() < 0.01 {
            self.velocity = V3::default();
            return false;
        }
        self.pivot += self.velocity * seconds;
        true
    }

    /// F: centre on a sphere and back off until it fits.
    pub fn frame(&mut self, centre: V3, radius: f32, area: Rect) {
        self.pivot = centre;
        let half = (area.w.min(area.h) as f32 / 2.0).max(40.0);
        self.distance = (radius.max(0.6) * FOCAL / half * 1.15).clamp(1.5, 200.0);
        self.velocity = V3::default();
    }

    /// Look along a coordinate axis, from its `positive` or negative end.
    pub fn snap(&mut self, axis: usize, positive: bool) {
        use core::f32::consts::{FRAC_PI_2, PI};
        (self.yaw, self.pitch) = match (axis, positive) {
            (0, true) => (-FRAC_PI_2, 0.0),
            (0, false) => (FRAC_PI_2, 0.0),
            (1, true) => (0.0, MAX_PITCH),
            (1, false) => (0.0, -MAX_PITCH),
            (_, true) => (0.0, 0.0),
            (_, false) => (PI, 0.0),
        };
    }
}

impl View {
    /// Coordinates along the camera's axes; `z` is the depth.
    pub fn to_camera(&self, p: V3) -> V3 {
        let d = p - self.eye;
        v3(d.dot(self.right), d.dot(self.up), -d.dot(self.back))
    }

    pub fn screen(&self, c: V3) -> Projected {
        let k = FOCAL / c.z.max(1e-3);
        Projected { x: self.centre.0 + c.x * k, y: self.centre.1 - c.y * k, depth: c.z }
    }

    pub fn project(&self, p: V3) -> Projected {
        self.screen(self.to_camera(p))
    }

    /// Project a segment, cut at the near plane.
    pub fn segment(&self, a: V3, b: V3) -> Option<(Projected, Projected)> {
        let (mut a, mut b) = (self.to_camera(a), self.to_camera(b));
        if a.z <= NEAR && b.z <= NEAR {
            return None;
        }
        let near = NEAR * 1.01;
        let cut = |behind: V3, front: V3| behind + (front - behind) * ((near - behind.z) / (front.z - behind.z));
        if a.z < near && b.z > near {
            a = cut(a, b);
        } else if b.z < near && a.z > near {
            b = cut(b, a);
        }
        Some((self.screen(a), self.screen(b)))
    }

    /// World movement that shifts something at `depth` by `(dx, dy)` pixels.
    pub fn unproject(&self, dx: f32, dy: f32, depth: f32) -> V3 {
        let k = depth.max(NEAR) / FOCAL;
        self.right * (dx * k) + self.up * (-dy * k)
    }
}
