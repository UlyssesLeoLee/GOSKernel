//! 2-D drawing into the frame, always clipped.

use crate::{H, W};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub const SCREEN: Rect = Rect::new(0, 0, W as i32, H as i32);

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Rect { x, y, w, h }
    }

    pub fn right(self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(self) -> i32 {
        self.y + self.h
    }

    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    pub fn and(self, o: Rect) -> Self {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        Rect::new(x, y, (self.right().min(o.right()) - x).max(0), (self.bottom().min(o.bottom()) - y).max(0))
    }

    /// Cut a strip off one side; `self` keeps the rest.
    pub fn take_top(&mut self, h: i32) -> Rect {
        let h = h.min(self.h);
        let strip = Rect::new(self.x, self.y, self.w, h);
        *self = Rect::new(self.x, self.y + h, self.w, self.h - h);
        strip
    }

    pub fn take_bottom(&mut self, h: i32) -> Rect {
        let h = h.min(self.h);
        self.h -= h;
        Rect::new(self.x, self.bottom(), self.w, h)
    }

    pub fn take_left(&mut self, w: i32) -> Rect {
        let w = w.min(self.w);
        let strip = Rect::new(self.x, self.y, w, self.h);
        *self = Rect::new(self.x + w, self.y, self.w - w, self.h);
        strip
    }

    pub fn take_right(&mut self, w: i32) -> Rect {
        let w = w.min(self.w);
        self.w -= w;
        Rect::new(self.right(), self.y, w, self.h)
    }
}

pub struct Canvas<'a> {
    pub pixels: &'a mut [u32],
    pub clip: Rect,
}

impl<'a> Canvas<'a> {
    pub fn new(pixels: &'a mut [u32]) -> Self {
        assert_eq!(pixels.len(), W * H);
        Canvas { pixels, clip: SCREEN }
    }

    pub fn clip_to(&mut self, r: Rect) {
        self.clip = r.and(SCREEN);
    }

    pub fn fill(&mut self, r: Rect, color: u32) {
        let r = r.and(self.clip);
        for y in r.y..r.bottom() {
            let row = y as usize * W;
            self.pixels[row + r.x as usize..row + r.right() as usize].fill(color);
        }
    }

    pub fn frame(&mut self, r: Rect, color: u32) {
        self.fill(Rect::new(r.x, r.y, r.w, 1), color);
        self.fill(Rect::new(r.x, r.bottom() - 1, r.w, 1), color);
        self.fill(Rect::new(r.x, r.y, 1, r.h), color);
        self.fill(Rect::new(r.right() - 1, r.y, 1, r.h), color);
    }

    pub fn dot(&mut self, x: i32, y: i32, color: u32) {
        if self.clip.contains(x, y) {
            self.pixels[y as usize * W + x as usize] = color;
        }
    }

    pub fn disc(&mut self, cx: i32, cy: i32, r: i32, color: u32) {
        for y in -r..=r {
            let half = crate::math::sqrt((r * r - y * y) as f32) as i32;
            self.fill(Rect::new(cx - half, cy + y, 2 * half + 1, 1), color);
        }
    }

    /// Straight line, `thick` pixels wide, without depth.
    pub fn line(&mut self, a: (f32, f32), b: (f32, f32), thick: i32, color: u32) {
        let Some((a, b)) = clip_line(a, b, self.clip, thick as f32) else { return };
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let steps = dx.abs().max(dy.abs()).max(1.0) as i32;
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            let (x, y) = ((a.0 + dx * t) as i32, (a.1 + dy * t) as i32);
            if thick <= 1 {
                self.dot(x, y, color);
            } else {
                self.fill(Rect::new(x - thick / 2, y - thick / 2, thick, thick), color);
            }
        }
    }

    /// Draw text and return the x after it.  Latin glyphs are 8 pixels wide,
    /// Chinese ones 16; all are 16 high.
    pub fn text(&mut self, mut x: i32, y: i32, text: &str, color: u32) -> i32 {
        for c in text.chars() {
            x = self.glyph(x, y, c, color);
        }
        x
    }

    pub fn glyph(&mut self, x: i32, y: i32, c: char, color: u32) -> i32 {
        let advance = 8 * gos_edit::width(c) as i32;
        if y >= self.clip.bottom() || y + 16 <= self.clip.y || x >= self.clip.right() || x + advance <= self.clip.x {
            return x + advance;
        }
        match c {
            ' '..='~' => {
                for (r, bits) in crate::kfont::FONT8X16[c as usize - 0x20].iter().enumerate() {
                    self.bits(x, y + r as i32, u16::from(*bits) << 8, color);
                }
            }
            _ => match gos_ime::glyph(c) {
                Some(rows) => {
                    for (r, bits) in rows.iter().enumerate() {
                        self.bits(x, y + r as i32, *bits, color);
                    }
                }
                None => self.frame(Rect::new(x + 1, y + 2, advance - 2, 12), color),
            },
        }
        x + advance
    }

    fn bits(&mut self, x: i32, y: i32, mut bits: u16, color: u32) {
        while bits != 0 {
            let i = bits.leading_zeros();
            self.dot(x + i as i32, y, color);
            bits &= !(0x8000 >> i);
        }
    }

    /// Text cut to `width` pixels, ending in `…` when it does not fit.
    pub fn label(&mut self, x: i32, y: i32, width: i32, text: &str, color: u32) {
        if text_width(text) <= width {
            self.text(x, y, text, color);
            return;
        }
        let mut at = x;
        for c in text.chars() {
            if at + 8 * gos_edit::width(c) as i32 + 16 > x + width {
                break;
            }
            at = self.glyph(at, y, c, color);
        }
        self.glyph(at, y, '…', color);
    }
}

pub fn text_width(text: &str) -> i32 {
    text.chars().map(|c| 8 * gos_edit::width(c) as i32).sum()
}

/// The part of a line inside `r` grown by `margin`.
pub fn clip_line(a: (f32, f32), b: (f32, f32), r: Rect, margin: f32) -> Option<((f32, f32), (f32, f32))> {
    let (t0, t1) = clip_span(a, b, r, margin)?;
    let at = |t: f32| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
    Some((at(t0), at(t1)))
}

/// Liang-Barsky: the span of `t` for which the line is inside.
pub fn clip_span(a: (f32, f32), b: (f32, f32), r: Rect, margin: f32) -> Option<(f32, f32)> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (p, q) in [
        (-dx, a.0 - (r.x as f32 - margin)),
        (dx, r.right() as f32 + margin - a.0),
        (-dy, a.1 - (r.y as f32 - margin)),
        (dy, r.bottom() as f32 + margin - a.1),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else if p < 0.0 {
            t0 = t0.max(q / p);
        } else {
            t1 = t1.min(q / p);
        }
    }
    (t0 <= t1).then_some((t0, t1))
}
