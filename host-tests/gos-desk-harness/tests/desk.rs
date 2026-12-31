//! Drives the desktop as a person would.  With `GOS_DESK_SHOTS=<dir>` the
//! screens are also written there as PPM images.

use gos_compat::{Kind, Terminal};
use gos_desk::{App, Desk, Focus, Info, Input, Program, Request, SystemEdge, SystemNode, PIXELS};
use gos_files::{NodeKind, Store, ROOT, TRASH};
use gos_ime::Engine;
use gos_protocol::keys::{self, Key, KeyPress, Named, ALT, CTRL, SHIFT};

const CLOCK: u64 = 1_798_380_300; // 2026-12-27 14:05

struct User {
    desk: Desk,
    ime: Engine,
    pixels: Vec<u32>,
    depth: Vec<f32>,
    console: Vec<u16>,
    ticks: u64,
    held: u16,
    requests: Vec<Request>,
    at: (f32, f32),
    drawn: usize,
    apps: Vec<Started>,
}

/// A program as the kernel would run it: an echo.
struct Started {
    session: u32,
    line: Vec<String>,
    ended: Option<i32>,
    terminal: Terminal,
}

const LEFT: u8 = 1;
const RIGHT: u8 = 2;
const MIDDLE: u8 = 4;

impl User {
    /// In the engine layout, where most tests happen.
    fn new(store: Store) -> Self {
        let mut user = Self::desktop(store);
        user.ctrl('e');
        user.idle(2);
        user
    }

    /// As the system starts.
    fn desktop(store: Store) -> Self {
        let mut desk = Desk::new(store);
        let (nodes, edges) = kernel_graph();
        desk.set_system(nodes, edges);
        let banner = b"GOS v0.2  graph shell ready";
        let mut console = vec![0x0720u16; 2000];
        for (i, &b) in banner.iter().enumerate() {
            console[80 + i] = 0x0B00 | u16::from(b);
        }
        let mut user = User {
            desk,
            ime: Engine::default(),
            pixels: vec![0; PIXELS],
            depth: vec![0.0; PIXELS],
            console,
            ticks: 0,
            held: 0,
            requests: vec![],
            at: (640.0, 360.0),
            drawn: 0,
            apps: vec![],
        };
        user.idle(2);
        user
    }

    fn step(&mut self, dx: f32, dy: f32, wheel: i32, buttons: u8, keys: &[KeyPress]) {
        self.ticks += 2;
        keys.iter().for_each(|&key| self.desk.press(key, self.held));
        let requests = self.desk.take_requests();
        self.carry_out(requests);
        let apps: Vec<App> = self
            .apps
            .iter()
            .map(|a| App { session: a.session, name: a.line[0].rsplit('/').next().unwrap(), ended: a.ended, screen: &a.terminal.screen })
            .collect();
        let input = Input {
            dx,
            dy,
            wheel,
            buttons,
            held: self.held,
            ticks: self.ticks,
            clock: CLOCK,
            ime: &self.ime,
            console: &self.console,
            apps: &apps,
            info: Info { heap: (2 << 20, 8 << 20), disk: Some((120_000, 8 << 20)) },
        };
        let (drew, requests) = self.desk.frame(&input, &mut self.pixels, &mut self.depth);
        self.drawn += usize::from(drew);
        self.carry_out(requests);
    }

    fn carry_out(&mut self, requests: Vec<Request>) {
        for request in requests {
            match request {
                Request::ToggleIme => {
                    let on = !self.ime.chinese();
                    self.ime.set_chinese(on);
                }
                Request::CancelIme => self.ime.clear(),
                Request::FindPrograms => {
                    let program = |path: &str, kind| Program { path: path.into(), kind };
                    let shared = [program("/apps/calc.exe", Kind::Windows), program("/apps/busybox", Kind::Linux)];
                    self.desk.set_programs(shared.into());
                }
                Request::Run(ref line) => {
                    let session = self.apps.last().map_or(7, |a| a.session + 1);
                    let mut terminal = Terminal::new();
                    terminal.write(format!("{}\r\n", line.join(" ")).as_bytes());
                    self.apps.push(Started { session, line: line.clone(), ended: None, terminal });
                    self.desk.show_app(session, &line[0]);
                }
                Request::CloseApp(session) => self.apps.retain(|a| a.session != session),
                Request::AppKey(session, press) => {
                    if let Some(a) = self.apps.iter_mut().find(|a| a.session == session) {
                        a.terminal.press(press);
                    }
                }
                Request::PasteApp(session, ref text) => {
                    if let Some(a) = self.apps.iter_mut().find(|a| a.session == session) {
                        a.terminal.paste(text);
                    }
                }
                _ => {}
            }
            self.requests.push(request);
        }
    }

    fn idle(&mut self, frames: usize) {
        for _ in 0..frames {
            self.step(0.0, 0.0, 0, 0, &[]);
        }
    }

    fn go(&mut self, x: f32, y: f32, buttons: u8) {
        let (dx, dy) = (x - self.at.0, y - self.at.1);
        self.at = (x, y);
        self.step(dx, dy, 0, buttons, &[]);
        self.step(0.0, 0.0, 0, buttons, &[]);
    }

    fn click(&mut self, (x, y): (f32, f32), button: u8) {
        self.go(x, y, 0);
        self.step(0.0, 0.0, 0, button, &[]);
        self.step(0.0, 0.0, 0, 0, &[]);
    }

    fn drag(&mut self, from: (f32, f32), to: (f32, f32), button: u8) {
        self.go(from.0, from.1, 0);
        self.go(from.0, from.1, button);
        for i in 1..=8 {
            let t = i as f32 / 8.0;
            self.go(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t, button);
        }
        self.go(to.0, to.1, 0);
        if button != LEFT || self.held & ALT != 0 {
            // Camera drags hold the cursor in place.
            self.at = from;
        }
    }

    fn open(&mut self, name: &str) {
        let at = self.find(name);
        self.click(at, LEFT);
        self.click(at, LEFT);
    }

    fn press(&mut self, key: Key, mods: u16) {
        self.step(0.0, 0.0, 0, 0, &[KeyPress { key, mods }]);
    }

    fn named(&mut self, key: Named) {
        self.press(Key::Named(key), 0);
    }

    fn ctrl(&mut self, c: char) {
        self.press(Key::Char(c), CTRL);
    }

    /// Type through the input method, as the kernel does.
    fn write(&mut self, text: &str) {
        for c in text.chars() {
            let key = gos_ime::Key::Char(c);
            if self.desk.text_entry() && self.ime.wants(key) {
                for c in self.ime.key(key).commit.chars().collect::<Vec<_>>() {
                    self.press(Key::Char(c), 0);
                }
                self.idle(1);
            } else if c == '\n' {
                self.named(Named::Enter);
            } else {
                self.press(Key::Char(c), 0);
            }
        }
    }

    /// Centre of the first drawn thing whose label is `text`.
    fn find(&self, text: &str) -> (f32, f32) {
        self.desk.place_of(text).unwrap_or_else(|| panic!("{text} is not on screen"))
    }

    fn shot(&mut self, name: &str) {
        self.idle(4);
        let Ok(dir) = std::env::var("GOS_DESK_SHOTS") else { return };
        let mut out = b"P6\n1280 720\n255\n".to_vec();
        out.extend(self.pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
        std::fs::write(format!("{dir}/{name}.ppm"), out).unwrap();
    }
}

fn kernel_graph() -> (Vec<SystemNode>, Vec<SystemEdge>) {
    let names = [
        "panic.entry", "serial.entry", "vga.entry", "gdt.entry", "cpuid.entry", "pit.entry", "ps2.entry", "idt.entry",
        "pmm.entry", "vmm.entry", "heap.entry", "ime.entry", "net.entry", "mouse.entry", "cypher.entry", "cuda.entry",
        "ai.entry", "shell.entry", "theme.wabi", "theme.shoji", "theme.current", "clipboard.mount", "chat.entry",
        "nim.entry", "input.focus", "scene.view", "files.store", "editor.entry",
    ];
    let nodes = names
        .iter()
        .enumerate()
        .map(|(i, n)| SystemNode {
            vector: 0x100 + i as u64,
            name: n.to_string(),
            plugin: format!("K_{}", n.split('.').next().unwrap().to_uppercase()),
            kind: "Service",
            state: "Ready",
            signals: i as u64 * 31,
        })
        .collect();
    let pairs = [
        (1, 0), (2, 0), (3, 1), (4, 1), (5, 7), (6, 7), (7, 3), (8, 1), (9, 8), (10, 9), (11, 17), (12, 10), (13, 7),
        (14, 17), (15, 16), (16, 17), (17, 2), (17, 20), (20, 18), (17, 21), (22, 16), (23, 16), (6, 24), (24, 25),
        (25, 26), (26, 27), (27, 21), (11, 24), (13, 25), (19, 20),
    ];
    let edges = pairs.iter().map(|&(from, to)| SystemEdge { from, to, kind: "Mount" }).collect();
    (nodes, edges)
}

const SOURCE: &str = "//! 图论原生：文件是节点，关系是边。\nuse gos_files::{Store, ROOT};\n\n/// 保存一个新版本。\npub fn save(store: &mut Store, text: &str) -> bool {\n    let limit = 256 * 1024; // 字节\n    if text.len() > limit {\n        return false;\n    }\n    store.write(ROOT, text.as_bytes(), \"编辑\", 0).is_ok()\n}\n";

fn sample() -> Store {
    let mut s = Store::new();
    let docs = s.create_folder(ROOT, "文档", CLOCK - 90_000).unwrap();
    let src = s.create_folder(ROOT, "源码", CLOCK - 80_000).unwrap();
    let plan = s.create_file(docs, "计划.md", "# 图论生态\n\n- 内核\n- 桌面\n".as_bytes(), CLOCK - 70_000).unwrap();
    s.write(plan, "# 图论生态\n\n- 内核\n- 桌面\n- 输入法\n".as_bytes(), "编辑", CLOCK - 60_000).unwrap();
    s.write(plan, "# 图论生态计划\n\n- 内核\n- 桌面\n- 输入法\n".as_bytes(), "编辑", CLOCK - 50_000).unwrap();
    let main = s.create_file(src, "save.rs", SOURCE.as_bytes(), CLOCK - 40_000).unwrap();
    s.create_file(src, "query.cypher", b"MATCH (n)-[r]->(m) RETURN n, m", CLOCK - 30_000).unwrap();
    s.create_file(ROOT, "说明.txt", "欢迎使用 GOS".as_bytes(), CLOCK - 20_000).unwrap();
    s.toggle_tag(plan, "重要").unwrap();
    s.toggle_tag(main, "重要").unwrap();
    s.toggle_reference(main, plan).unwrap();
    s
}

#[test]
fn starts_without_a_terminal() {
    let mut u = User::new(sample());
    assert_eq!(u.desk.focus(), Focus::Scene);
    assert!(u.desk.place_of("终端 `").is_some() && !u.desk.console_shown());
    u.shot("1-start");
    u.press(Key::Char('`'), 0);
    assert_eq!(u.desk.focus(), Focus::Shell);
    u.shot("2-console");
    u.named(Named::Escape);
    assert!(u.desk.focus() == Focus::Scene && !u.desk.console_shown());
}

#[test]
fn runs_programs_in_windows() {
    let mut store = sample();
    store.create_file(ROOT, "tool", &gos_compat::sample::linux(), CLOCK).unwrap();
    let mut u = User::desktop(store);
    let at = u.find("Programs");
    u.click(at, LEFT);
    u.idle(3);
    assert_eq!(u.desk.programs_shown().unwrap(), ["/apps/busybox", "/apps/calc.exe", "/tool"]);
    u.shot("30-programs");
    let at = u.find("/apps/calc.exe");
    u.click(at, LEFT);
    assert!(u.desk.focus() == Focus::App && u.desk.programs_shown().is_none());
    assert_eq!(u.apps[0].line, ["/apps/calc.exe"]);
    // Keys belong to the program, also those that mean something to the desktop.
    u.write("ls /");
    u.named(Named::Escape);
    u.ctrl('e');
    assert!(!u.desk.engine_shown() && u.desk.focus() == Focus::App);
    assert!(u.apps[0].terminal.screen.text().contains("ls /"));
    u.shot("31-program");
    // Leave it running, start another by name, and go back to the first.
    u.ctrl('`');
    assert!(u.desk.focus() == Focus::Scene && u.desk.app_shown().is_none() && u.apps.len() == 1);
    u.named(Named::Enter);
    u.write("run tool 'a b' c\n");
    assert_eq!(u.apps[1].line, ["tool", "a b", "c"]);
    let red = "\x1b[1;31mred\x1b[0m \x1b[44m汉字\x1b[0m ┌──┐ █▒\r\n\u{2502}x\u{2502}";
    u.apps[1].terminal.write(red.as_bytes());
    u.shot("32-second");
    u.apps[1].ended = Some(3);
    u.idle(2);
    u.shot("33-ended");
    u.named(Named::Enter);
    u.idle(1);
    assert!(u.apps.len() == 1 && u.desk.focus() == Focus::Scene);
    // The terminal of the kernel and a program's window replace each other.
    u.ctrl('`');
    assert_eq!(u.desk.app_shown(), Some(7));
    u.ctrl('`');
    // The list also leads back to a window that is open.
    let at = u.find("Programs");
    u.click(at, LEFT);
    u.idle(3);
    u.shot("34-open-windows");
    let at = u.find("calc.exe");
    u.click(at, LEFT);
    assert_eq!(u.desk.app_shown(), Some(7));
    u.press(Key::Char('w'), CTRL | SHIFT);
    u.idle(2);
    assert!(u.apps.is_empty() && u.desk.focus() == Focus::Scene);
    // A program among the files starts instead of being edited.
    let tool = u.desk.store.resolve("/tool").unwrap();
    u.desk.open_file(tool);
    u.idle(1);
    assert_eq!(u.apps[0].line, ["/tool"]);
}

/// Nodes that appear later settle inside the rings too, not off the screen.
#[test]
fn a_growing_graph_stays_in_view() {
    let mut u = User::desktop(sample());
    let (mut nodes, edges) = kernel_graph();
    for i in 0..8 {
        nodes.push(SystemNode { vector: 0x900 + i, name: format!("late.{i}"), ..nodes[0].clone() });
        u.desk.set_system(nodes.clone(), edges.clone());
        u.idle(100);
    }
    for node in &nodes {
        let (x, y) = u.desk.node_on_screen(&node.name).unwrap_or_else(|| panic!("{} is out of sight", node.name));
        assert!((200.0..1080.0).contains(&x) && (0.0..684.0).contains(&y), "{} at {x} {y}", node.name);
    }
    u.shot("28-grown");
}

/// The plain desktop: the graph alone, with a command bar.
#[test]
fn starts_on_the_plain_desktop() {
    let mut u = User::desktop(sample());
    assert!(!u.desk.engine_shown() && !u.desk.console_shown());
    assert!(u.desk.place_of("说明.txt").is_none(), "no panels");
    u.shot("20-desktop");
    // It turns by itself until someone takes hold of it.
    let start = u.desk.camera_state();
    u.idle(60);
    assert!(!near(start.0, u.desk.camera_state().0));
    u.click((60.0, 60.0), LEFT);
    let still = u.desk.camera_state();
    u.idle(60);
    assert!(near(still.0, u.desk.camera_state().0));
    let drawn = u.drawn;
    u.idle(20);
    assert_eq!(u.drawn, drawn, "nothing to draw at rest");
    // Dragging empty space turns the view about the middle; the selection stays.
    let node = u.desk.node_on_screen("shell.entry").unwrap();
    u.click(node, LEFT);
    assert_eq!(u.desk.selection(), ["shell.entry"]);
    u.shot("21-node");
    u.drag((60.0, 60.0), (200.0, 90.0), LEFT);
    assert!(!near(still.0, u.desk.camera_state().0));
    assert_eq!(u.desk.selection(), ["shell.entry"]);
    let swatch = u.desk.swatch(3).unwrap();
    u.click(swatch, LEFT);
    assert_eq!(u.desk.colors()[17], 3);
    u.click((60.0, 60.0), LEFT);
    assert!(u.desk.selection().is_empty());
    // Unity's camera: right drag looks, W flies, the wheel approaches.
    let before = u.desk.camera_state();
    u.drag((60.0, 60.0), (160.0, 60.0), RIGHT);
    let look = u.desk.camera_state();
    assert!(near(before.0, look.0) && !near(before.1, look.1));
    u.held = keys::HELD_W;
    (0..30).for_each(|_| u.step(0.0, 0.0, 0, RIGHT, &[]));
    u.held = 0;
    u.idle(60);
    assert!(dot(sub(u.desk.camera_state().0, look.0), look.1) > 1.0);
}

#[test]
fn rings_turn_about_one_axis() {
    // From the front, the green ring's nearest point is below the middle.
    for (ring, by) in [(1, (90.0, 50.0)), (0, (50.0, 90.0))] {
        let mut u = User::desktop(sample());
        u.click((60.0, 60.0), LEFT);
        let (x, y) = u.desk.ring_on_screen(ring).expect("a free point of the ring");
        let before = u.desk.camera_state();
        u.drag((x, y), (x + by.0, y + by.1), LEFT);
        let after = u.desk.camera_state();
        let same_height = (before.0[1] - after.0[1]).abs() < 1e-3;
        assert_eq!(same_height, ring == 1, "the green ring turns sideways, the red one up and down");
        assert!(!near(before.0, after.0));
    }
}

#[test]
fn plain_desktop_commands_and_files() {
    let mut u = User::desktop(sample());
    u.named(Named::Enter);
    u.write("layout\n");
    u.shot("22-command");
    u.named(Named::Enter);
    u.write("color 0 2\n");
    assert_eq!(u.desk.colors()[0], 2);
    // Files are nodes here too: make one, write, save, and return to the graph.
    u.named(Named::Tab);
    u.ctrl('n');
    u.write("a.txt\nhello");
    assert!(u.desk.focus() == Focus::Editor && !u.desk.engine_shown());
    u.ctrl('s');
    u.shot("23-editor");
    u.ctrl('w');
    let file = u.desk.store.resolve("/a.txt").unwrap();
    assert_eq!(u.desk.store.read(file).unwrap(), b"hello");
    u.idle(3);
    assert_eq!(u.desk.selection(), ["a.txt"]);
    u.shot("24-files");
    u.click((60.0, 60.0), RIGHT);
    u.shot("25-menu");
    assert!(u.desk.place_of("新建文件  Ctrl+N").is_some());
    u.named(Named::Escape);
    // The engine layout and back.
    u.click(u.find("Engine"), LEFT);
    assert!(u.desk.engine_shown() && u.desk.place_of("文档").is_some());
    u.shot("26-engine");
    u.click(u.find("返回桌面"), LEFT);
    assert!(!u.desk.engine_shown());
    // Searching needs the file panel, which belongs to the engine layout.
    u.ctrl('p');
    assert!(u.desk.engine_shown());
}

#[test]
fn an_edge_shows_its_ends() {
    let mut u = User::desktop(sample());
    u.click((60.0, 60.0), LEFT);
    let (x, y) = u.desk.edge_on_screen().expect("an edge in the open");
    u.click((x, y), LEFT);
    assert!(u.desk.edge_shown());
    u.shot("27-edge");
    u.named(Named::Escape);
    assert!(!u.desk.edge_shown());
}

#[test]
fn draws_only_when_something_changes() {
    let mut u = User::new(sample());
    u.idle(10);
    let before = u.drawn;
    u.idle(50);
    assert_eq!(u.drawn, before);
    u.go(300.0, 300.0, 0);
    assert!(u.drawn > before);
}

#[test]
fn unity_camera() {
    let mut u = User::new(sample());
    let empty = (300.0, 480.0);
    let start = u.desk.camera_state();
    // Right drag looks around: the eye stays.
    u.drag(empty, (420.0, 440.0), RIGHT);
    let look = u.desk.camera_state();
    assert!(near(start.0, look.0) && !near(start.1, look.1), "eye stays, view turns");
    assert!(!u.desk.menu_open(), "a drag is not a right click");
    // Dragging right turns the view right.
    let right = cross_y(start.1, look.1);
    assert!(right > 0.0, "{right}");
    // W flies forwards while the right button is down, and only then.
    u.held = keys::HELD_W;
    u.press(Key::Char('w'), 0);
    u.idle(20);
    assert!(near(look.0, u.desk.camera_state().0));
    for _ in 0..30 {
        u.step(0.0, 0.0, 0, RIGHT, &[]);
    }
    u.held = 0;
    u.idle(60);
    let flown = u.desk.camera_state();
    let moved = sub(flown.0, look.0);
    assert!(dot(moved, look.1) > 1.0 && near(flown.1, look.1));
    // Middle drag pans: eye moves, direction stays.
    u.drag(empty, (380.0, 480.0), MIDDLE);
    let panned = u.desk.camera_state();
    assert!(near(panned.1, flown.1) && dot(sub(panned.0, flown.0), flown.1).abs() < 0.01);
    // Alt + left orbits: distance to the pivot stays.
    u.held = ALT;
    u.drag(empty, (400.0, 460.0), LEFT);
    u.held = 0;
    let orbit = u.desk.camera_state();
    assert!(!near(orbit.0, panned.0) && !near(orbit.1, panned.1));
    // The wheel moves closer.
    u.go(empty.0, empty.1, 0);
    u.step(0.0, 0.0, 3, 0, &[]);
    assert!(dot(sub(u.desk.camera_state().0, orbit.0), orbit.1) > 0.5);
}

type P = [f32; 3];
fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: P, b: P) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn near(a: P, b: P) -> bool {
    dot(sub(a, b), sub(a, b)) < 1e-4
}
/// Positive when `b` lies to the right of `a` for an upright viewer.
fn cross_y(a: P, b: P) -> f32 {
    a[0] * b[2] - a[2] * b[0]
}

#[test]
fn select_move_and_undo_nodes() {
    let mut u = User::new(sample());
    u.click(u.find("shell.entry"), LEFT);
    assert_eq!(u.desk.selection(), ["shell.entry"]);
    u.press(Key::Char('f'), 0);
    u.idle(2);
    u.shot("3-selected");
    let (x, y) = u.desk.node_on_screen("shell.entry").unwrap();
    let others = u.desk.node_on_screen("vga.entry");
    u.drag((x, y), (x + 120.0, y + 30.0), LEFT);
    let moved = u.desk.node_on_screen("shell.entry").unwrap();
    assert!((moved.0 - x - 120.0).abs() < 4.0 && (moved.1 - y - 30.0).abs() < 4.0, "follows the cursor: {moved:?}");
    u.ctrl('z');
    u.idle(3);
    let back = u.desk.node_on_screen("shell.entry").unwrap();
    assert!((back.0 - x).abs() < 1.0 && u.desk.node_on_screen("vga.entry") == others);
    // The other tools draw their own handles.
    u.press(Key::Char('e'), 0);
    u.shot("4-rotate");
    u.press(Key::Char('r'), 0);
    u.named(Named::Escape);
    assert!(u.desk.selection().is_empty());
    // A rectangle selects what is inside it.
    u.drag((205.0, 60.0), (1015.0, 500.0), LEFT);
    assert!(u.desk.selection().len() > 3);
}

#[test]
fn colours_are_saved_on_request() {
    let mut u = User::new(sample());
    u.click(u.find("ai.entry"), LEFT);
    let at = u.desk.swatch(2).unwrap();
    u.click(at, LEFT);
    assert_eq!(u.desk.colors()[16], 2);
    assert!(u.requests.contains(&Request::SaveColors));
}

#[test]
fn write_a_file_in_chinese() {
    let mut u = User::new(sample());
    u.open("源码");
    u.ctrl('n');
    u.ctrl(' ');
    assert!(u.ime.chinese() && u.desk.focus() == Focus::Files);
    u.write("ceshi ");
    u.ctrl(' ');
    u.write(".rs\n");
    let file = u.desk.store.resolve("/源码/测试.rs").expect("file exists");
    assert_eq!(u.desk.focus(), Focus::Editor);
    u.write("fn main() {\nlet name = \"");
    u.ctrl(' ');
    u.write("tulun");
    u.shot("5-ime");
    u.write("  ");
    u.ctrl(' ');
    u.write("\";\nstr");
    u.shot("6-templates");
    u.named(Named::Tab);
    u.ctrl('s');
    let text = String::from_utf8(u.desk.store.read(file).unwrap().to_vec()).unwrap();
    assert!(text.starts_with("fn main() {\n    let name = \"图论") && text.contains("struct Name"), "{text}");
    assert_eq!(u.desk.store.versions(file).len(), 2);
    assert!(!u.desk.has_unsaved());
    assert_eq!(u.desk.store.opened().collect::<Vec<_>>(), [file]);
    u.ctrl('w');
    assert_eq!(u.desk.store.opened().count(), 0);
    assert_eq!(u.desk.focus(), Focus::Scene);
}

#[test]
fn edit_with_mouse_clipboard_and_search() {
    let mut u = User::new(sample());
    u.open("源码");
    u.open("save.rs");
    assert_eq!(u.desk.focus(), Focus::Editor);
    u.shot("7-editor");
    // Drag over the first line and copy it to the end.
    u.drag((251.0, 65.0), (1000.0, 65.0), LEFT);
    u.ctrl('c');
    assert_eq!(u.requests.last(), Some(&Request::Clipboard("//! 图论原生：文件是节点，关系是边。".into())));
    u.press(Key::Named(Named::Down), 0);
    u.ctrl('v');
    u.ctrl('f');
    u.write("store\n");
    u.shot("8-find");
    u.named(Named::Escape);
    u.ctrl('w');
    assert!(u.desk.place_of("save.rs*").is_some(), "unsaved text is not dropped at once");
    u.ctrl('w');
    assert_eq!(u.desk.focus(), Focus::Scene);
    let file = u.desk.store.resolve("/源码/save.rs").unwrap();
    assert_eq!(u.desk.store.versions(file).len(), 1);
}

#[test]
fn manage_files() {
    let mut u = User::new(sample());
    let start = u.find("说明.txt");
    u.drag(start, u.find("文档"), LEFT);
    let file = u.desk.store.resolve("/文档/说明.txt").expect("moved by dragging");
    u.open("文档");
    u.click(u.find("说明.txt"), LEFT);
    u.named(Named::F2);
    u.write("x\n");
    assert_eq!(u.desk.store.name(file), "说明.txtx");
    u.ctrl('d');
    assert_eq!(u.desk.store.children(u.desk.store.parent(file).unwrap()).len(), 3);
    u.named(Named::Delete);
    assert_eq!(u.desk.store.children(TRASH).len(), 1);
    // Restore the first version from the inspector.
    u.click(u.find("计划.md"), LEFT);
    u.shot("9-files");
    u.click(u.find("v1 创建"), LEFT);
    let plan = u.desk.store.resolve("/文档/计划.md").unwrap();
    assert_eq!(u.desk.store.versions(plan).len(), 4);
    assert!(u.desk.store.read(plan).unwrap().ends_with("桌面\n".as_bytes()));
    u.click(u.find("清空回收站"), LEFT);
    assert!(u.desk.store.children(TRASH).is_empty());
    // Search by content.
    u.ctrl('p');
    u.write("limit\n");
    u.named(Named::Enter);
    assert!(u.desk.focus() == Focus::Editor && u.desk.place_of("save.rs").is_some());
}

#[test]
fn file_graph_is_a_scene() {
    let mut u = User::new(sample());
    u.named(Named::Tab);
    u.idle(2);
    let file = u.desk.node_on_screen("save.rs").unwrap();
    u.click(file, LEFT);
    u.press(Key::Char('f'), 0);
    u.shot("10-file-graph");
    let at = u.desk.node_on_screen("save.rs").unwrap();
    u.click(at, RIGHT);
    assert!(u.desk.menu_open());
    u.shot("11-menu");
    u.click(u.find("打开"), LEFT);
    assert_eq!(u.desk.focus(), Focus::Editor);
}

#[test]
fn power_off_asks_about_unsaved_text() {
    let mut u = User::new(sample());
    let file = u.desk.store.resolve("/说明.txt").unwrap();
    u.desk.open_file(file);
    u.idle(1);
    u.write("x");
    u.click(u.find("关机"), LEFT);
    assert!(!u.requests.contains(&Request::PowerOff));
    u.click(u.find("关机"), LEFT);
    assert!(u.requests.contains(&Request::PowerOff));
}

/// Whatever is pressed, nothing panics and the store stays consistent.
#[test]
fn random_use() {
    let mut u = User::desktop(sample());
    let mut seed = 99u32;
    let mut next = |n: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) % n
    };
    let all: Vec<KeyPress> = (0..25).filter_map(|i| KeyPress::decode(0x11_0000 + i)).collect();
    for _ in 0..4_000 {
        match next(6) {
            0 | 1 => {
                let button = [0, LEFT, RIGHT, MIDDLE][next(4) as usize];
                u.click((next(1280) as f32, next(720) as f32), button);
            }
            2 => {
                let from = (next(1280) as f32, next(720) as f32);
                let button = [LEFT, LEFT, RIGHT, MIDDLE][next(4) as usize];
                u.held = [0, 0, ALT, SHIFT, keys::HELD_W][next(5) as usize];
                let to = (next(1280) as f32, next(720) as f32);
                u.go(from.0, from.1, 0);
                u.go(from.0, from.1, button);
                u.go(to.0, to.1, button);
                u.go(to.0, to.1, 0);
                u.held = 0;
            }
            3 => u.step(0.0, 0.0, next(7) as i32 - 3, 0, &[]),
            4 => {
                let key = all[next(25) as usize].key;
                u.press(key, next(8) as u16);
            }
            _ => {
                let c = char::from(0x20 + next(95) as u8);
                u.press(Key::Char(c), if next(3) == 0 { CTRL } else { 0 });
            }
        }
    }
    for (key, node) in u.desk.store.graph().nodes() {
        if matches!(node.kind, NodeKind::File | NodeKind::Folder) && key != ROOT {
            assert!(u.desk.store.parent(key).is_some());
        }
    }
}
