//! Drawing the desktop, and noting what lies where for the mouse.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use gos_edit::Token;
use gos_files::{NodeKey, NodeKind, ROOT, TRASH};
use gos_ime::Engine;

use crate::canvas::{text_width, Canvas, Rect, SCREEN};
use crate::desk::{Command, Desk, FieldKind, Focus, Gizmo, Hit, Input, Tool, CONSOLE_COLS, CONSOLE_ROWS};
use crate::math::AXES;
use crate::time::date_time;
use crate::W;

/// Height of a line of text.
pub(crate) const LINE: i32 = 18;

const BAR: i32 = 28;
pub(crate) const TAB: i32 = 24;
/// Command bar of the plain desktop, and its colours.
const TASKBAR: i32 = 36;
const SPACE: u32 = 0x0A0A12;
const CARD: u32 = 0x0C1620;
const GLOW: u32 = 0x44AAFF;
const CYAN: u32 = 0x40E0FF;
const CARD_TEXT: u32 = 0xC0E8FF;
const CARD_DIM: u32 = 0x5A80A0;
const CARD_LINE: u32 = 0x3060A0;
const VIEW: u32 = 0x12141C;
pub(crate) const PANEL: u32 = 0x22242B;
pub(crate) const HEAD: u32 = 0x2C2F38;
pub(crate) const EDGE: u32 = 0x0C0D11;
const FIELD: u32 = 0x15171D;
pub(crate) const TEXT: u32 = 0xC9CED8;
pub(crate) const DIM: u32 = 0x7C8494;
const BRIGHT: u32 = 0xFFFFFF;
pub(crate) const SELECT: u32 = 0x2C5D87;
const HOVER: u32 = 0x363A46;
pub(crate) const ACCENT: u32 = 0x4DA3E0;
const WARN: u32 = 0xE0A84D;
/// x red, y green, z blue, as in Unity.
const AXIS: [u32; 3] = [0xE0484F, 0x7CCB4A, 0x4A80E8];
const VGA: [u32; 16] = [
    0x101218, 0x2A5BD7, 0x3FAE5A, 0x2FA8B8, 0xDB1C21, 0xA857C8, 0xB07A30, 0xC4C8D0, 0x5E6470, 0x6C9BFF, 0x6BE38A,
    0x6BE0F0, 0xFF6B70, 0xE08CFF, 0xFFD966, 0xFFFFFF,
];

/// Where everything is.
#[derive(Clone, Copy)]
pub(crate) struct Areas {
    pub toolbar: Rect,
    pub hierarchy: Rect,
    pub inspector: Rect,
    pub project: Rect,
    pub status: Rect,
    pub tabs: Rect,
    pub view: Rect,
}

/// A row of a scrolled list.
fn row(area: Rect, i: usize) -> Rect {
    Rect::new(area.x, area.y + i as i32 * LINE, area.w, LINE)
}

fn size_text(bytes: usize) -> String {
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1_048_575 => format!("{}.{} KB", bytes / 1024, bytes % 1024 * 10 / 1024),
        _ => format!("{}.{} MB", bytes >> 20, (bytes & 0xF_FFFF) * 10 >> 20),
    }
}

impl Desk {
    pub(crate) fn areas(&self) -> Areas {
        let mut rest = SCREEN;
        if !self.engine {
            let status = rest.take_bottom(TASKBAR);
            // Tabs only matter while a file is open.
            let tabs = rest.take_top(if self.editor_in_view { TAB } else { 0 });
            let none = Rect::default();
            return Areas { toolbar: none, hierarchy: none, inspector: none, project: none, status, tabs, view: rest };
        }
        let toolbar = rest.take_top(BAR);
        let status = rest.take_bottom(22);
        let project = rest.take_bottom(if self.project { 178 } else { 0 });
        let hierarchy = rest.take_left(if self.hierarchy { 200 } else { 0 });
        let inspector = rest.take_right(if self.inspector { 260 } else { 0 });
        let tabs = rest.take_top(TAB);
        Areas { toolbar, hierarchy, inspector, project, status, tabs, view: rest }
    }

    fn entry_area(&self) -> Rect {
        let mut area = self.areas().project;
        area.take_top(TAB);
        area.take_left(200);
        // Column titles.
        area.take_top(LINE);
        area
    }

    pub(crate) fn entry_rows(&self) -> usize {
        (self.entry_area().h / LINE).max(1) as usize
    }

    pub(crate) fn draw(&mut self, input: &Input, pixels: &mut [u32], depth: &mut [f32]) {
        let mut canvas = Canvas::new(pixels);
        let c = &mut canvas;
        let areas = self.areas();
        self.zones.clear();
        self.gizmo = Gizmo::default();

        c.clip_to(areas.view);
        if self.editor_in_view {
            self.draw_editor(c, areas.view, input.ime);
        } else {
            self.draw_view(c, areas.view, depth);
        }
        if areas.tabs.h > 0 {
            self.draw_tabs(c, areas.tabs);
        }
        if self.engine && self.hierarchy {
            self.draw_hierarchy(c, areas.hierarchy);
        }
        if self.engine && self.inspector {
            self.draw_inspector(c, areas.inspector);
        }
        if self.engine && self.project {
            self.draw_project(c, areas.project);
        }
        if self.engine {
            self.draw_toolbar(c, areas.toolbar, input);
            self.draw_status(c, areas.status);
        } else {
            if !self.editor_in_view {
                self.draw_card(c, areas.view);
            }
            self.draw_taskbar(c, areas.status, input.ime.chinese());
        }
        c.clip_to(SCREEN);
        if self.console {
            self.draw_console(c, input.console);
        }
        self.draw_app(c, input.apps);
        self.draw_programs(c);
        self.draw_field(c, areas.status);
        self.draw_menu(c);
        self.draw_ime(c, input.ime);
        if let Some(key) = self.dragged_entry() {
            c.fill(Rect::new(self.x as i32 + 12, self.y as i32 + 8, 160, LINE + 2), HEAD);
            c.label(self.x as i32 + 16, self.y as i32 + 10, 152, self.store.name(key), BRIGHT);
        }
        self.draw_cursor(c);
    }

    pub(crate) fn zone(&mut self, r: Rect, hit: Hit) {
        self.zones.push((r, hit));
    }

    /// A clickable label; returns the x after it.
    pub(crate) fn button(&mut self, c: &mut Canvas, x: i32, y: i32, text: &str, hit: Hit, on: bool) -> i32 {
        let r = Rect::new(x, y, text_width(text) + 16, 20);
        let back = if on { SELECT } else if self.hover == hit { HOVER } else { HEAD };
        c.fill(r, back);
        c.text(x + 8, y + 2, text, if on { BRIGHT } else { TEXT });
        self.zone(r, hit);
        r.right() + 3
    }

    fn panel(&mut self, c: &mut Canvas, area: Rect, title: &str, focused: bool) -> Rect {
        c.clip_to(area);
        c.fill(area, PANEL);
        self.zone(area, Hit::Nothing);
        let mut inner = area;
        let head = inner.take_top(TAB);
        c.fill(head, HEAD);
        c.fill(Rect::new(head.x, head.y, head.w, 1), if focused { ACCENT } else { EDGE });
        c.text(head.x + 8, head.y + 4, title, TEXT);
        c.fill(Rect::new(area.x, area.y, 1, area.h), EDGE);
        c.fill(Rect::new(area.right() - 1, area.y, 1, area.h), EDGE);
        inner
    }

    // ── Bars ─────────────────────────────────────────────────────────────

    fn draw_toolbar(&mut self, c: &mut Canvas, area: Rect, input: &Input) {
        c.clip_to(area);
        c.fill(area, PANEL);
        self.zone(area, Hit::Nothing);
        let y = area.y + 4;
        let mut x = area.x + 6;
        for (name, tool) in
            [("手型 Q", Tool::Hand), ("移动 W", Tool::Move), ("旋转 E", Tool::Rotate), ("缩放 R", Tool::Scale)]
        {
            x = self.button(c, x, y, name, Hit::Tool(tool), self.tool == tool);
        }
        x += 14;
        for (name, command, on) in [
            ("系统图", Command::SystemGraph, !self.files_in_view),
            ("文件图", Command::FileGraph, self.files_in_view),
        ] {
            x = self.button(c, x, y, name, Hit::Do(command), on);
        }
        x += 14;
        for (name, command, on) in [
            ("聚焦 F", Command::Frame, false),
            ("布局", Command::Layout, false),
            ("复位", Command::ResetView, false),
            ("名称 L", Command::Labels, self.labels[1]),
            ("终端 `", Command::ToggleConsole, self.console),
            ("程序", Command::Programs, self.apps.list.is_some()),
            ("返回桌面", Command::ToggleEngine, false),
        ] {
            x = self.button(c, x, y, name, Hit::Do(command), on);
        }
        let clock = date_time(input.clock);
        let mut right = area.right() - 8 - text_width(&clock);
        c.text(right, y + 2, &clock, TEXT);
        for (name, command, on) in [
            ("关机", Command::PowerOff, false),
            ("重启", Command::Reboot, false),
            (if input.ime.chinese() { "中" } else { "英" }, Command::ToggleIme, input.ime.chinese()),
        ] {
            right -= text_width(name) + 16 + 6;
            self.button(c, right, y, name, Hit::Do(command), on);
        }
    }

    fn draw_tabs(&mut self, c: &mut Canvas, area: Rect) {
        c.clip_to(area);
        c.fill(area, HEAD);
        self.zone(area, Hit::Nothing);
        let title = if self.files_in_view { "场景·文件图" } else { "场景·系统图" };
        let mut x = self.button(c, area.x + 2, area.y + 2, title, Hit::Do(Command::ShowScene), !self.editor_in_view);
        for i in 0..self.docs.len() {
            let doc = &self.docs[i];
            let mark = if doc.buffer.is_modified() { "*" } else { "" };
            let name = format!("{}{mark}", self.store.name(doc.file));
            let current = self.editor_in_view && self.doc == i;
            x = self.button(c, x, area.y + 2, &name, Hit::Doc(i), current);
            if current {
                x = self.button(c, x - 3, area.y + 2, "x", Hit::Do(Command::CloseTab), false);
            }
        }
    }

    fn draw_status(&mut self, c: &mut Canvas, area: Rect) {
        c.clip_to(area);
        c.fill(area, PANEL);
        c.fill(Rect::new(area.x, area.y, area.w, 1), EDGE);
        self.zone(area, Hit::Do(Command::CommandLine));
        let y = area.y + 3;
        let left = match self.message() {
            Some(text) => (text.to_string(), WARN),
            None => (self.hint().into(), DIM),
        };
        let (used, total) = self.info.heap;
        let disk = match self.info.disk {
            Some((used, total)) => format!("磁盘 {}/{}", size_text(used), size_text(total)),
            None => "无磁盘：文件仅在内存中".into(),
        };
        let right = format!(
            "{disk}  内存 {}/{}  图 {}点 {}边",
            size_text(used),
            size_text(total),
            self.scene_ref().nodes.len(),
            self.scene_ref().edges.len()
        );
        let x = area.right() - 8 - text_width(&right);
        c.text(x, y, &right, if self.info.disk.is_some() { DIM } else { WARN });
        c.label(area.x + 8, y, x - area.x - 24, &left.0, left.1);
    }

    fn hint(&self) -> &'static str {
        match self.focus {
            _ if self.is_flying() => "WASD 飞行  Q/E 降升  Shift 加速  滚轮调速",
            Focus::App => "键盘已连到程序：Ctrl+` 返回桌面",
            Focus::Shell => "键盘已连到终端：Esc 或 ` 返回桌面",
            Focus::Editor => "Ctrl+S 保存  Ctrl+F 查找  Ctrl+/ 注释  Tab 接受模板  Shift 中英",
            Focus::Files => "回车打开  F2 重命名  Del 删除  Ctrl+N 新建  Ctrl+P 搜索",
            Focus::Scene if !self.engine => "拖空白处旋转  右键+WASD 飞行  中键平移  滚轮缩放  F 聚焦  Tab 切换图",
            Focus::Scene => "右键+WASD 飞行  中键平移  滚轮缩放  Alt+左键环绕  F 聚焦  Tab 切换图",
        }
    }

    // ── Scene ────────────────────────────────────────────────────────────

    fn draw_view(&mut self, c: &mut Canvas, area: Rect, depth: &mut [f32]) {
        c.fill(area, if self.engine { VIEW } else { SPACE });
        self.zone(area, Hit::View);
        let hover =
            if self.hover == Hit::View && !self.is_flying() { self.scene_ref().pick(self.x, self.y) } else { None };
        let (labels, engine) = (self.labels[usize::from(self.engine)], self.engine);
        self.scene().draw(c, depth, labels, hover, engine);
        if !engine {
            self.draw_rings(c, area);
        }
        self.draw_gizmo(c, area);
        self.draw_compass(c, area);
        if let Some(r) = self.marquee() {
            c.frame(r, ACCENT);
        }
        if self.scene_ref().nodes.is_empty() {
            c.text(area.x + 16, area.y + 12, "图中没有节点", DIM);
        }
    }

    /// The rings around the whole graph; dragging one turns the view about it.
    fn draw_rings(&self, c: &mut Canvas, area: Rect) {
        const COLORS: [(u32, u32); 3] = [(0xFF4040, 0xFF9898), (0x40FF40, 0x98FF98), (0x5070FF, 0xA0C0FF)];
        let view = self.scene_ref().camera.view(area);
        for (axis, (plain, lit)) in COLORS.into_iter().enumerate() {
            let color = if self.ring_hover == Some(axis) { lit } else { plain };
            let points: Vec<_> = self.orbit_ring(axis).collect();
            for ends in points.windows(2) {
                if let Some((a, b)) = view.segment(ends[0], ends[1]) {
                    c.line((a.x, a.y), (b.x, b.y), 1, color);
                }
            }
        }
    }

    /// The plain desktop's bottom bar: command line and buttons.
    fn draw_taskbar(&mut self, c: &mut Canvas, area: Rect, chinese: bool) {
        c.clip_to(area);
        c.fill(area, 0x141A24);
        c.fill(Rect::new(area.x, area.y, area.w, 2), 0x2A4A6A);
        self.zone(area, Hit::Do(Command::CommandLine));
        const BUTTONS: [(&str, Command); 5] = [
            ("Programs", Command::Programs),
            ("Reset", Command::ResetView),
            ("Console", Command::ToggleConsole),
            ("Layout", Command::Layout),
            ("Engine", Command::ToggleEngine),
        ];
        let left = area.right() - 8 - BUTTONS.len() as i32 * 98;
        for (i, (name, command)) in BUTTONS.into_iter().enumerate() {
            let r = Rect::new(left + i as i32 * 98, area.y + 6, 92, 24);
            let hit = Hit::Do(command);
            c.fill(r, if self.hover == hit { 0x2A4668 } else { 0x1E3048 });
            c.fill(Rect::new(r.x, r.y, r.w, 1), 0x3A6090);
            c.fill(Rect::new(r.x, r.bottom() - 1, r.w, 1), 0x3A6090);
            c.text(r.x + (r.w - text_width(name)) / 2, r.y + 4, name, 0xCFE8FF);
            self.zone(r, hit);
        }
        let y = area.y + 10;
        let x = c.text(area.x + 12, y, "GOS>", CYAN) + 6;
        if self.command_typed().is_none() {
            let mut hint = self.hint().to_string();
            if self.focus == Focus::Scene && !self.is_flying() {
                hint = format!("回车输入命令  {hint}");
            }
            if self.editor_in_view {
                hint = format!("[{}]  {hint}", if chinese { "中" } else { "英" });
            }
            c.label(x, y, left - x - 12, &hint, CARD_DIM);
        }
        c.clip_to(SCREEN);
        let note = match (self.message(), self.info.disk) {
            (Some(text), _) => text.to_string(),
            (None, None) if self.files_in_view => "无磁盘：文件仅在内存中".into(),
            _ => return,
        };
        // Above the editor's own status line.
        let y = area.y - if self.editor_in_view { 52 } else { 30 };
        let r = Rect::new(8, y, (text_width(&note) + 16).min(W as i32 - 16), 24);
        self.card(c, r);
        c.label(r.x + 8, r.y + 4, r.w - 16, &note, 0xD0E8FF);
    }

    fn command_typed(&self) -> Option<&str> {
        self.field.as_ref().filter(|f| f.kind == FieldKind::Command).map(|f| f.text.as_str())
    }

    fn card(&mut self, c: &mut Canvas, r: Rect) {
        c.fill(Rect::new(r.x - 1, r.y - 1, r.w + 2, r.h + 2), GLOW);
        c.fill(r, CARD);
        self.zone(r, Hit::Nothing);
    }

    /// What the selected node or edge is, beside it.
    fn draw_card(&mut self, c: &mut Canvas, area: Rect) {
        let scene = self.scene_ref();
        let mut selected = scene.selected();
        let mut rows: Vec<(&str, String)> = Vec::new();
        let (title, anchor, node) = match (selected.next(), selected.next(), self.picked_edge) {
            (Some(i), None, _) => {
                let node = &scene.nodes[i];
                let edges = scene.edges.iter().filter(|e| e.0 == i || e.1 == i).count();
                rows.push(("NAME", node.label.clone()));
                if self.files_in_view {
                    let key = NodeKey(node.id as u32);
                    let (kind, size) = match self.store.kind(key) {
                        Some(NodeKind::Folder) => ("文件夹", format!("{} 项", self.store.children(key).len())),
                        Some(NodeKind::File) => ("文件", size_text(self.store.read(key).map_or(0, <[u8]>::len))),
                        Some(NodeKind::Tag) => ("标签", String::new()),
                        _ => ("历史版本", String::new()),
                    };
                    rows.push(("KIND", kind.into()));
                    if !size.is_empty() {
                        rows.push(("SIZE", size));
                    }
                } else if let Some(n) = self.system.get(i) {
                    rows.push(("STATE", n.state.into()));
                }
                rows.push(("EDGES", edges.to_string()));
                (format!("NODE  #{i}"), node.shown.map(|(x, y, r)| (x, y, r)), Some(i))
            }
            (None, _, Some(e)) => {
                let Some(&(a, b, _)) = scene.edges.get(e) else { return };
                let (from, to) = (&scene.nodes[a], &scene.nodes[b]);
                rows.push(("FROM", from.label.clone()));
                rows.push(("TO", to.label.clone()));
                if let Some(edge) = self.system_edges.iter().find(|e| (e.from, e.to) == (a, b) && !self.files_in_view) {
                    rows.push(("KIND", edge.kind.into()));
                }
                let middle = from.shown.zip(to.shown).map(|(a, b)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0, 0.0));
                (format!("EDGE  #{e}"), middle, None)
            }
            _ => return,
        };
        drop(selected);
        let Some((x, y, radius)) = anchor else { return };
        let color = node.filter(|&i| !self.files_in_view && i < self.system.len()).map(|i| self.colors[i]);
        let (w, h) = (236, 26 + rows.len() as i32 * 17 + if color.is_some() { 28 } else { 0 });
        // Leave room for the tool's handles.
        let gap = if node.is_some() && self.tool != Tool::Hand { 104 } else { radius as i32 + 20 };
        let (x, y) = (x as i32, y as i32);
        let left = if x + gap + w > area.right() - 4 { x - gap - w } else { x + gap };
        let r = Rect::new(left, (y - h / 2).clamp(area.y + 4, area.bottom() - h - 4), w, h);
        c.clip_to(area);
        let side = if left < x { r.right() } else { r.x };
        c.line((side as f32, (r.y + h / 2) as f32), (x as f32, y as f32), 1, 0x3388CC);
        self.card(c, r);
        c.fill(Rect::new(r.x, r.y, w, 19), 0x1A3A5A);
        c.fill(Rect::new(r.x, r.y + 19, w, 1), CARD_LINE);
        c.text(r.x + 8, r.y + 2, &title, CYAN);
        let mut at = r.y + 23;
        for (name, value) in &rows {
            c.text(r.x + 8, at, name, CARD_DIM);
            c.label(r.x + 60, at, w - 68, value, CARD_TEXT);
            at += 17;
        }
        if let Some(current) = color {
            c.fill(Rect::new(r.x, at + 2, w, 1), CARD_LINE);
            c.text(r.x + 8, at + 7, "COLOR", CARD_DIM);
            for i in 0..4u8 {
                let swatch = Rect::new(r.x + 60 + i32::from(i) * 36, at + 7, 28, 15);
                if i == current {
                    c.fill(Rect::new(swatch.x - 1, swatch.y - 1, 30, 17), BRIGHT);
                }
                c.fill(swatch, self.palette[usize::from(i)]);
                self.zone(swatch, Hit::Color(i));
            }
        }
    }

    /// The handles of the current tool, at the centre of the selection.
    fn draw_gizmo(&mut self, c: &mut Canvas, area: Rect) {
        let scene = self.scene_ref();
        let Some(pivot) = scene.pivot().filter(|_| self.tool != Tool::Hand) else { return };
        let view = scene.camera.view(area);
        let centre = view.project(pivot);
        if !centre.visible() {
            return;
        }
        // The same size on screen at every distance.
        const SIZE: f32 = 84.0;
        let reach = SIZE / centre.scale();
        let mut gizmo = Gizmo { lines: Vec::new(), centre: Some((centre.x, centre.y, SIZE)) };
        for (axis, &dir) in AXES.iter().enumerate() {
            let color = if self.gizmo_hover == Some(axis) { 0xFFE14D } else { AXIS[axis] };
            let points: Vec<(f32, f32)> = if self.tool == Tool::Rotate {
                let (u, v) = (AXES[(axis + 1) % 3], AXES[(axis + 2) % 3]);
                (0..=48)
                    .filter_map(|i| {
                        let a = core::f32::consts::TAU * i as f32 / 48.0;
                        let offset = (u * libm::cosf(a) + v * libm::sinf(a)) * reach;
                        // Only the near half, or the rings cross each other.
                        let p = view.project(pivot + offset);
                        (offset.dot(view.back) >= -0.02 * reach && p.visible()).then_some((p.x, p.y))
                    })
                    .collect()
            } else {
                let tip = view.project(pivot + dir * reach);
                if !tip.visible() {
                    continue;
                }
                vec![(centre.x, centre.y), (tip.x, tip.y)]
            };
            for ends in points.windows(2) {
                // The near half of a ring may start in the middle of the list.
                let gap = (ends[0].0 - ends[1].0).abs().max((ends[0].1 - ends[1].1).abs());
                if self.tool != Tool::Rotate || gap < SIZE * 0.4 {
                    c.line(ends[0], ends[1], 3, color);
                }
            }
            if let (Some(&(x, y)), true) = (points.last(), self.tool != Tool::Rotate) {
                if self.tool == Tool::Scale {
                    c.fill(Rect::new(x as i32 - 5, y as i32 - 5, 11, 11), color);
                } else {
                    c.disc(x as i32, y as i32, 6, color);
                }
            }
            gizmo.lines.push((axis, points));
        }
        if self.tool != Tool::Rotate {
            c.fill(Rect::new(centre.x as i32 - 6, centre.y as i32 - 6, 13, 13), EDGE);
            c.fill(Rect::new(centre.x as i32 - 5, centre.y as i32 - 5, 11, 11), 0xFFE14D);
        }
        self.gizmo = gizmo;
    }

    /// Unity's corner compass: click an axis to look along it.
    fn draw_compass(&mut self, c: &mut Canvas, area: Rect) {
        let view = self.scene_ref().camera.view(area);
        let (cx, cy) = (area.right() - 54, area.y + 54);
        if !self.engine {
            c.disc(cx, cy, 47, 0x1E3050);
            c.disc(cx, cy, 46, 0x080D1A);
            self.zone(Rect::new(cx - 47, cy - 47, 95, 95), Hit::Nothing);
        }
        let mut ends: Vec<(f32, usize, bool, i32, i32)> = Vec::new();
        for (axis, &dir) in AXES.iter().enumerate() {
            for positive in [true, false] {
                let d = dir * if positive { 1.0 } else { -1.0 };
                let (x, y) = (d.dot(view.right) * 32.0, -d.dot(view.up) * 32.0);
                ends.push((d.dot(view.back), axis, positive, cx + x as i32, cy + y as i32));
            }
        }
        ends.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, axis, positive, x, y) in ends {
            let hit = Hit::Axis(axis, positive);
            let color = if self.hover == hit { BRIGHT } else { AXIS[axis] };
            if positive {
                c.line((cx as f32, cy as f32), (x as f32, y as f32), 2, color);
                c.disc(x, y, 8, color);
                c.glyph(x - 4, y - 8, ['x', 'y', 'z'][axis], EDGE);
            } else {
                c.disc(x, y, 5, crate::scene::shade(color, 0.5));
            }
            self.zone(Rect::new(x - 8, y - 8, 17, 17), hit);
        }
    }

    // ── Panels ───────────────────────────────────────────────────────────

    fn draw_hierarchy(&mut self, c: &mut Canvas, area: Rect) {
        let inner = self.panel(c, area, "层级", self.focus() == Focus::Scene && !self.editor_in_view);
        c.clip_to(inner);
        let rows = (inner.h / LINE) as usize;
        let total = self.scene_ref().nodes.len();
        self.hierarchy_scroll = self.hierarchy_scroll.min(total.saturating_sub(rows));
        for (line, i) in (self.hierarchy_scroll..total).take(rows + 1).enumerate() {
            let r = row(inner, line);
            let node = &self.scene_ref().nodes[i];
            let hit = Hit::SceneNode(i);
            let selected = node.selected;
            if selected || self.hover == hit {
                c.fill(r, if selected { SELECT } else { HOVER });
            }
            c.disc(r.x + 12, r.y + 9, 4, node.color);
            c.label(r.x + 24, r.y + 1, r.w - 34, &node.label, if selected { BRIGHT } else { TEXT });
            self.zone(r.and(inner), hit);
        }
        scrollbar(c, inner, self.hierarchy_scroll, rows, total);
    }

    fn draw_inspector(&mut self, c: &mut Canvas, area: Rect) {
        let inner = self.panel(c, area, "检视", false);
        c.clip_to(inner);
        let mut sheet = Sheet { x: inner.x + 10, y: inner.y + 8, w: inner.w - 20 };
        let files = self.files_in_view || self.editor_in_view || self.focus() == Focus::Files;
        match self.file.filter(|_| files) {
            Some(file) => self.inspect_file(c, &mut sheet, file),
            None if files => {
                let s = self.store.graph();
                sheet.title(c, "文件图");
                sheet.pair(c, "节点", &s.node_count().to_string());
                sheet.pair(c, "边", &s.edge_count().to_string());
                sheet.pair(c, "内容", &size_text(self.store.content_bytes()));
                sheet.pair(c, "账本", &hex(&self.store.head()[..6]));
            }
            None => self.inspect_system(c, &mut sheet),
        }
    }

    fn inspect_system(&mut self, c: &mut Canvas, sheet: &mut Sheet) {
        let selected: Vec<usize> = self.scene_ref().selected().collect();
        let Some(&first) = selected.first() else {
            sheet.title(c, "系统图");
            sheet.pair(c, "节点", &self.system.len().to_string());
            sheet.pair(c, "边", &self.system_edges.len().to_string());
            return;
        };
        match self.system.get(first) {
            None => sheet.title(c, "终端"),
            Some(_) if selected.len() > 1 => {
                sheet.title(c, &format!("已选 {} 个节点", selected.len()));
            }
            Some(node) => {
                sheet.title(c, &node.name);
                sheet.pair(c, "插件", &node.plugin);
                sheet.pair(c, "类型", node.kind);
                sheet.pair(c, "状态", node.state);
                sheet.pair(c, "信号", &node.signals.to_string());
                sheet.pair(c, "地址", &format!("{:#x}", node.vector));
            }
        }
        if self.system.get(first).is_some() {
            sheet.y += 6;
            c.text(sheet.x, sheet.y + 1, "颜色", DIM);
            for color in 0..4u8 {
                let r = Rect::new(sheet.x + 56 + i32::from(color) * 28, sheet.y, 22, 18);
                c.fill(r, self.palette[color as usize]);
                if self.colors.get(first) == Some(&color) {
                    c.frame(Rect::new(r.x - 2, r.y - 2, r.w + 4, r.h + 4), BRIGHT);
                }
                self.zone(r, Hit::Color(color));
            }
            sheet.y += LINE + 8;
        }
        if selected.len() == 1 && self.system.get(first).is_some() {
            for (title, out) in [("出边", true), ("入边", false)] {
                let ends: Vec<(usize, &'static str)> = self
                    .system_edges
                    .iter()
                    .filter(|e| if out { e.from == first } else { e.to == first })
                    .map(|e| (if out { e.to } else { e.from }, e.kind))
                    .collect();
                if ends.is_empty() {
                    continue;
                }
                sheet.heading(c, &format!("{title} {}", ends.len()));
                for (other, kind) in ends.into_iter().take(9) {
                    let r = Rect::new(sheet.x, sheet.y, sheet.w, LINE);
                    let hit = Hit::SceneNode(other);
                    if self.hover == hit {
                        c.fill(r, HOVER);
                    }
                    c.text(r.x, r.y + 1, kind, DIM);
                    let name = self.system.get(other).map_or("", |n| &n.name);
                    c.label(r.x + 72, r.y + 1, r.w - 72, name, TEXT);
                    self.zone(r, hit);
                    sheet.y += LINE;
                }
                sheet.y += 6;
            }
        }
    }

    fn inspect_file(&mut self, c: &mut Canvas, sheet: &mut Sheet, file: NodeKey) {
        let store = &self.store;
        sheet.title(c, store.name(file));
        sheet.pair(c, "位置", &store.path(file));
        if store.kind(file) == Some(NodeKind::Folder) {
            sheet.pair(c, "包含", &format!("{} 项", store.children(file).len()));
            return;
        }
        let versions = store.versions(file);
        if let Some(current) = versions.first() {
            sheet.pair(c, "大小", &size_text(current.size));
            sheet.pair(c, "修改", &date_time(current.time));
        }
        if let Some(data) = store.read(file) {
            sheet.pair(c, "SHA256", &hex(&gos_files::digest(data)[..8]));
        }
        use gos_files::Relation::{Refers, Tagged};
        let names = |keys: Vec<NodeKey>| -> Vec<(NodeKey, String)> {
            keys.into_iter().map(|k| (k, store.name(k).to_string())).collect()
        };
        let tags = names(store.graph().targets(file, Tagged).collect());
        let refers = names(store.graph().targets(file, Refers).collect());
        let referred = names(store.graph().sources(file, Refers).collect());
        if !tags.is_empty() {
            sheet.heading(c, "标签（点击移除）");
            let mut x = sheet.x;
            for (tag, name) in tags {
                if x + text_width(&name) + 16 > sheet.x + sheet.w {
                    x = sheet.x;
                    sheet.y += 23;
                }
                x = self.button(c, x, sheet.y, &name, Hit::Untag(tag), false);
            }
            sheet.y += 28;
        }
        for (title, list) in [("引用", refers), ("被引用", referred)] {
            if !list.is_empty() {
                sheet.heading(c, title);
                for (key, name) in list.into_iter().take(5) {
                    self.link(c, sheet, &name, "", Hit::Entry(key));
                }
                sheet.y += 6;
            }
        }
        sheet.heading(c, &format!("历史版本 {}（点击还原）", versions.len()));
        for (i, v) in versions.iter().take(12).enumerate() {
            let hit = if i == 0 { Hit::Nothing } else { Hit::Restore(v.key) };
            self.link(c, sheet, &format!("v{} {}", v.number, v.reason), &date_time(v.time)[..], hit);
        }
    }

    fn link(&mut self, c: &mut Canvas, sheet: &mut Sheet, left: &str, right: &str, hit: Hit) {
        let r = Rect::new(sheet.x, sheet.y, sheet.w, LINE);
        if hit != Hit::Nothing && self.hover == hit {
            c.fill(r, HOVER);
        }
        // `05-03 14:20` is enough beside a name.
        let right = right.get(5..).unwrap_or(right);
        let w = text_width(right);
        c.label(r.x, r.y + 1, r.w - w - 8, left, TEXT);
        c.text(r.right() - w, r.y + 1, right, DIM);
        self.zone(r, hit);
        sheet.y += LINE;
    }

    fn draw_project(&mut self, c: &mut Canvas, area: Rect) {
        let title = if self.search.is_empty() {
            format!("项目  {}", self.store.path(self.folder))
        } else {
            format!("项目  搜索“{}”", self.search)
        };
        let mut inner = self.panel(c, area, &title, self.focus() == Focus::Files);
        let mut x = area.right() - 6;
        for (name, command) in [
            ("清空回收站", Command::EmptyTrash),
            ("搜索", Command::Search),
            ("新建文件夹", Command::NewFolder),
            ("新建文件", Command::NewFile),
        ] {
            x -= text_width(name) + 19;
            self.button(c, x, area.y + 2, name, Hit::Do(command), false);
        }

        let tree = inner.take_left(200);
        c.clip_to(tree);
        let mut folders = Vec::new();
        self.collect_folders(ROOT, 0, &mut folders);
        // Keep the open folder in sight.
        let rows = (tree.h / LINE) as usize;
        let at = folders.iter().position(|f| f.0 == self.folder).unwrap_or(0);
        let skip = (at + 1).saturating_sub(rows);
        for (line, &(folder, depth)) in folders.iter().skip(skip).take(rows + 1).enumerate() {
            let r = row(tree, line);
            let hit = Hit::Folder(folder);
            if folder == self.folder || self.hover == hit {
                c.fill(r, if folder == self.folder { SELECT } else { HOVER });
            }
            let x = r.x + 10 + depth * 14;
            folder_icon(c, x, r.y + 3, folder == TRASH);
            let name = if folder == ROOT { "文件" } else { self.store.name(folder) };
            c.label(x + 20, r.y + 1, r.right() - x - 24, name, TEXT);
            self.zone(r.and(tree), hit);
        }

        let mut list = inner;
        c.clip_to(list);
        c.fill(Rect::new(list.x, list.y, 1, list.h), EDGE);
        self.zone(list, Hit::EntryArea);
        let titles = list.take_top(LINE);
        let columns = [list.x + 10, list.x + 380, list.x + 470, list.x + 540, list.x + 690];
        for (x, title) in columns.into_iter().zip(["名称", "大小", "版本", "修改时间", "标签"]) {
            c.text(x, titles.y + 1, title, DIM);
        }
        c.clip_to(list);
        let entries = self.entries();
        let rows = self.entry_rows();
        self.entries_scroll = self.entries_scroll.min(entries.len().saturating_sub(rows));
        for (line, &key) in entries.iter().skip(self.entries_scroll).take(rows + 1).enumerate() {
            let r = row(list, line);
            let hit = Hit::Entry(key);
            let selected = self.file == Some(key);
            if selected || self.hover == hit {
                c.fill(r, if selected { SELECT } else { HOVER });
            }
            let store = &self.store;
            let y = r.y + 1;
            let folder = store.kind(key) == Some(NodeKind::Folder);
            if folder {
                folder_icon(c, columns[0], r.y + 3, key == TRASH);
                let n = store.children(key).len();
                c.text(columns[1], y, &format!("{n} 项"), DIM);
            } else {
                file_icon(c, columns[0], r.y + 2);
                if let Some(v) = store.versions(key).first() {
                    c.text(columns[1], y, &size_text(v.size), DIM);
                    c.text(columns[2], y, &format!("v{}", v.number), DIM);
                    c.text(columns[3], y, &date_time(v.time), DIM);
                }
            }
            let name = if self.search.is_empty() { store.name(key).to_string() } else { store.path(key) };
            c.label(columns[0] + 20, y, columns[1] - columns[0] - 30, &name, if selected { BRIGHT } else { TEXT });
            let tags: Vec<&str> = store.tags(key).collect();
            c.label(columns[4], y, r.right() - columns[4] - 12, &tags.join(" "), 0x58C26B);
            self.zone(r.and(list), hit);
        }
        if entries.is_empty() {
            let text = if self.search.is_empty() { "空文件夹：Ctrl+N 新建文件" } else { "没有匹配的文件" };
            c.text(columns[0], list.y + 4, text, DIM);
        }
        scrollbar(c, list, self.entries_scroll, rows, entries.len());
    }

    fn collect_folders(&self, folder: NodeKey, depth: i32, out: &mut Vec<(NodeKey, i32)>) {
        out.push((folder, depth));
        if folder == TRASH {
            return;
        }
        for child in self.store.children(folder) {
            if self.store.kind(child) == Some(NodeKind::Folder) {
                self.collect_folders(child, depth + 1, out);
            }
        }
    }

    // ── Editor ───────────────────────────────────────────────────────────

    fn draw_editor(&mut self, c: &mut Canvas, area: Rect, ime: &Engine) {
        c.fill(area, 0x181A21);
        self.zone(area, Hit::Text);
        let mut text = area;
        let footer = text.take_bottom(20);
        text.take_top(4);
        let gutter = text.take_left(48);
        self.text_area = text;
        let Some(doc) = self.docs.get_mut(self.doc) else { return };

        let lines = doc.buffer.lines().len();
        if let (Some(language), true) = (doc.language, doc.colored != Some(doc.buffer.revision())) {
            let mut open = false;
            doc.colors = doc.buffer.lines().iter().map(|l| language.highlight(l, &mut open)).collect();
            doc.colored = Some(doc.buffer.revision());
        }
        doc.scroll = doc.scroll.min(lines - 1);
        let doc = &self.docs[self.doc];
        let shift = self.text_shift(doc);
        let caret = doc.buffer.caret();
        let (from, to) = doc.buffer.selection();
        let focused = self.focus() == Focus::Editor;
        let hits = if self.find.is_empty() || !matches!(&self.field, Some(f) if f.kind == FieldKind::Find) {
            Vec::new()
        } else {
            doc.buffer.matches(&self.find)
        };
        let found = self.find.chars().count();
        let mut caret_at = (text.x, text.y);
        for (line, i) in (doc.scroll..lines).take((text.h / LINE) as usize + 1).enumerate() {
            let y = text.y + line as i32 * LINE;
            c.clip_to(gutter.and(area));
            let number = (i + 1).to_string();
            let color = if i == caret.line { TEXT } else { 0x4E5564 };
            c.text(gutter.right() - 10 - text_width(&number), y + 1, &number, color);
            c.clip_to(text);
            if i == caret.line {
                c.fill(Rect::new(text.x, y, text.w, LINE), 0x1F222B);
            }
            let mut x = text.x - shift;
            let content = &doc.buffer.lines()[i];
            for (col, ch) in content.chars().enumerate() {
                if (i, col) == (caret.line, caret.col) {
                    caret_at = (x, y);
                }
                let pos = gos_edit::Pos::new(i, col);
                let w = 8 * gos_edit::width(ch) as i32;
                if from <= pos && pos < to {
                    c.fill(Rect::new(x, y, w, LINE), if focused { SELECT } else { HOVER });
                } else if hits.iter().any(|h| h.line == i && (h.col..h.col + found).contains(&col)) {
                    c.fill(Rect::new(x, y, w, LINE), 0x5A4A1E);
                }
                let kind = doc.colors.get(i).and_then(|l| l.get(col)).copied().unwrap_or(Token::Plain);
                x = c.glyph(x, y + 1, ch, token_color(kind));
            }
            if (i, content.chars().count()) == (caret.line, caret.col) {
                caret_at = (x, y);
            }
            // A selected line break shows as a short bar.
            if from.line <= i && i < to.line {
                c.fill(Rect::new(x, y, 6, LINE), SELECT);
            }
        }
        if focused && self.field.is_none() && self.ticks / 64 % 2 == 0 && caret.line >= doc.scroll {
            c.fill(Rect::new(caret_at.0, caret_at.1 + 1, 2, 16), ACCENT);
        }
        let (scroll, rows) = (doc.scroll, self.text_rows());
        scrollbar(c, text, scroll, rows, lines);

        c.clip_to(area);
        c.fill(footer, HEAD);
        let language = doc.language.map_or("纯文本", |l| l.name);
        let state = if doc.buffer.is_modified() { "未保存" } else { "已保存" };
        let info = format!("行 {} 列 {}   {language}   {lines} 行   {state}", caret.line + 1, caret.col + 1);
        c.text(footer.x + 10, footer.y + 2, &info, DIM);
        self.caret_at = (caret_at.0, caret_at.1 + LINE);
        if !ime.is_composing() {
            self.draw_offers(c, area);
        }
    }

    fn draw_offers(&mut self, c: &mut Canvas, area: Rect) {
        if self.offers.is_empty() {
            return;
        }
        let r = popup(self.caret_at, 380, self.offers.len() as i32 * LINE + 8, area);
        c.fill(r, HEAD);
        c.frame(r, EDGE);
        for i in 0..self.offers.len() {
            let offer = self.offers[i];
            let line = Rect::new(r.x + 2, r.y + 4 + i as i32 * LINE, r.w - 4, LINE);
            if i == self.offer {
                c.fill(line, SELECT);
            }
            let x = c.text(line.x + 6, line.y + 1, offer.trigger, BRIGHT);
            c.label(x + 12, line.y + 1, line.right() - x - 56, offer.label, DIM);
            if i == self.offer {
                c.text(line.right() - 30, line.y + 1, "Tab", TEXT);
            }
            self.zone(line, Hit::Template(i));
        }
    }

    // ── Overlays ─────────────────────────────────────────────────────────

    fn draw_console(&mut self, c: &mut Canvas, cells: &[u16]) {
        let (w, h) = (CONSOLE_COLS as i32 * 8 + 16, CONSOLE_ROWS as i32 * 16 + 12);
        let mut r = Rect::new((W as i32 - w) / 2, self.areas().status.y - 2 - h - TAB, w, h + TAB);
        self.zone(r, Hit::ConsoleBody);
        c.fill(r, VGA[0]);
        c.frame(Rect::new(r.x - 1, r.y - 1, r.w + 2, r.h + 2), if self.focus() == Focus::Shell { ACCENT } else { EDGE });
        let head = r.take_top(TAB);
        c.fill(head, HEAD);
        c.text(head.x + 8, head.y + 4, "终端", TEXT);
        self.button(c, head.right() - 28, head.y + 2, "x", Hit::Do(Command::ToggleConsole), false);
        let (x0, y0) = (r.x + 8, r.y + 6);
        for (i, &cell) in cells.iter().take(CONSOLE_COLS * CONSOLE_ROWS).enumerate() {
            let (x, y) = (x0 + (i % CONSOLE_COLS) as i32 * 8, y0 + (i / CONSOLE_COLS) as i32 * 16);
            let (ch, front, back) = ((cell & 0xFF) as u8, (cell >> 8 & 15) as usize, (cell >> 12 & 7) as usize);
            if back != 0 {
                c.fill(Rect::new(x, y, 8, 16), VGA[back]);
            }
            match ch {
                0 | b' ' => {}
                0x21..=0x7E => drop(c.glyph(x, y, ch as char, VGA[front])),
                _ => vga_symbol(c, x, y, ch, VGA[front]),
            }
        }
    }

    fn draw_field(&mut self, c: &mut Canvas, status: Rect) {
        if let Some(text) = self.command_typed().filter(|_| !self.engine) {
            // Typed straight into the bar.
            let entry = Rect::new(50, status.y + 4, W as i32 - 50 - 8 - 5 * 98 - 12, 28);
            c.clip_to(entry);
            let end = c.text(entry.x - (text_width(text) - entry.w + 12).max(0), status.y + 10, text, 0xD0E8FF);
            if self.ticks / 64 % 2 == 0 {
                c.text(end, status.y + 10, "_", CYAN);
            }
            c.clip_to(SCREEN);
            self.caret_at = (end, status.y - 60);
            self.zone(entry, Hit::Nothing);
            return;
        }
        let Some(field) = &self.field else { return };
        let title = match field.kind {
            FieldKind::Command => "命令",
            FieldKind::Search => "搜索文件名、标签和内容",
            FieldKind::NewFile => "新文件名",
            FieldKind::NewFolder => "新文件夹名",
            FieldKind::Rename(_) => "重命名为",
            FieldKind::Tag(_) => "标签名（已有则移除）",
            FieldKind::Refer(_) => "引用文件的路径（已有则取消）",
            FieldKind::Find => "查找",
            FieldKind::Replace => "全部替换为",
        };
        let y = if self.engine && self.project && field.kind != FieldKind::Command { self.areas().project.y } else { status.y };
        let r = Rect::new(W as i32 / 2 - 260, y - 34, 520, 30);
        c.fill(r, HEAD);
        c.frame(r, ACCENT);
        let x = c.text(r.x + 10, r.y + 7, title, DIM) + 10;
        let entry = Rect::new(x, r.y + 4, r.right() - x - 6, 22);
        c.fill(entry, FIELD);
        c.clip_to(entry);
        // Show the end when the text is longer than the field.
        let w = text_width(&field.text);
        let end = c.text(entry.x + 6 - (w - entry.w + 20).max(0), entry.y + 3, &field.text, BRIGHT);
        if self.ticks / 64 % 2 == 0 {
            c.fill(Rect::new(end, entry.y + 3, 2, 16), ACCENT);
        }
        c.clip_to(SCREEN);
        self.caret_at = (end, r.y - 60);
        self.zone(r, Hit::Nothing);
    }

    fn draw_menu(&mut self, c: &mut Canvas) {
        let Some(menu) = &self.menu else { return };
        let items = menu.items.clone();
        let r = popup((menu.x, menu.y), 180, items.len() as i32 * 22 + 8, SCREEN);
        c.fill(r, HEAD);
        c.frame(r, EDGE);
        for (i, (name, _)) in items.iter().enumerate() {
            let line = Rect::new(r.x + 2, r.y + 4 + i as i32 * 22, r.w - 4, 22);
            let hit = Hit::MenuItem(i);
            if self.hover == hit {
                c.fill(line, SELECT);
            }
            c.text(line.x + 10, line.y + 3, name, TEXT);
            self.zone(line, hit);
        }
    }

    /// Letters being composed and the candidates, at the caret.
    fn draw_ime(&mut self, c: &mut Canvas, ime: &Engine) {
        if !ime.is_composing() {
            return;
        }
        let (chosen, letters) = ime.preedit();
        let preedit = format!("{chosen}{letters}");
        let (page, pages) = ime.pages();
        let mut entries: Vec<String> = Vec::new();
        for (i, candidate) in ime.page().iter().enumerate() {
            entries.push(format!("{}{}", i + 1, candidate.text));
        }
        let w = entries.iter().map(|e| text_width(e) + 14).sum::<i32>().max(text_width(&preedit) + 60) + 12;
        let at = if self.focus == Focus::Shell { (W as i32 / 2 - 200, 200) } else { self.caret_at };
        let r = popup(at, w, 48, SCREEN);
        c.fill(r, 0xF2F4F8);
        c.frame(r, ACCENT);
        c.text(r.x + 8, r.y + 4, &preedit, 0x2A4E78);
        let pages = format!("{}/{}", page + 1, pages.max(1));
        c.text(r.right() - 8 - text_width(&pages), r.y + 4, &pages, 0x8A93A3);
        let mut x = r.x + 6;
        for (i, entry) in entries.iter().enumerate() {
            let on = i == ime.highlighted();
            let cell = Rect::new(x, r.y + 24, text_width(entry) + 12, 20);
            if on {
                c.fill(cell, ACCENT);
            }
            c.text(x + 6, r.y + 26, entry, if on { BRIGHT } else { 0x20242C });
            x = cell.right() + 2;
        }
    }

    fn draw_cursor(&self, c: &mut Canvas) {
        let (x, y) = (self.x as i32, self.y as i32);
        if self.hover == Hit::Text && self.menu.is_none() {
            c.fill(Rect::new(x, y - 8, 1, 16), BRIGHT);
            c.fill(Rect::new(x - 2, y - 8, 5, 1), BRIGHT);
            c.fill(Rect::new(x - 2, y + 8, 5, 1), BRIGHT);
            return;
        }
        const ARROW: [&[u8]; 16] = [
            b"#", b"##", b"#.#", b"#..#", b"#...#", b"#....#", b"#.....#", b"#......#", b"#.......#", b"#........#",
            b"#.....####", b"#..#..#", b"#.# #..#", b"##  #..#", b"#    #..#", b"     ##",
        ];
        for (dy, line) in ARROW.iter().enumerate() {
            for (dx, &p) in line.iter().enumerate() {
                match p {
                    b'#' => c.dot(x + dx as i32, y + dy as i32, 0x000000),
                    b'.' => c.dot(x + dx as i32, y + dy as i32, BRIGHT),
                    _ => {}
                }
            }
        }
    }
}

/// A running column of labelled values.
struct Sheet {
    x: i32,
    y: i32,
    w: i32,
}

impl Sheet {
    fn title(&mut self, c: &mut Canvas, text: &str) {
        c.label(self.x, self.y, self.w, text, BRIGHT);
        self.y += LINE + 6;
    }

    fn heading(&mut self, c: &mut Canvas, text: &str) {
        self.y += 6;
        c.text(self.x, self.y, text, ACCENT);
        self.y += LINE + 2;
    }

    fn pair(&mut self, c: &mut Canvas, name: &str, value: &str) {
        c.text(self.x, self.y, name, DIM);
        c.label(self.x + 56, self.y, self.w - 56, value, TEXT);
        self.y += LINE;
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A rectangle below `at` that stays inside `area`.
fn popup(at: (i32, i32), w: i32, h: i32, area: Rect) -> Rect {
    let x = at.0.min(area.right() - w).max(area.x);
    let y = if at.1 + h > area.bottom() { (at.1 - h - LINE).max(area.y) } else { at.1 };
    Rect::new(x, y, w, h)
}

fn scrollbar(c: &mut Canvas, area: Rect, first: usize, rows: usize, total: usize) {
    if total > rows {
        let h = (area.h * rows as i32 / total as i32).max(16);
        let y = area.y + (area.h - h) * first as i32 / (total - rows).max(1) as i32;
        c.fill(Rect::new(area.right() - 6, y.min(area.bottom() - h), 4, h), 0x4A5060);
    }
}

fn token_color(kind: Token) -> u32 {
    match kind {
        Token::Plain => 0xD4D8E0,
        Token::Keyword => 0xC792EA,
        Token::Type => 0x6BC7E8,
        Token::Number => 0xF0A35E,
        Token::Text => 0x9CCC65,
        Token::Comment => 0x6B7688,
        Token::Heading => 0xFFCC44,
    }
}

fn folder_icon(c: &mut Canvas, x: i32, y: i32, trash: bool) {
    let color = if trash { 0x8A909C } else { 0xE0B040 };
    c.fill(Rect::new(x, y, 6, 3), color);
    c.fill(Rect::new(x, y + 2, 14, 10), color);
}

fn file_icon(c: &mut Canvas, x: i32, y: i32) {
    c.fill(Rect::new(x + 1, y, 11, 14), 0xC8D2E0);
    for i in 0..3 {
        c.fill(Rect::new(x + 3, y + 3 + i * 3, 7, 1), 0x6A7688);
    }
}

/// The box and block characters of the VGA font.
pub(crate) fn vga_symbol(c: &mut Canvas, x: i32, y: i32, ch: u8, color: u32) {
    let (left, right, up, down) = match ch {
        0xC4 | 0xCD => (true, true, false, false),
        0xB3 | 0xBA => (false, false, true, true),
        0xDA | 0xC9 => (false, true, false, true),
        0xBF | 0xBB => (true, false, false, true),
        0xC0 | 0xC8 => (false, true, true, false),
        0xD9 | 0xBC => (true, false, true, false),
        0xC3 | 0xCC => (false, true, true, true),
        0xB4 | 0xB9 => (true, false, true, true),
        0xC2 | 0xCB => (true, true, false, true),
        0xC1 | 0xCA => (true, true, true, false),
        0xC5 | 0xCE => (true, true, true, true),
        0xDB => return c.fill(Rect::new(x, y, 8, 16), color),
        0xB0..=0xB2 => return c.fill(Rect::new(x, y, 8, 16), crate::scene::shade(color, 0.4)),
        _ => return c.fill(Rect::new(x + 3, y + 7, 2, 2), color),
    };
    for (on, r) in [
        (left, Rect::new(x, y + 7, 5, 1)),
        (right, Rect::new(x + 4, y + 7, 4, 1)),
        (up, Rect::new(x + 4, y, 1, 8)),
        (down, Rect::new(x + 4, y + 7, 1, 9)),
    ] {
        if on {
            c.fill(r, color);
        }
    }
}

/// What tests need to find things on screen.
#[doc(hidden)]
impl Desk {
    /// Middle of the latest drawn control or row with this text.
    pub fn place_of(&self, text: &str) -> Option<(f32, f32)> {
        let named = |hit: Hit| match hit {
            Hit::Folder(k) | Hit::Entry(k) => self.store.name(k) == text,
            Hit::SceneNode(i) => self.scene_ref().nodes[i].label == text,
            Hit::MenuItem(i) => self.menu.as_ref().is_some_and(|m| m.items[i].0 == text),
            Hit::AppWindow(i) => self.apps.window_name(i) == Some(text),
            Hit::Doc(i) => {
                let doc = &self.docs[i];
                let mark = if doc.buffer.is_modified() { "*" } else { "" };
                format!("{}{mark}", self.store.name(doc.file)) == text
            }
            Hit::Restore(v) => {
                let versions = self.file.map_or(Vec::new(), |f| self.store.versions(f));
                versions.iter().any(|i| i.key == v && format!("v{} {}", i.number, i.reason) == text)
            }
            Hit::Do(Command::PowerOff) => text == "关机",
            Hit::Do(Command::ToggleEngine) => text == if self.engine { "返回桌面" } else { "Engine" },
            Hit::Do(Command::EmptyTrash) => text == "清空回收站",
            Hit::Do(Command::ToggleConsole) => text == "终端 `",
            Hit::Do(Command::Programs) => text == "Programs",
            Hit::Program(i) => self.programs_shown().is_some_and(|l| l[i] == text),
            _ => false,
        };
        let (r, _) = self.zones.iter().rev().find(|(_, hit)| named(*hit))?;
        Some((r.x as f32 + 30.0f32.min(r.w as f32 / 2.0), r.y as f32 + r.h as f32 / 2.0))
    }

    pub fn swatch(&self, color: u8) -> Option<(f32, f32)> {
        let (r, _) = self.zones.iter().find(|z| z.1 == Hit::Color(color))?;
        Some((r.x as f32 + 5.0, r.y as f32 + 5.0))
    }

    pub fn node_on_screen(&self, label: &str) -> Option<(f32, f32)> {
        let node = self.scene_ref().nodes.iter().find(|n| n.label == label)?;
        node.shown.map(|(x, y, _)| (x, y))
    }

    pub fn selection(&self) -> Vec<&str> {
        self.scene_ref().selected().map(|i| self.scene_ref().nodes[i].label.as_str()).collect()
    }

    /// Eye position and view direction.
    pub fn camera_state(&self) -> ([f32; 3], [f32; 3]) {
        let camera = &self.scene_ref().camera;
        let (eye, back) = (camera.eye(), camera.view(SCREEN).back);
        ([eye.x, eye.y, eye.z], [-back.x, -back.y, -back.z])
    }

    pub fn console_shown(&self) -> bool {
        self.console
    }

    /// A point of an orbit ring with nothing in front of it.
    pub fn ring_on_screen(&self, axis: usize) -> Option<(f32, f32)> {
        let view = self.scene_ref().camera.view(self.view_area());
        let clear = |&(x, y): &(f32, f32)| {
            self.zone_at(x, y) == Hit::View && self.scene_ref().pick(x, y).is_none() && self.ring_at(x, y) == Some(axis)
        };
        self.orbit_ring(axis).map(|p| view.project(p)).map(|p| (p.x, p.y)).find(clear)
    }

    /// The middle of an edge with nothing in front of it.
    pub fn edge_on_screen(&self) -> Option<(f32, f32)> {
        let scene = self.scene_ref();
        let middle = |&(a, b, _): &(usize, usize, [u32; 2])| {
            let (a, b) = (scene.nodes[a].shown?, scene.nodes[b].shown?);
            Some(((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0))
        };
        scene.edges.iter().filter_map(middle).find(|&(x, y)| scene.pick(x, y).is_none())
    }

    pub fn edge_shown(&self) -> bool {
        self.picked_edge.is_some()
    }

    pub fn engine_shown(&self) -> bool {
        self.engine
    }

    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }
}
