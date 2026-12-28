//! A graph laid out in space: force layout, picking and 3-D drawing.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::camera::{Camera, View};
use crate::canvas::{clip_span, Canvas, Rect};
use crate::math::{distance_to, sqrt, v3, V3};
use crate::W;

const NODE_R: f32 = 0.4;
/// Radius the first layout is scaled to.
const FIT_R: f32 = 3.8;
/// Rest length of an edge.
const SPRING: f32 = 2.0;
const ROPE: i32 = 2;
/// Frames of relaxation after the graph changed.
const RELAX_FRAMES: u32 = 90;
/// Relaxing costs O(n²) per frame.
pub const MAX_NODES: usize = 240;

/// What a scene is built from; `id` keeps a node in place between updates.
#[derive(Clone, Debug)]
pub struct Ball {
    pub id: u64,
    pub label: String,
    pub color: u32,
    pub size: f32,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub id: u64,
    pub label: String,
    pub color: u32,
    pub size: f32,
    pub pos: V3,
    /// Changed by the scale tool.
    pub scale: f32,
    pub selected: bool,
    /// Where it was drawn last: centre and radius.  `None` when out of sight.
    pub shown: Option<(f32, f32, f32)>,
}

impl Node {
    pub fn radius(&self) -> f32 {
        NODE_R * self.size * self.scale
    }
}

#[derive(Default)]
pub struct Scene {
    pub nodes: Vec<Node>,
    /// Indices into `nodes`, and a colour for each half.
    pub edges: Vec<(usize, usize, [u32; 2])>,
    pub camera: Camera,
    relax: u32,
    undo: Vec<Vec<(u64, V3, f32)>>,
}

/// Even spread over a sphere.
fn spread(i: usize, n: usize) -> V3 {
    let golden = core::f32::consts::PI * (3.0 - sqrt(5.0));
    let y = 1.0 - 2.0 * (i as f32 + 0.5) / n as f32;
    let r = sqrt((1.0 - y * y).max(0.0));
    let turn = golden * i as f32;
    v3(libm::cosf(turn) * r, y, libm::sinf(turn) * r)
}

impl Scene {
    /// Take over a changed graph.  Known nodes stay where they are; new ones
    /// appear next to a neighbour and the layout relaxes around them.
    pub fn update(&mut self, specs: Vec<Ball>, edges: Vec<(usize, usize, [u32; 2])>) {
        let first = self.nodes.is_empty();
        let old = core::mem::take(&mut self.nodes);
        let n = specs.len();
        self.edges = edges;
        self.edges.retain(|&(a, b, _)| a < n && b < n && a != b);
        let mut placed = Vec::with_capacity(n);
        for spec in specs {
            let known = old.iter().find(|o| o.id == spec.id);
            placed.push(known.is_some());
            self.nodes.push(Node {
                id: spec.id,
                label: spec.label,
                color: spec.color,
                size: spec.size,
                pos: known.map_or(V3::default(), |o| o.pos),
                scale: known.map_or(1.0, |o| o.scale),
                selected: known.is_some_and(|o| o.selected),
                shown: None,
            });
        }
        if first {
            self.layout();
            return;
        }
        for i in 0..n {
            if placed[i] {
                continue;
            }
            let neighbour = self.edges.iter().find_map(|&(a, b, _)| match (a == i, b == i) {
                (true, _) if placed[b] => Some(b),
                (_, true) if placed[a] => Some(a),
                _ => None,
            });
            let near = neighbour.map_or(V3::default(), |j| self.nodes[j].pos);
            self.nodes[i].pos = near + spread(i, n) * 1.2;
            placed[i] = true;
        }
        self.relax = RELAX_FRAMES;
    }

    /// Radius of the ball that the layout fills.  Larger graphs get more room, or
    /// their nodes would touch.
    pub fn reach(&self) -> f32 {
        FIT_R * (self.nodes.len() as f32 / 32.0).clamp(1.0, 3.0)
    }

    /// Lay everything out anew.
    pub fn layout(&mut self) {
        let n = self.nodes.len();
        if n == 0 {
            return;
        }
        for (i, node) in self.nodes.iter_mut().enumerate() {
            node.pos = if n == 1 { V3::default() } else { spread(i, n) * 3.0 };
        }
        let mut heat = 2.5f32;
        for _ in 0..if n > 1 { 300 } else { 0 } {
            self.step(heat, 0.985, f32::INFINITY, &[]);
            heat = (heat * 0.982).max(0.05);
        }
        let centre = self.nodes.iter().fold(V3::default(), |sum, node| sum + node.pos) * (1.0 / n as f32);
        let reach = self.nodes.iter().map(|node| (node.pos - centre).len()).fold(0.01, f32::max);
        let fit = self.reach();
        for node in &mut self.nodes {
            node.pos = (node.pos - centre) * if n > 1 { fit / reach } else { 1.0 };
        }
        self.relax = 0;
    }

    /// One step of springs along edges and repulsion between all nodes, which
    /// pushes none of them further out than `limit`.
    fn step(&mut self, cap: f32, shrink: f32, limit: f32, pinned: &[usize]) {
        let n = self.nodes.len();
        let mut force = vec![V3::default(); n];
        for i in 0..n {
            let at = self.nodes[i].pos;
            let mut sum = V3::default();
            for j in i + 1..n {
                let e = at - self.nodes[j].pos;
                let push = e * (SPRING * SPRING / e.dot(e).max(0.0025));
                sum += push;
                force[j] = force[j] - push;
            }
            force[i] += sum;
        }
        for &(a, b, _) in &self.edges {
            let e = self.nodes[a].pos - self.nodes[b].pos;
            let pull = e * (e.len().max(0.05) / SPRING);
            force[a] = force[a] - pull;
            force[b] += pull;
        }
        for (i, (node, f)) in self.nodes.iter_mut().zip(force).enumerate() {
            if !pinned.contains(&i) {
                let len = f.len().max(1e-4);
                let before = node.pos.len();
                node.pos = (node.pos + f * (len.min(cap) / len)) * shrink;
                let after = node.pos.len();
                if after > before.max(limit) {
                    node.pos = node.pos * (before.max(limit) / after);
                }
            }
        }
    }

    /// Continue settling after a change.  Returns whether anything moved.
    pub fn animate(&mut self) -> bool {
        if self.relax == 0 {
            return false;
        }
        self.relax -= 1;
        self.step(0.08 * self.relax as f32 / RELAX_FRAMES as f32 + 0.005, 1.0, self.reach(), &[]);
        true
    }

    pub fn selected(&self) -> impl Iterator<Item = usize> + '_ {
        self.nodes.iter().enumerate().filter(|(_, n)| n.selected).map(|(i, _)| i)
    }

    pub fn select_only(&mut self, id: Option<u64>) {
        for node in &mut self.nodes {
            node.selected = Some(node.id) == id;
        }
    }

    /// Centre of the selection.
    pub fn pivot(&self) -> Option<V3> {
        let n = self.selected().count();
        (n > 0).then(|| self.selected().fold(V3::default(), |s, i| s + self.nodes[i].pos) * (1.0 / n as f32))
    }

    /// F: show the selection, or everything when nothing is selected.
    pub fn frame(&mut self, area: Rect) {
        let any = self.selected().next().is_some();
        let shown: Vec<&Node> = self.nodes.iter().filter(|n| n.selected || !any).collect();
        if shown.is_empty() {
            return;
        }
        let centre = shown.iter().fold(V3::default(), |s, n| s + n.pos) * (1.0 / shown.len() as f32);
        let radius = shown.iter().map(|n| (n.pos - centre).len() + n.radius()).fold(0.0, f32::max);
        self.camera.frame(centre, radius.max(1.6), area);
    }

    /// Remember positions before a tool changes them.
    pub fn checkpoint(&mut self) {
        if self.undo.len() == 32 {
            self.undo.remove(0);
        }
        self.undo.push(self.nodes.iter().map(|n| (n.id, n.pos, n.scale)).collect());
    }

    pub fn undo(&mut self) -> bool {
        let Some(old) = self.undo.pop() else { return false };
        for node in &mut self.nodes {
            if let Some(&(_, pos, scale)) = old.iter().find(|o| o.0 == node.id) {
                (node.pos, node.scale) = (pos, scale);
            }
        }
        self.relax = 0;
        true
    }

    /// Move the selection; `react` lets the rest of the graph follow the springs.
    pub fn move_selected(&mut self, by: V3, react: bool) {
        for node in self.nodes.iter_mut().filter(|n| n.selected) {
            node.pos += by;
        }
        if react {
            let pinned: Vec<usize> = self.selected().collect();
            self.step(0.05, 1.0, self.reach(), &pinned);
        }
    }

    /// Turn the selection about its centre, or, for a single node, the whole
    /// graph about that node.
    pub fn rotate_selected(&mut self, axis: usize, angle: f32) {
        let Some(pivot) = self.pivot() else { return };
        let all = self.selected().count() == 1;
        for node in self.nodes.iter_mut().filter(|n| n.selected || all) {
            node.pos = pivot + (node.pos - pivot).turned(axis, angle);
        }
    }

    pub fn scale_selected(&mut self, factor: f32) {
        for node in self.nodes.iter_mut().filter(|n| n.selected) {
            node.scale = (node.scale * factor).clamp(0.3, 4.0);
        }
    }

    /// Nearest node under the cursor.  Uses what was last drawn.
    pub fn pick(&self, x: f32, y: f32) -> Option<usize> {
        let under = |n: &Node| {
            n.shown.filter(|&(cx, cy, r)| {
                let r = r.max(6.0);
                (x - cx) * (x - cx) + (y - cy) * (y - cy) <= r * r
            })
        };
        // The drawn radius grows with nearness (sizes differ little).
        let hits = self.nodes.iter().enumerate().filter_map(|(i, n)| under(n).map(|s| (i, s.2 / n.radius())));
        hits.max_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
    }

    /// Edge under the cursor, by what was last drawn.
    pub fn pick_edge(&self, x: f32, y: f32) -> Option<usize> {
        let end = |i: usize| self.nodes[i].shown.map(|(x, y, _)| (x, y));
        let near = |&(a, b, _): &(usize, usize, _)| Some(distance_to((x, y), end(a)?, end(b)?));
        let hits = self.edges.iter().enumerate().filter_map(|(i, e)| Some((i, near(e)?)));
        hits.filter(|h| h.1 < 9.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|h| h.0)
    }

    /// Nodes whose centre was drawn inside `area`.
    pub fn inside(&self, area: Rect) -> Vec<usize> {
        let within = |n: &Node| n.shown.is_some_and(|(x, y, _)| area.contains(x as i32, y as i32));
        self.nodes.iter().enumerate().filter(|(_, n)| within(n)).map(|(i, _)| i).collect()
    }

    pub fn draw(&mut self, canvas: &mut Canvas, depth: &mut [f32], labels: bool, hover: Option<usize>, grid: bool) {
        let area = canvas.clip;
        let view = self.camera.view(area);
        for y in area.y..area.bottom() {
            depth[y as usize * W + area.x as usize..][..area.w as usize].fill(f32::INFINITY);
        }
        if grid {
            draw_grid(canvas, &view, self.camera.pivot);
        }
        for &(a, b, colors) in &self.edges {
            let (from, to) = (self.nodes[a].pos, self.nodes[b].pos);
            let middle = (from + to) * 0.5;
            rope(canvas, depth, &view, from, middle, colors[0]);
            rope(canvas, depth, &view, middle, to, colors[1]);
        }
        for node in &mut self.nodes {
            let p = view.project(node.pos);
            let r = node.radius() * p.scale();
            let reach = Rect::new((p.x - r) as i32, (p.y - r) as i32, (2.0 * r) as i32 + 1, (2.0 * r) as i32 + 1);
            let seen = p.visible() && p.depth > node.radius() && { let s = reach.and(area); s.w > 0 && s.h > 0 };
            node.shown = seen.then_some((p.x, p.y, r));
            if seen {
                sphere(canvas, depth, (p.x, p.y, r), p.depth, node.radius(), node.color);
            }
        }
        for (i, node) in self.nodes.iter().enumerate() {
            let Some((x, y, r)) = node.shown else { continue };
            if node.selected || hover == Some(i) {
                ring(canvas, (x, y), r + 3.0, if node.selected { 0xFF8C1A } else { 0xB0C4DE });
            }
            // Labels of far or hidden nodes would only add noise.
            let front = depth_at(depth, area, x, y).is_none_or(|d| d >= view.project(node.pos).depth - node.radius() * 1.02);
            if node.selected || hover == Some(i) || (labels && r > 9.0 && front) {
                let w = crate::canvas::text_width(&node.label);
                let color = if node.selected { 0xFFD9A8 } else { 0xA8B4C4 };
                canvas.text(x as i32 - w / 2, (y + r) as i32 + 4, &node.label, color);
            }
        }
    }
}

fn depth_at(depth: &[f32], area: Rect, x: f32, y: f32) -> Option<f32> {
    area.contains(x as i32, y as i32).then(|| depth[y as usize * W + x as usize])
}

/// Ground lines around the pivot, as in Unity's scene view.
fn draw_grid(canvas: &mut Canvas, view: &View, pivot: V3) {
    const HALF: i32 = 12;
    const FLOOR: f32 = -5.0;
    let (cx, cz) = (libm::roundf(pivot.x), libm::roundf(pivot.z));
    for i in -HALF..=HALF {
        for along_x in [true, false] {
            let (i, half) = (i as f32, HALF as f32);
            let point = |s: f32| if along_x { v3(cx + s, FLOOR, cz + i) } else { v3(cx + i, FLOOR, cz + s) };
            let color = match (along_x, if along_x { cz + i } else { cx + i }) {
                (true, 0.0) => 0x5A2A30,
                (false, 0.0) => 0x2A3A66,
                _ => 0x1E2230,
            };
            if let Some((a, b)) = view.segment(point(-half), point(half)) {
                canvas.line((a.x, a.y), (b.x, b.y), 1, color);
            }
        }
    }
}

fn rope(canvas: &mut Canvas, depth: &mut [f32], view: &View, from: V3, to: V3, color: u32) {
    let Some((a, b)) = view.segment(from, to) else { return };
    let area = canvas.clip;
    let Some((t0, t1)) = clip_span((a.x, a.y), (b.x, b.y), area, ROPE as f32) else { return };
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    // 1/depth, unlike depth, changes linearly across the screen.
    let (near, far) = (1.0 / a.depth, 1.0 / b.depth);
    let steps = (dx.abs().max(dy.abs()) * (t1 - t0)).max(1.0) as i32;
    // The rope is drawn as short strokes across its direction.
    let steep = dy.abs() > dx.abs();
    for s in 0..=steps {
        let t = t0 + (t1 - t0) * s as f32 / steps as f32;
        let (x, y) = ((a.x + dx * t) as i32, (a.y + dy * t) as i32);
        let z = 1.0 / (near + (far - near) * t);
        for o in -ROPE..=ROPE {
            let (px, py) = if steep { (x + o, y) } else { (x, y + o) };
            if area.contains(px, py) {
                let i = py as usize * W + px as usize;
                if z < depth[i] {
                    depth[i] = z;
                    canvas.pixels[i] = if o.abs() == ROPE { shade(color, 0.55) } else { color };
                }
            }
        }
    }
}

pub fn shade(color: u32, k: f32) -> u32 {
    let part = |shift: u32| (((color >> shift & 0xFF) as f32 * k) as u32).min(255) << shift;
    part(16) | part(8) | part(0)
}

fn sphere(canvas: &mut Canvas, depth: &mut [f32], (cx, cy, r): (f32, f32, f32), z: f32, world_r: f32, color: u32) {
    if r < 0.5 {
        return;
    }
    let base = [16, 8, 0].map(|s| (color >> s & 0xFF) as f32);
    let light = v3(-0.32, 0.55, 0.77);
    let half = v3(light.x, light.y, light.z + 1.0);
    let half = half * (1.0 / half.len());
    let (inv, r2) = (1.0 / r, r * r);
    let bound = Rect::new((cx - r) as i32, (cy - r) as i32, (2.0 * r) as i32 + 2, (2.0 * r) as i32 + 2).and(canvas.clip);
    for y in bound.y..bound.bottom() {
        let dy = y as f32 - cy;
        for x in bound.x..bound.right() {
            let dx = x as f32 - cx;
            let d2 = dx * dx + dy * dy;
            if d2 > r2 {
                continue;
            }
            let n = v3(dx * inv, -dy * inv, sqrt(r2 - d2) * inv);
            let d = z - world_r * n.z;
            let i = y as usize * W + x as usize;
            if d < depth[i] {
                depth[i] = d;
                let lit = 0.15 + 0.85 * n.dot(light).max(0.0);
                let mut gloss = n.dot(half).max(0.0);
                for _ in 0..3 {
                    gloss *= gloss;
                }
                let part = |c: f32| (c * lit + 153.0 * gloss).min(255.0) as u32;
                canvas.pixels[i] = part(base[0]) << 16 | part(base[1]) << 8 | part(base[2]);
            }
        }
    }
}

fn ring(canvas: &mut Canvas, (x, y): (f32, f32), r: f32, color: u32) {
    let n = (r * 0.8) as i32 + 12;
    let point = |i: i32| {
        let a = core::f32::consts::TAU * i as f32 / n as f32;
        (x + r * libm::cosf(a), y + r * libm::sinf(a))
    };
    for i in 0..n {
        canvas.line(point(i), point(i + 1), 2, color);
    }
}
