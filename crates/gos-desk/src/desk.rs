//! State of the desktop and what input does to it.  Drawing is in `ui`.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use gos_edit::{Buffer, Language, Motion, Pos, Token};
use gos_files::{Error, NodeKey, NodeKind, Store, ROOT, TRASH};
use gos_ime::{templates, Engine, Template};
use gos_protocol::keys::{self, Key, KeyPress, Named, ALT, CTRL, SHIFT};

use crate::apps::{App, Apps};
use crate::camera::Camera;
use crate::canvas::Rect;
use crate::math::{distance_to, v3, V3, AXES};
use crate::scene::{Ball, Scene, MAX_NODES};
use crate::{H, W};

pub const CONSOLE_COLS: usize = 80;
pub const CONSOLE_ROWS: usize = 25;
/// The timer that `Input::ticks` counts.
const TICKS_PER_SECOND: u64 = 120;
const DOUBLE_CLICK: u64 = 50;
/// 0.05 radians per second.
const SPIN_PER_TICK: f32 = 0.05 / TICKS_PER_SECOND as f32;
/// Movement up to this many pixels is still a click.
const CLICK_SLACK: f32 = 5.0;
/// Id of the terminal's sphere, which is not a node of either graph.
const CONSOLE_ID: u64 = u64::MAX;

/// One node of the live kernel graph.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemNode {
    pub vector: u64,
    pub name: String,
    pub plugin: String,
    pub kind: &'static str,
    pub state: &'static str,
    pub signals: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SystemEdge {
    pub from: usize,
    pub to: usize,
    pub kind: &'static str,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Info {
    pub heap: (usize, usize),
    /// Used and total bytes; `None` when files live in memory only.
    pub disk: Option<(usize, usize)>,
}

pub struct Input<'a> {
    /// Mouse movement in pixels, down positive.
    pub dx: f32,
    pub dy: f32,
    /// Wheel steps, up positive.
    pub wheel: i32,
    /// Bit 0 left, 1 right, 2 middle.
    pub buttons: u8,
    /// Bits from `gos_protocol::keys`.
    pub held: u16,
    pub ticks: u64,
    /// Local time in seconds since 1970, 0 when unknown.
    pub clock: u64,
    pub ime: &'a Engine,
    /// 80x25 VGA text cells.
    pub console: &'a [u16],
    /// Started programs, oldest first.
    pub apps: &'a [App<'a>],
    pub info: Info,
}

/// Who receives the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Scene,
    Files,
    Editor,
    Shell,
    /// The program whose window is in front.
    App,
}

/// Things only the kernel can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    ToggleIme,
    /// Drop an unfinished composition: its text field is gone.
    CancelIme,
    SaveColors,
    Clipboard(String),
    /// Look for programs, see [`Desk::set_programs`].
    FindPrograms,
    /// A program and its arguments.
    Run(Vec<String>),
    /// These name a program's session.
    AppKey(u32, KeyPress),
    PasteApp(u32, String),
    /// Copy the text of its terminal.
    CopyApp(u32),
    /// Lines, back into the past positive.
    ScrollApp(u32, i32),
    CloseApp(u32),
    PowerOff,
    Reboot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    NewFile,
    NewFolder,
    Open,
    Rename,
    Delete,
    Duplicate,
    Copy,
    Cut,
    Paste,
    AddTag,
    Refer,
    EmptyTrash,
    Search,
    Save,
    CloseTab,
    Undo,
    Redo,
    SelectAll,
    Find,
    Replace,
    Comment,
    ToggleConsole,
    /// The list of programs.
    Programs,
    CloseApp,
    ShowApps,
    ToggleHierarchy,
    ToggleInspector,
    ToggleProject,
    Maximize,
    /// Switch between the plain desktop and the engine layout.
    ToggleEngine,
    Frame,
    ResetView,
    Layout,
    Labels,
    ShowScene,
    ShowEditor,
    SystemGraph,
    FileGraph,
    ToggleIme,
    CommandLine,
    PowerOff,
    Reboot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tool {
    Hand,
    Move,
    Rotate,
    Scale,
}

/// What a part of the screen does when clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hit {
    Nothing,
    View,
    /// Corner compass: axis and end.
    Axis(usize, bool),
    Tool(Tool),
    Do(Command),
    /// Index into the current scene's nodes.
    SceneNode(usize),
    /// Index into the menu's items.
    MenuItem(usize),
    Folder(NodeKey),
    Entry(NodeKey),
    EntryArea,
    Restore(NodeKey),
    Untag(NodeKey),
    Color(u8),
    Doc(usize),
    Text,
    ConsoleBody,
    AppBody,
    /// Index into the open windows.
    AppWindow(usize),
    /// Index into the list of programs.
    Program(usize),
    ProgramArea,
    Template(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    /// Pressed, not moved yet: becomes the drag or stays a click.
    Pending,
    Fly,
    Pan,
    Orbit,
    Dolly,
    Marquee,
    /// Turn the plain desktop's view, freely or by one of the rings.
    Turn(Option<usize>),
    Move(Option<usize>),
    Rotate(usize, (f32, f32)),
    Scale,
    SelectText,
    Entry(NodeKey),
}

#[derive(Clone, Copy, Debug)]
struct Press {
    hit: Hit,
    button: u8,
    x: f32,
    y: f32,
    moved: bool,
    drag: Drag,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FieldKind {
    Command,
    Search,
    NewFile,
    NewFolder,
    Rename(NodeKey),
    Tag(NodeKey),
    Refer(NodeKey),
    Find,
    Replace,
}

pub(crate) struct Field {
    pub kind: FieldKind,
    pub text: String,
}

pub(crate) struct Doc {
    pub file: NodeKey,
    pub buffer: Buffer,
    pub language: Option<&'static Language>,
    pub extension: String,
    /// First visible line.
    pub scroll: usize,
    /// Highlighting of `buffer` at `colored`.
    pub colors: Vec<Vec<Token>>,
    pub colored: Option<u64>,
    /// Closing was refused once because of unsaved changes.
    warned: bool,
}

pub(crate) struct Menu {
    pub x: i32,
    pub y: i32,
    pub items: Vec<(&'static str, Command)>,
}

/// Screen shape of the current tool's gizmo, for picking.
#[derive(Default)]
pub(crate) struct Gizmo {
    /// Axis and polyline; for the move tool one segment.
    pub lines: Vec<(usize, Vec<(f32, f32)>)>,
    pub centre: Option<(f32, f32, f32)>,
}

pub struct Desk {
    pub store: Store,
    pub(crate) system: Vec<SystemNode>,
    pub(crate) system_edges: Vec<SystemEdge>,
    pub(crate) colors: Vec<u8>,
    pub(crate) palette: [u32; 4],
    system_scene: Scene,
    file_scene: Scene,
    /// Store epoch and selection that `file_scene` was built from.
    file_scene_of: (u64, Option<NodeKey>),
    pub(crate) files_in_view: bool,

    /// The layout with panels.  Without it, the graph fills the screen above a
    /// command bar.
    pub(crate) engine: bool,
    /// The view turns slowly until someone takes hold of it.
    spin: bool,
    /// Edge whose card is shown on the plain desktop.
    pub(crate) picked_edge: Option<usize>,
    /// Orbit ring under the cursor or being dragged.
    pub(crate) ring_hover: Option<usize>,
    pub(crate) focus: Focus,
    pub(crate) editor_in_view: bool,
    pub(crate) hierarchy: bool,
    pub(crate) inspector: bool,
    pub(crate) project: bool,
    pub(crate) console: bool,
    pub(crate) apps: Apps,
    /// Names in the scene, on the plain desktop and in the engine layout.
    pub(crate) labels: [bool; 2],
    pub(crate) tool: Tool,
    pub(crate) gizmo: Gizmo,
    pub(crate) gizmo_hover: Option<usize>,

    pub(crate) x: f32,
    pub(crate) y: f32,
    buttons: u8,
    press: Option<Press>,
    last_click: (u64, Hit),
    pub(crate) hover: Hit,
    pub(crate) zones: Vec<(Rect, Hit)>,
    pub(crate) menu: Option<Menu>,

    pub(crate) folder: NodeKey,
    pub(crate) file: Option<NodeKey>,
    pub(crate) entries_scroll: usize,
    pub(crate) hierarchy_scroll: usize,
    pub(crate) search: String,
    clipboard: String,
    /// Copied or cut entry.
    carried: Option<(NodeKey, bool)>,

    pub(crate) docs: Vec<Doc>,
    pub(crate) doc: usize,
    pub(crate) find: String,
    pub(crate) offers: Vec<Template>,
    pub(crate) offer: usize,
    /// Buffer revision for which the offers were turned down.
    dismissed: Option<u64>,
    /// Text area, and pixel position below the caret.
    pub(crate) text_area: Rect,
    pub(crate) caret_at: (i32, i32),
    pub(crate) field: Option<Field>,

    message: (String, u64),
    pub(crate) ticks: u64,
    pub(crate) clock: u64,
    pub(crate) info: Info,
    settle: u8,
    last_spin: u64,
    seen: (u64, u64, u64, u64, (bool, usize, usize, usize, usize)),
    power_warned: bool,
    pub(crate) requests: Vec<Request>,
    /// Keys were pressed since the last frame.
    typed: bool,
}

fn extension(name: &str) -> &str {
    name.rfind('.').map_or("", |i| &name[i + 1..])
}

/// The first graph of a scene also decides where the camera starts.
fn update_scene(scene: &mut Scene, balls: Vec<Ball>, edges: Vec<(usize, usize, [u32; 2])>, engine: bool) {
    let first = scene.nodes.is_empty();
    scene.update(balls, edges);
    if first && !engine {
        scene.camera = Camera::desktop(scene.reach());
    }
}

impl Desk {
    pub fn new(store: Store) -> Self {
        let mut desk = Desk {
            store,
            system: Vec::new(),
            system_edges: Vec::new(),
            colors: Vec::new(),
            palette: [0xDB1C21, 0xEDEDF2, 0x00CCFF, 0xFFCC44],
            system_scene: Scene::default(),
            file_scene: Scene::default(),
            file_scene_of: (0, None),
            files_in_view: false,
            focus: Focus::Scene,
            editor_in_view: false,
            hierarchy: true,
            inspector: true,
            project: true,
            console: false,
            apps: Apps::default(),
            labels: [false, true],
            engine: false,
            spin: true,
            picked_edge: None,
            ring_hover: None,
            tool: Tool::Move,
            gizmo: Gizmo::default(),
            gizmo_hover: None,
            x: W as f32 / 2.0,
            y: H as f32 / 2.0,
            buttons: 0,
            press: None,
            last_click: (0, Hit::Nothing),
            hover: Hit::Nothing,
            zones: Vec::new(),
            menu: None,
            folder: ROOT,
            file: None,
            entries_scroll: 0,
            hierarchy_scroll: 0,
            search: String::new(),
            clipboard: String::new(),
            carried: None,
            docs: Vec::new(),
            doc: 0,
            find: String::new(),
            offers: Vec::new(),
            offer: 0,
            dismissed: None,
            text_area: Rect::default(),
            caret_at: (0, 0),
            field: None,
            message: (String::new(), 0),
            ticks: 0,
            clock: 0,
            info: Info::default(),
            settle: 3,
            last_spin: 0,
            seen: Default::default(),
            power_warned: false,
            requests: Vec::new(),
            typed: false,
        };
        // Tabs left open last time come back, behind the scene.
        let opened: Vec<NodeKey> = desk.store.opened().collect();
        for file in opened {
            desk.open_file(file);
        }
        desk.editor_in_view = false;
        desk.focus = Focus::Scene;
        desk.message = (String::new(), 0);
        desk
    }

    // ── What the kernel reads ────────────────────────────────────────────

    pub fn focus(&self) -> Focus {
        match self.field {
            Some(Field { kind: FieldKind::Command, .. }) => Focus::Scene,
            Some(Field { kind: FieldKind::Find | FieldKind::Replace, .. }) => Focus::Editor,
            Some(_) => Focus::Files,
            None => self.focus,
        }
    }

    /// Is text being entered, so that the input method applies?
    pub fn text_entry(&self) -> bool {
        self.field.is_some() || self.typing_in_editor() || self.focus == Focus::App
    }

    fn typing_in_editor(&self) -> bool {
        self.focus == Focus::Editor && self.editor_in_view && !self.docs.is_empty()
    }

    pub fn has_unsaved(&self) -> bool {
        self.docs.iter().any(|d| d.buffer.is_modified())
    }

    /// Palette index of every system node.
    pub fn colors(&self) -> &[u8] {
        &self.colors
    }

    pub fn set_colors(&mut self, colors: &[u8]) {
        for (mine, new) in self.colors.iter_mut().zip(colors) {
            *mine = new & 3;
        }
        self.rebuild_system_scene();
    }

    pub fn set_palette(&mut self, palette: [u32; 4]) {
        self.palette = palette;
        self.rebuild_system_scene();
    }

    /// Give the keyboard to the project panel.
    pub fn show_files(&mut self) {
        self.set_engine(true);
        self.project = true;
        self.focus = Focus::Files;
        self.field = None;
    }

    fn set_engine(&mut self, on: bool) {
        if self.engine == on {
            return;
        }
        self.engine = on;
        self.menu = None;
        self.picked_edge = None;
        self.spin = false;
        if !on && self.focus == Focus::Files {
            self.show_new_file();
        }
    }

    /// The keyboard goes to where a file was just made: the file panel, or on
    /// the plain desktop the file graph.
    fn show_new_file(&mut self) {
        if self.engine {
            self.focus = Focus::Files;
        } else {
            self.run(Command::FileGraph);
        }
    }

    /// Text copied elsewhere.
    pub fn set_clipboard(&mut self, text: String) {
        self.clipboard = text;
    }

    /// Show a changed kernel graph.
    pub fn set_system(&mut self, nodes: Vec<SystemNode>, edges: Vec<SystemEdge>) {
        let same = edges == self.system_edges
            && nodes.len() == self.system.len()
            && nodes.iter().zip(&self.system).all(|(a, b)| (a.vector, a.state) == (b.vector, b.state));
        if same {
            // Only the signal counts have moved on.
            self.system = nodes;
            return;
        }
        let colors = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let known = self.system.iter().position(|o| o.vector == n.vector);
                known.map_or(i as u8 % 2, |j| self.colors[j])
            })
            .collect();
        (self.system, self.system_edges, self.colors) = (nodes, edges, colors);
        self.rebuild_system_scene();
    }

    fn rebuild_system_scene(&mut self) {
        // The half of a rope at a node contrasts with that node.
        const CONTRAST: [usize; 4] = [1, 0, 3, 2];
        let mut specs: Vec<Ball> = self
            .system
            .iter()
            .zip(&self.colors)
            .map(|(n, &c)| Ball { id: n.vector, label: n.name.clone(), color: self.palette[c as usize], size: 1.0 })
            .collect();
        let half = |i: usize| self.colors.get(i).map_or(0, |&c| self.palette[CONTRAST[c as usize]]);
        let mut edges: Vec<_> =
            self.system_edges.iter().map(|e| (e.from, e.to, [half(e.from), half(e.to)])).collect();
        specs.truncate(MAX_NODES - 1);
        if let Some(shell) = self.system.iter().position(|n| n.name == "shell.entry") {
            edges.push((specs.len(), shell, [0x40E0FF; 2]));
            specs.push(Ball { id: CONSOLE_ID, label: "终端".into(), color: 0xDB1C21, size: 1.35 });
        }
        update_scene(&mut self.system_scene, specs, edges, self.engine);
        self.picked_edge = None;
        self.settle = 3;
    }

    fn rebuild_file_scene(&mut self) {
        let s = &self.store;
        let shown = |k: NodeKey| match s.kind(k) {
            Some(NodeKind::Folder | NodeKind::File) => k == TRASH || !s.is_inside(k, TRASH),
            Some(NodeKind::Tag) => true,
            _ => false,
        };
        let mut list: Vec<NodeKey> = s.graph().nodes().map(|(k, _)| k).filter(|&k| shown(k)).collect();
        // The selected file unfolds its history.
        let history = self.file.filter(|&f| shown(f)).map_or(Vec::new(), |f| s.versions(f));
        list.truncate(MAX_NODES.saturating_sub(history.len().min(24)));
        list.extend(history.iter().take(24).map(|v| v.key));
        let specs = list
            .iter()
            .map(|&k| {
                let (color, size) = match s.kind(k) {
                    Some(NodeKind::Folder) if k == TRASH => (0x7A7F8A, 1.1),
                    Some(NodeKind::Folder) => (0xFFCC44, if k == ROOT { 1.5 } else { 1.15 }),
                    Some(NodeKind::Tag) => (0x58C26B, 0.7),
                    Some(NodeKind::Version) => (0xEDEDF2, 0.5),
                    _ => (0x3FB6E8, 0.85),
                };
                let label = match history.iter().find(|v| v.key == k) {
                    Some(v) => format!("v{}", v.number),
                    None => s.name(k).to_string(),
                };
                Ball { id: k.0.into(), label, color, size }
            })
            .collect();
        let index = |k: NodeKey| list.iter().position(|&l| l == k);
        let edges = s
            .graph()
            .edges()
            .filter_map(|(from, rel, to, _)| {
                use gos_files::Relation::*;
                let color = match rel {
                    Contains => 0x8A6D2A,
                    Tagged => 0x2F7A3E,
                    Refers => 0xB05CD6,
                    Current | Previous => 0x9AA3B2,
                    _ => return None,
                };
                Some((index(from)?, index(to)?, [color; 2]))
            })
            .collect();
        update_scene(&mut self.file_scene, specs, edges, self.engine);
        self.picked_edge = None;
        self.file_scene.select_only(self.file.map(|k| k.0.into()));
        self.file_scene_of = (s.epoch(), self.file);
        self.settle = 3;
    }

    pub(crate) fn scene(&mut self) -> &mut Scene {
        if self.files_in_view { &mut self.file_scene } else { &mut self.system_scene }
    }

    pub(crate) fn scene_ref(&self) -> &Scene {
        if self.files_in_view { &self.file_scene } else { &self.system_scene }
    }

    pub(crate) fn message(&self) -> Option<&str> {
        (self.ticks < self.message.1).then_some(&self.message.0)
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.message = (text.into(), self.ticks + 6 * TICKS_PER_SECOND);
    }

    fn report<T>(&mut self, result: Result<T, Error>) -> Option<T> {
        result.map_err(|e| self.say(e.text())).ok()
    }

    /// A key was pressed.  Takes effect at once and shows with the next frame.
    pub fn press(&mut self, press: KeyPress, held: u16) {
        self.typed = true;
        self.key(press, held);
    }

    /// What the kernel has to do because of [`Desk::press`].
    pub fn take_requests(&mut self) -> Vec<Request> {
        core::mem::take(&mut self.requests)
    }

    // ── One frame ────────────────────────────────────────────────────────

    /// Take input and, if anything can have changed on screen, draw.  Returns
    /// whether it drew, and what the kernel has to do.
    pub fn frame(&mut self, input: &Input, pixels: &mut [u32], depth: &mut [f32]) -> (bool, Vec<Request>) {
        let seconds = (input.ticks.saturating_sub(self.ticks).min(12)) as f32 / TICKS_PER_SECOND as f32;
        (self.ticks, self.clock, self.info) = (input.ticks, input.clock, input.info);
        self.x = self.x.clamp(0.0, W as f32 - 1.0);
        self.y = self.y.clamp(0.0, H as f32 - 1.0);

        let passed = input.ticks.saturating_sub(self.last_spin).min(30) as f32;
        self.last_spin = input.ticks;
        self.mouse(input);
        let turning = self.spin && !self.engine && !self.editor_in_view && !self.console && self.app_shown().is_none();
        if turning {
            self.scene().camera.yaw += SPIN_PER_TICK * passed;
        }
        let mut busy = turning
            || core::mem::take(&mut self.typed)
            || input.dx != 0.0
            || input.dy != 0.0
            || input.wheel != 0
            || input.buttons != 0
            || self.press.is_some();
        if self.is(Drag::Fly) {
            let axis = |plus: u16, minus: u16| {
                f32::from(u8::from(input.held & plus != 0)) - f32::from(u8::from(input.held & minus != 0))
            };
            use keys::*;
            let direction = v3(axis(HELD_D, HELD_A), axis(HELD_E, HELD_Q), axis(HELD_W, HELD_S));
            busy |= self.scene().camera.fly(direction, input.held & SHIFT != 0, seconds);
        } else {
            busy |= self.scene().camera.fly(V3::default(), false, seconds);
        }
        if self.file_scene_of != (self.store.epoch(), self.file) {
            self.rebuild_file_scene();
        }
        busy |= !self.editor_in_view && self.scene().animate();
        self.refresh_offers(input.ime);

        // Things that change by themselves.
        let apps = self.follow_apps(input.apps);
        let console = if self.console { gos_hash(input.console) } else { 0 };
        let blink = if self.text_entry() { input.ticks / 64 } else { 0 };
        let ime = (input.ime.chinese(), input.ime.preedit().0.len(), input.ime.preedit().1.len(), input.ime.pages().0, input.ime.highlighted());
        let seen = (apps, console, blink, input.clock / 60 + u64::from(self.message().is_some()) * (1 << 40), ime);
        busy |= seen != self.seen;
        self.seen = seen;
        if busy {
            // What is under the cursor is known from the frame before.
            self.settle = 3;
        }
        let draw = self.settle > 0;
        if draw {
            self.settle -= 1;
            self.draw(input, pixels, depth);
            self.hover = self.zone_at(self.x, self.y);
            self.hover_gizmo();
        }
        (draw, self.take_requests())
    }

    pub(crate) fn zone_at(&self, x: f32, y: f32) -> Hit {
        self.zones.iter().rev().find(|(r, _)| r.contains(x as i32, y as i32)).map_or(Hit::Nothing, |z| z.1)
    }

    // ── Mouse ────────────────────────────────────────────────────────────

    /// Draw the next frames, whatever else happens.
    pub(crate) fn settle_soon(&mut self) {
        self.settle = 3;
    }

    pub(crate) fn clipboard_text(&self) -> String {
        self.clipboard.clone()
    }

    fn is(&self, drag: Drag) -> bool {
        self.press.is_some_and(|p| p.drag == drag)
    }

    /// Selection rectangle being dragged.
    pub(crate) fn marquee(&self) -> Option<Rect> {
        let p = self.press.filter(|p| p.drag == Drag::Marquee && p.moved)?;
        let (x, y) = (p.x.min(self.x), p.y.min(self.y));
        Some(Rect::new(x as i32, y as i32, (p.x - self.x).abs() as i32, (p.y - self.y).abs() as i32))
    }

    pub(crate) fn dragged_entry(&self) -> Option<NodeKey> {
        self.press.filter(|p| p.moved).and_then(|p| if let Drag::Entry(k) = p.drag { Some(k) } else { None })
    }

    pub(crate) fn is_flying(&self) -> bool {
        self.is(Drag::Fly)
    }

    fn mouse(&mut self, input: &Input) {
        // The camera drags hold the cursor still, so they never hit the edge.
        let holds = matches!(self.press, Some(Press { drag: Drag::Fly | Drag::Pan | Drag::Orbit | Drag::Dolly, .. }));
        if !holds {
            self.x = (self.x + input.dx).clamp(0.0, W as f32 - 1.0);
            self.y = (self.y + input.dy).clamp(0.0, H as f32 - 1.0);
        }
        if input.dx != 0.0 || input.dy != 0.0 {
            self.drag(input);
        }
        if input.wheel != 0 {
            self.wheel(input.wheel);
        }
        let changed = input.buttons ^ self.buttons;
        self.buttons = input.buttons;
        for button in [1u8, 2, 4] {
            if changed & button == 0 {
                continue;
            }
            if input.buttons & button != 0 {
                if self.press.is_none() {
                    self.pressed(button, input);
                }
            } else if self.press.is_some_and(|p| p.button == button) {
                if let Some(press) = self.press.take() {
                    self.released(press);
                }
            }
        }
    }

    fn wheel(&mut self, steps: i32) {
        self.spin = false;
        let scroll = |at: usize| at.saturating_add_signed(-3 * steps as isize);
        match self.hover {
            Hit::View | Hit::Axis(..) => {
                if self.is(Drag::Fly) {
                    let camera = &mut self.scene().camera;
                    camera.speed = (camera.speed * libm::powf(1.25, steps as f32)).clamp(0.5, 80.0);
                    let speed = camera.speed;
                    self.say(format!("飞行速度 {speed:.1}"));
                } else {
                    self.scene().camera.dolly(steps as f32);
                }
            }
            Hit::Text => {
                if let Some(doc) = self.docs.get_mut(self.doc) {
                    doc.scroll = scroll(doc.scroll).min(doc.buffer.lines().len() - 1);
                }
            }
            Hit::Entry(_) | Hit::EntryArea => self.entries_scroll = scroll(self.entries_scroll),
            Hit::AppBody => {
                if let Some(session) = self.app_shown() {
                    self.requests.push(Request::ScrollApp(session, 3 * steps));
                }
            }
            Hit::Program(_) | Hit::ProgramArea => self.scroll_programs(-3 * steps as isize),
            Hit::SceneNode(_) => self.hierarchy_scroll = scroll(self.hierarchy_scroll),
            _ => {}
        }
    }

    fn pressed(&mut self, button: u8, input: &Input) {
        let hit = self.zone_at(self.x, self.y);
        let mut press = Press { hit, button, x: self.x, y: self.y, moved: false, drag: Drag::Pending };
        if self.menu.is_some() && !matches!(hit, Hit::MenuItem(_)) {
            self.menu = None;
            return;
        }
        if !matches!(hit, Hit::Program(_) | Hit::ProgramArea | Hit::AppWindow(_) | Hit::Do(Command::Programs)) {
            self.apps.list = None;
        }
        // Clicking elsewhere leaves a text field, except for the find bar.
        if self.field.as_ref().is_some_and(|f| f.kind != FieldKind::Find) && hit != Hit::Nothing {
            self.close_field();
        }
        let double = button == 1 && self.last_click.1 == hit && self.ticks - self.last_click.0 < DOUBLE_CLICK;
        let extend = input.held & (SHIFT | CTRL) != 0;
        match hit {
            Hit::View => {
                self.focus = Focus::Scene;
                self.field = None;
                self.spin = false;
                press.drag = match (button, input.held & ALT != 0) {
                    (4, _) => Drag::Pan,
                    (2, false) => Drag::Fly,
                    (2, true) => Drag::Dolly,
                    (_, true) => Drag::Orbit,
                    _ if self.tool == Tool::Hand => Drag::Pan,
                    _ => self.press_scene(extend, double),
                };
            }
            Hit::Text if button == 1 => {
                self.focus = Focus::Editor;
                let pos = self.text_pos(self.x, self.y);
                if let Some(doc) = self.docs.get_mut(self.doc) {
                    if double {
                        doc.buffer.select_word(pos);
                    } else {
                        doc.buffer.place(pos, input.held & SHIFT != 0);
                        press.drag = Drag::SelectText;
                    }
                }
            }
            Hit::Entry(key) => {
                self.focus = Focus::Files;
                self.select_file(Some(key));
                press.drag = Drag::Entry(key);
                if double {
                    self.open(key);
                }
            }
            Hit::Folder(key) => {
                self.focus = Focus::Files;
                self.enter_folder(key);
                press.drag = Drag::Entry(key);
            }
            Hit::EntryArea => {
                self.focus = Focus::Files;
                self.select_file(None);
            }
            Hit::ConsoleBody => self.focus = Focus::Shell,
            Hit::AppBody => self.focus = Focus::App,
            Hit::SceneNode(i) => {
                self.focus = Focus::Scene;
                self.select_in_scene(Some(i), extend);
                if double {
                    self.run(Command::Frame);
                }
            }
            _ => {}
        }
        if button == 1 {
            self.last_click = if double { (0, Hit::Nothing) } else { (self.ticks, hit) };
        }
        self.press = Some(press);
    }

    /// Left button in the scene: a gizmo, a node, or empty space.
    fn press_scene(&mut self, extend: bool, double: bool) -> Drag {
        if self.on_gizmo_centre() {
            self.scene().checkpoint();
            return if self.tool == Tool::Scale { Drag::Scale } else { Drag::Move(None) };
        }
        if let Some((axis, tangent)) = self.gizmo_under_cursor() {
            self.scene().checkpoint();
            return match self.tool {
                Tool::Rotate => Drag::Rotate(axis, tangent),
                Tool::Scale => Drag::Scale,
                _ => Drag::Move(Some(axis)),
            };
        }
        let (x, y) = (self.x, self.y);
        let Some(i) = self.scene_ref().pick(x, y) else {
            if !self.engine && !extend {
                return Drag::Turn(self.ring_hover);
            }
            if !extend {
                self.select_in_scene(None, false);
            }
            return Drag::Marquee;
        };
        if double {
            self.open_scene_node(i);
            return Drag::Pending;
        }
        self.picked_edge = None;
        if extend || !self.scene_ref().nodes[i].selected {
            self.select_in_scene(Some(i), extend);
        }
        self.scene().checkpoint();
        match self.tool {
            Tool::Scale => Drag::Scale,
            Tool::Move => Drag::Move(None),
            _ => Drag::Pending,
        }
    }

    fn drag(&mut self, input: &Input) {
        let Some(mut press) = self.press else { return };
        press.moved |= matches!(press.drag, Drag::Fly | Drag::Pan | Drag::Orbit | Drag::Dolly)
            || (self.x - press.x).abs().max((self.y - press.y).abs()) > CLICK_SLACK;
        self.press = Some(press);
        let (dx, dy) = (input.dx, input.dy);
        match press.drag {
            Drag::Fly => self.scene().camera.look(dx * 0.6, dy * 0.6),
            Drag::Orbit => self.scene().camera.orbit(dx, dy),
            Drag::Pan => self.scene().camera.pan(dx, dy),
            Drag::Dolly => self.scene().camera.dolly((dx - dy) * 0.02),
            Drag::SelectText => {
                let pos = self.text_pos(self.x, self.y);
                if let Some(doc) = self.docs.get_mut(self.doc) {
                    doc.buffer.place(pos, true);
                }
            }
            _ if !press.moved => {}
            // A ring turns the view about its own axis only.
            Drag::Turn(ring) => {
                let (yaw, pitch) = (ring != Some(0), ring != Some(1));
                self.scene().camera.orbit(if yaw { dx } else { 0.0 }, if pitch { dy } else { 0.0 });
            }
            Drag::Move(axis) => {
                let area = self.view_area();
                let scene = self.scene();
                let Some(pivot) = scene.pivot() else { return };
                let view = scene.camera.view(area);
                let at = view.project(pivot);
                let by = match axis {
                    None => view.unproject(dx, dy, at.depth),
                    Some(axis) => {
                        // Movement along the axis as seen on screen.
                        let tip = view.project(pivot + AXES[axis]);
                        let (ux, uy) = (tip.x - at.x, tip.y - at.y);
                        AXES[axis] * ((dx * ux + dy * uy) / (ux * ux + uy * uy).max(100.0))
                    }
                };
                scene.move_selected(by, true);
            }
            Drag::Rotate(axis, (tx, ty)) => {
                let radius = self.gizmo.centre.map_or(80.0, |c| c.2);
                self.scene().rotate_selected(axis, (dx * tx + dy * ty) / radius);
            }
            Drag::Scale => self.scene().scale_selected(1.0 + (dx - dy) * 0.006),
            _ => {}
        }
    }

    fn released(&mut self, press: Press) {
        if press.moved {
            match press.drag {
                Drag::Marquee => {
                    let (x, y) = (press.x.min(self.x), press.y.min(self.y));
                    let area =
                        Rect::new(x as i32, y as i32, (press.x - self.x).abs() as i32, (press.y - self.y).abs() as i32);
                    let scene = self.scene();
                    for i in scene.inside(area) {
                        scene.nodes[i].selected = true;
                    }
                    self.adopt_scene_selection();
                }
                Drag::Entry(key) => {
                    if let Hit::Folder(to) | Hit::Entry(to) = self.zone_at(self.x, self.y) {
                        if to != key && self.store.kind(to) == Some(NodeKind::Folder) {
                            let moved = self.store.move_to(key, to);
                            if self.report(moved).is_some() {
                                self.say(format!("已移到 {}", self.store.path(to)));
                            }
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        // A click: released where it was pressed.
        if self.zone_at(self.x, self.y) != press.hit {
            return;
        }
        match (press.button, press.hit) {
            (1, Hit::View) if matches!(press.drag, Drag::Turn(_)) => {
                self.select_in_scene(None, false);
                self.picked_edge = self.scene_ref().pick_edge(self.x, self.y);
            }
            (1, Hit::Do(command)) => self.run(command),
            (1, Hit::Program(i)) => self.start_listed(i),
            (1, Hit::AppWindow(i)) => self.window_clicked(i),
            (1, Hit::Tool(tool)) => self.tool = tool,
            (1, Hit::Axis(axis, positive)) => self.scene().camera.snap(axis, positive),
            (1, Hit::MenuItem(i)) => {
                if let Some(menu) = self.menu.take() {
                    self.run(menu.items[i].1);
                }
            }
            (1, Hit::Restore(version)) => {
                if let Some(file) = self.file {
                    self.restore(file, version);
                }
            }
            (1, Hit::Untag(tag)) => {
                if let Some(file) = self.file {
                    let name = self.store.name(tag).to_string();
                    let done = self.store.toggle_tag(file, &name);
                    self.report(done);
                }
            }
            (1, Hit::Color(color)) => {
                for i in self.system_scene.selected().collect::<Vec<_>>() {
                    if let Some(slot) = self.colors.get_mut(i) {
                        *slot = color;
                    }
                }
                self.rebuild_system_scene();
                self.requests.push(Request::SaveColors);
            }
            (1, Hit::Doc(i)) => {
                self.doc = i;
                self.show_editor();
            }
            (1, Hit::Template(i)) => {
                self.offer = i;
                self.accept_offer();
            }
            (2, hit) => self.context_menu(hit),
            _ => {}
        }
    }

    fn context_menu(&mut self, hit: Hit) {
        use Command::*;
        let entry = |desk: &Desk| match desk.file {
            Some(f) if f != ROOT && f != TRASH => {
                let mut items = vec![
                    ("打开", Open),
                    ("重命名        F2", Rename),
                    ("复制      Ctrl+C", Copy),
                    ("剪切      Ctrl+X", Cut),
                    ("创建副本  Ctrl+D", Duplicate),
                    ("添加标签…", AddTag),
                ];
                if desk.store.kind(f) == Some(NodeKind::File) {
                    items.push(("引用另一文件…", Refer));
                }
                items.push(("删除         Del", Delete));
                items
            }
            _ => Vec::new(),
        };
        let folder = vec![
            ("新建文件  Ctrl+N", NewFile),
            ("新建文件夹", NewFolder),
            ("粘贴      Ctrl+V", Paste),
            ("搜索      Ctrl+P", Search),
            ("清空回收站", EmptyTrash),
        ];
        let items = match hit {
            Hit::Entry(_) => entry(self),
            Hit::Folder(_) | Hit::EntryArea => folder,
            Hit::Text => vec![
                ("保存      Ctrl+S", Save),
                ("撤销      Ctrl+Z", Undo),
                ("重做      Ctrl+Y", Redo),
                ("剪切      Ctrl+X", Cut),
                ("复制      Ctrl+C", Copy),
                ("粘贴      Ctrl+V", Paste),
                ("查找      Ctrl+F", Find),
                ("全部替换  Ctrl+H", Replace),
                ("注释      Ctrl+/", Comment),
            ],
            Hit::View => {
                if let Some(i) = self.scene_ref().pick(self.x, self.y) {
                    if !self.scene_ref().nodes[i].selected {
                        self.select_in_scene(Some(i), false);
                    }
                } else if !self.engine {
                    // Without a file panel, empty space stands for the folder.
                    self.select_in_scene(None, false);
                }
                let mut items = if self.files_in_view { entry(self) } else { Vec::new() };
                if self.files_in_view && items.is_empty() {
                    items = folder;
                }
                items.extend([
                    ("聚焦            F", Frame),
                    ("重新布局", Layout),
                    ("复位视角", ResetView),
                    ("显示/隐藏名称   L", Labels),
                ]);
                if !self.engine {
                    items.extend([
                        if self.files_in_view { ("系统图        Tab", SystemGraph) } else { ("文件图        Tab", FileGraph) },
                        ("终端            `", ToggleConsole),
                        ("程序…", Programs),
                        ("引擎模式  Ctrl+E", ToggleEngine),
                        ("关机", PowerOff),
                    ]);
                }
                items
            }
            _ => return,
        };
        self.menu = Some(Menu { x: self.x as i32, y: self.y as i32, items });
    }

    // ── Scene ────────────────────────────────────────────────────────────

    /// The scene's rectangle.
    pub(crate) fn view_area(&self) -> Rect {
        self.areas().view
    }

    fn select_in_scene(&mut self, node: Option<usize>, extend: bool) {
        let scene = self.scene();
        match node {
            Some(i) if extend => {
                if let Some(n) = scene.nodes.get_mut(i) {
                    n.selected = !n.selected;
                }
            }
            _ => {
                let id = node.and_then(|i| scene.nodes.get(i)).map(|n| n.id);
                scene.select_only(id);
            }
        }
        self.adopt_scene_selection();
    }

    /// The file panels follow what is selected in the file scene.
    fn adopt_scene_selection(&mut self) {
        if !self.files_in_view {
            return;
        }
        let first = self.file_scene.selected().next().map(|i| NodeKey(self.file_scene.nodes[i].id as u32));
        // Selecting one of the shown versions keeps its file open for inspection.
        if first.is_some_and(|k| self.store.kind(k) == Some(NodeKind::Version)) {
            return;
        }
        let file = first.filter(|&k| matches!(self.store.kind(k), Some(NodeKind::File | NodeKind::Folder)));
        self.file = file;
        self.file_scene_of.1 = file;
        if let Some(parent) = file.and_then(|f| self.store.parent(f)) {
            self.folder = parent;
        }
    }

    fn open_scene_node(&mut self, i: usize) {
        let id = self.scene_ref().nodes[i].id;
        if self.files_in_view {
            self.open(NodeKey(id as u32));
        } else if id == CONSOLE_ID || self.system.get(i).is_some_and(|n| n.name == "shell.entry") {
            self.run(Command::ToggleConsole);
        } else if self.system.get(i).is_some_and(|n| n.name.starts_with("files.")) {
            self.run(Command::FileGraph);
        } else if self.system.get(i).is_some_and(|n| n.name.starts_with("editor.")) {
            self.show_editor();
        } else if self.system.get(i).is_some_and(|n| n.plugin == "K_COMPAT") {
            self.run(Command::Programs);
        } else {
            self.run(Command::Frame);
        }
    }

    /// The middle of the move and scale handles acts on all axes at once.
    pub(crate) fn on_gizmo_centre(&self) -> bool {
        matches!(self.tool, Tool::Move | Tool::Scale)
            && self.gizmo.centre.is_some_and(|(x, y, _)| (self.x - x).abs().max((self.y - y).abs()) < 9.0)
    }

    /// Part of the gizmo under the cursor: its axis and its direction there.
    fn gizmo_under_cursor(&self) -> Option<(usize, (f32, f32))> {
        let mut best: Option<(f32, usize, (f32, f32))> = None;
        for (axis, line) in &self.gizmo.lines {
            for ends in line.windows(2) {
                let (a, b) = (ends[0], ends[1]);
                let (ex, ey) = (b.0 - a.0, b.1 - a.1);
                let len2 = (ex * ex + ey * ey).max(1e-3);
                let t = (((self.x - a.0) * ex + (self.y - a.1) * ey) / len2).clamp(0.0, 1.0);
                let (px, py) = (a.0 + ex * t - self.x, a.1 + ey * t - self.y);
                let d = px * px + py * py;
                if d < 64.0 && best.is_none_or(|b| d < b.0) {
                    let len = crate::math::sqrt(len2);
                    best = Some((d, *axis, (ex / len, ey / len)));
                }
            }
        }
        best.map(|(_, axis, tangent)| (axis, tangent))
    }

    /// Points of the ring around a coordinate axis that encloses the graph.
    pub(crate) fn orbit_ring(&self, axis: usize) -> impl Iterator<Item = V3> {
        let radius = self.scene_ref().reach() * 1.18;
        let (u, v) = (AXES[(axis + 1) % 3], AXES[(axis + 2) % 3]);
        (0..=48).map(move |i| {
            let a = core::f32::consts::TAU * i as f32 / 48.0;
            (u * libm::cosf(a) + v * libm::sinf(a)) * radius
        })
    }

    pub(crate) fn ring_at(&self, x: f32, y: f32) -> Option<usize> {
        let view = self.scene_ref().camera.view(self.view_area());
        let near = |axis: usize| {
            let points: Vec<V3> = self.orbit_ring(axis).collect();
            let ends = points.windows(2).filter_map(|p| view.segment(p[0], p[1]));
            ends.map(|(a, b)| distance_to((x, y), (a.x, a.y), (b.x, b.y))).fold(f32::INFINITY, f32::min)
        };
        let (axis, d) = (0..3).map(|axis| (axis, near(axis))).min_by(|a, b| a.1.total_cmp(&b.1))?;
        (d < 7.0).then_some(axis)
    }

    fn hover_gizmo(&mut self) {
        let dragged = self.press.and_then(|p| match p.drag {
            Drag::Move(axis) => Some(axis),
            Drag::Rotate(axis, _) => Some(Some(axis)),
            _ => None,
        });
        self.ring_hover = match self.press.map(|p| p.drag) {
            Some(Drag::Turn(ring)) => ring,
            _ if self.engine || self.hover != Hit::View => None,
            _ => self.ring_at(self.x, self.y),
        };
        self.gizmo_hover = dragged.unwrap_or_else(|| {
            let under = if self.hover == Hit::View && !self.on_gizmo_centre() { self.gizmo_under_cursor() } else { None };
            under.map(|g| g.0)
        });
    }

    // ── Files ────────────────────────────────────────────────────────────

    fn select_file(&mut self, file: Option<NodeKey>) {
        self.file = file;
    }

    fn enter_folder(&mut self, folder: NodeKey) {
        self.folder = folder;
        self.file = Some(folder);
        self.entries_scroll = 0;
        self.search.clear();
    }

    /// Entries of the file panel: a folder's children, or what a search found.
    pub(crate) fn entries(&self) -> Vec<NodeKey> {
        if self.search.is_empty() {
            self.store.children(self.folder)
        } else {
            self.store.search(&self.search).into_iter().map(|h| h.file).collect()
        }
    }

    fn open(&mut self, key: NodeKey) {
        match self.store.kind(key) {
            Some(NodeKind::Folder) => self.enter_folder(key),
            Some(NodeKind::File) => {
                self.open_file(key);
                if !self.search.is_empty() {
                    self.find = self.search.clone();
                    let query = self.find.clone();
                    if let Some(doc) = self.docs.get_mut(self.doc) {
                        doc.buffer.find(&query, false);
                    }
                    self.reveal_caret();
                }
            }
            _ => {}
        }
    }

    /// Open a file's tab, or switch to it.
    pub fn open_file(&mut self, file: NodeKey) {
        let data = self.store.read(file).unwrap_or(&[]);
        if gos_compat::Kind::of(data).is_some() && core::str::from_utf8(data).is_err() {
            return self.requests.push(Request::Run(vec![self.store.path(file)]));
        }
        if let Some(i) = self.docs.iter().position(|d| d.file == file) {
            self.doc = i;
            return self.show_editor();
        }
        let Some(Ok(text)) = self.store.read(file).map(core::str::from_utf8) else {
            return self.say("不是文本文件，无法编辑");
        };
        let ext = extension(self.store.name(file)).to_ascii_lowercase();
        self.docs.push(Doc {
            file,
            buffer: Buffer::new(text),
            language: Language::of(&ext),
            extension: ext,
            scroll: 0,
            colors: Vec::new(),
            colored: None,
            warned: false,
        });
        self.doc = self.docs.len() - 1;
        self.store.set_open(file, true);
        self.show_editor();
    }

    fn show_editor(&mut self) {
        self.editor_in_view = true;
        self.focus = Focus::Editor;
        if let Some(doc) = self.docs.get(self.doc) {
            self.file = Some(doc.file);
        }
    }

    fn restore(&mut self, file: NodeKey, version: NodeKey) {
        if self.docs.iter().any(|d| d.file == file && d.buffer.is_modified()) {
            return self.say("该文件有未保存的修改，请先保存或关闭");
        }
        let restored = self.store.restore(file, version, self.clock);
        match self.report(restored) {
            Some(true) => {
                self.say("已还原；原内容仍在历史版本中");
                self.reload(file);
            }
            Some(false) => self.say("内容与当前版本相同"),
            None => {}
        }
    }

    fn reload(&mut self, file: NodeKey) {
        let text = self.store.read(file).and_then(|d| core::str::from_utf8(d).ok()).unwrap_or("");
        if let Some(doc) = self.docs.iter_mut().find(|d| d.file == file) {
            doc.buffer = Buffer::new(text);
            doc.colored = None;
        }
    }

    /// What file commands act on.
    fn targets(&self) -> Vec<NodeKey> {
        if self.focus == Focus::Scene && self.files_in_view && !self.editor_in_view {
            let keys = self.file_scene.selected().map(|i| NodeKey(self.file_scene.nodes[i].id as u32));
            keys.filter(|&k| matches!(self.store.kind(k), Some(NodeKind::File | NodeKind::Folder))).collect()
        } else {
            self.file.into_iter().collect()
        }
    }

    fn delete_targets(&mut self) {
        let targets = self.targets();
        if targets.is_empty() {
            let text = if self.files_in_view { "没有选中文件" } else { "内核节点不能从桌面删除" };
            return self.say(text);
        }
        for key in targets {
            // A parent may have taken it along.
            if self.store.kind(key).is_none() {
                continue;
            }
            let (name, gone) = (self.store.name(key).to_string(), self.store.is_inside(key, TRASH));
            let unsaved = self.docs.iter().any(|d| d.buffer.is_modified() && self.store.is_inside(d.file, key));
            if unsaved {
                self.say(format!("{name} 有未保存的修改，未删除"));
                continue;
            }
            let deleted = self.store.delete(key);
            if self.report(deleted).is_some() {
                self.say(format!("{name} {}", if gone { "已彻底删除" } else { "已移入回收站" }));
            }
        }
        self.after_removal();
    }

    /// Drop references to nodes that no longer exist or went to the trash.
    fn after_removal(&mut self) {
        let store = &self.store;
        let gone = |k: NodeKey| store.kind(k).is_none();
        let closed: Vec<NodeKey> =
            self.docs.iter().map(|d| d.file).filter(|&f| gone(f) || store.is_inside(f, TRASH)).collect();
        if gone(self.folder) {
            self.folder = ROOT;
        }
        self.file = self.file.filter(|&f| !gone(f));
        self.carried = self.carried.filter(|c| !gone(c.0));
        for file in closed {
            self.store.set_open(file, false);
            self.docs.retain(|d| d.file != file);
        }
        self.settle_tabs();
    }

    fn settle_tabs(&mut self) {
        self.doc = self.doc.min(self.docs.len().saturating_sub(1));
        if self.docs.is_empty() {
            self.editor_in_view = false;
            if self.focus == Focus::Editor {
                self.focus = Focus::Scene;
            }
        }
    }

    // ── Commands ─────────────────────────────────────────────────────────

    fn open_field(&mut self, kind: FieldKind, text: &str) {
        self.menu = None;
        self.requests.push(Request::CancelIme);
        self.field = Some(Field { kind, text: text.into() });
    }

    fn close_field(&mut self) {
        self.field = None;
        self.requests.push(Request::CancelIme);
    }

    fn in_editor(&self) -> bool {
        self.typing_in_editor()
    }

    fn buffer(&mut self) -> Option<&mut Buffer> {
        self.docs.get_mut(self.doc).map(|d| &mut d.buffer)
    }

    fn copy_text(&mut self, text: String) {
        if !text.is_empty() {
            self.clipboard = text.clone();
            self.requests.push(Request::Clipboard(text));
        }
    }

    pub fn run(&mut self, command: Command) {
        use Command as C;
        let editing = self.in_editor();
        match command {
            C::NewFile => self.open_field(FieldKind::NewFile, ""),
            C::NewFolder => self.open_field(FieldKind::NewFolder, ""),
            C::Search => {
                self.set_engine(true);
                self.project = true;
                self.open_field(FieldKind::Search, "");
            }
            C::CommandLine => self.open_field(FieldKind::Command, ""),
            C::Open => self.targets().into_iter().for_each(|k| self.open(k)),
            C::Rename | C::AddTag | C::Refer => {
                let Some(&key) = self.targets().first() else { return self.say("没有选中文件") };
                match command {
                    C::Rename if key == ROOT || key == TRASH => self.say(Error::Fixed.text()),
                    C::Rename => {
                        let name = self.store.name(key).to_string();
                        self.open_field(FieldKind::Rename(key), &name);
                    }
                    C::AddTag => self.open_field(FieldKind::Tag(key), ""),
                    _ => self.open_field(FieldKind::Refer(key), "/"),
                }
            }
            C::Delete => self.delete_targets(),
            C::Duplicate => {
                for key in self.targets() {
                    let into = self.store.parent(key).unwrap_or(ROOT);
                    let copied = self.store.copy_to(key, into, self.clock);
                    if let Some(copy) = self.report(copied) {
                        self.select_file(Some(copy));
                    }
                }
            }
            C::Copy | C::Cut if editing => {
                let Some(buffer) = self.buffer() else { return };
                let text = buffer.selected_text();
                if command == C::Cut && !text.is_empty() {
                    buffer.insert("");
                }
                self.copy_text(text);
            }
            C::Copy | C::Cut => {
                if let Some(&key) = self.targets().first().filter(|&&k| k != ROOT && k != TRASH) {
                    self.carried = Some((key, command == C::Cut));
                    self.say(format!("{} {}", if command == C::Cut { "已剪切" } else { "已复制" }, self.store.name(key)));
                }
            }
            C::Paste if editing => {
                let text = self.clipboard.clone();
                if let Some(buffer) = self.buffer().filter(|_| !text.is_empty()) {
                    buffer.insert(&text);
                }
            }
            C::Paste => {
                let Some((key, cut)) = self.carried else { return self.say("没有可粘贴的文件") };
                let pasted = if cut {
                    self.carried = None;
                    self.store.move_to(key, self.folder).map(|()| key)
                } else {
                    self.store.copy_to(key, self.folder, self.clock)
                };
                if let Some(new) = self.report(pasted) {
                    self.select_file(Some(new));
                }
            }
            C::EmptyTrash => {
                let n = self.store.empty_trash();
                self.after_removal();
                self.say(format!("已彻底删除 {n} 项"));
            }
            C::Save => self.save(),
            C::CloseTab => self.close_tab(),
            C::Undo if editing => drop(self.buffer().map(Buffer::undo)),
            C::Redo if editing => drop(self.buffer().map(Buffer::redo)),
            C::Undo => {
                if !self.scene().undo() {
                    self.say("没有可撤销的操作");
                }
            }
            C::Redo => {}
            C::SelectAll if editing => drop(self.buffer().map(Buffer::select_all)),
            C::SelectAll => {
                self.scene().nodes.iter_mut().for_each(|n| n.selected = true);
                self.adopt_scene_selection();
            }
            C::Find if self.editor_in_view && !self.docs.is_empty() => {
                let selected = self.buffer().map(|b| b.selected_text()).unwrap_or_default();
                let query = if selected.is_empty() || selected.contains('\n') { self.find.clone() } else { selected };
                self.open_field(FieldKind::Find, &query);
            }
            C::Find => self.run(C::Search),
            C::Replace if editing && !self.find.is_empty() => self.open_field(FieldKind::Replace, ""),
            C::Replace => self.say("请先用 Ctrl+F 输入要查找的内容"),
            C::Comment => {
                if let Some(doc) = self.docs.get_mut(self.doc).filter(|_| editing) {
                    if let Some(mark) = doc.language.map(|l| l.line_comment).filter(|m| !m.is_empty()) {
                        doc.buffer.toggle_comment(mark);
                    }
                }
            }
            C::ToggleConsole => {
                self.console = !self.console;
                self.hide_app();
                self.focus = if self.console { Focus::Shell } else { Focus::Scene };
                self.field = None;
            }
            C::Programs => {
                if self.apps.list.take().is_none() {
                    self.menu = None;
                    self.field = None;
                    self.list_programs();
                    self.requests.push(Request::FindPrograms);
                }
            }
            C::CloseApp => self.close_app(),
            C::ShowApps => self.show_apps(),
            C::ToggleEngine => self.set_engine(!self.engine),
            // The panels belong to the engine layout.
            C::ToggleHierarchy | C::ToggleInspector | C::ToggleProject | C::Maximize if !self.engine => {
                self.set_engine(true);
                match command {
                    C::ToggleHierarchy => self.hierarchy = true,
                    C::ToggleInspector => self.inspector = true,
                    C::ToggleProject => self.project = true,
                    _ => {}
                }
            }
            C::ToggleHierarchy => self.hierarchy = !self.hierarchy,
            C::ToggleInspector => self.inspector = !self.inspector,
            C::ToggleProject => self.project = !self.project,
            C::Maximize => {
                let show = !(self.hierarchy || self.inspector || self.project);
                (self.hierarchy, self.inspector, self.project) = (show, show, show);
            }
            C::Frame => {
                let area = self.view_area();
                self.scene().frame(area);
            }
            C::ResetView => {
                self.scene().camera = if self.engine { Camera::default() } else { Camera::desktop(self.scene().reach()) };
                self.spin = true;
            }
            C::Layout => {
                self.scene().checkpoint();
                self.scene().layout();
            }
            C::Labels => {
                let shown = &mut self.labels[usize::from(self.engine)];
                *shown = !*shown;
            }
            C::ShowScene => {
                self.editor_in_view = false;
                self.focus = Focus::Scene;
            }
            C::ShowEditor if self.docs.is_empty() => self.say("还没有打开的文件"),
            C::ShowEditor => self.show_editor(),
            C::SystemGraph | C::FileGraph => {
                self.files_in_view = command == C::FileGraph;
                self.picked_edge = None;
                self.editor_in_view = false;
                self.focus = Focus::Scene;
            }
            C::ToggleIme => self.requests.push(Request::ToggleIme),
            C::PowerOff | C::Reboot => {
                if self.has_unsaved() && !self.power_warned {
                    self.power_warned = true;
                    return self.say("有未保存的文件；再执行一次将放弃修改");
                }
                self.requests.push(if command == C::Reboot { Request::Reboot } else { Request::PowerOff });
            }
        }
        if editing {
            self.reveal_caret();
        }
    }

    fn save(&mut self) {
        let Some(doc) = self.docs.get(self.doc) else { return };
        let (file, text) = (doc.file, doc.buffer.text());
        let written = self.store.write(file, text.as_bytes(), "编辑", self.clock);
        if let Some(changed) = self.report(written) {
            self.docs[self.doc].buffer.mark_saved();
            self.docs[self.doc].warned = false;
            let version = self.store.versions(file).first().map_or(0, |v| v.number);
            let what = if changed { format!("已保存为 v{version}") } else { "内容没有变化".into() };
            self.say(what);
        }
    }

    fn close_tab(&mut self) {
        let Some(doc) = self.docs.get_mut(self.doc) else { return };
        if doc.buffer.is_modified() && !doc.warned {
            doc.warned = true;
            return self.say("有未保存的修改：Ctrl+S 保存，再按一次 Ctrl+W 放弃");
        }
        let file = self.docs.remove(self.doc).file;
        self.store.set_open(file, false);
        self.settle_tabs();
    }

    /// Text typed into the command line.
    fn command_line(&mut self, line: &str) {
        let (word, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let rest = rest.trim();
        match word {
            "" => {}
            "reset" => self.run(Command::ResetView),
            "layout" | "relayout" => self.run(Command::Layout),
            "console" => self.run(Command::ToggleConsole),
            "engine" => self.run(Command::ToggleEngine),
            "files" => self.run(Command::FileGraph),
            "system" => self.run(Command::SystemGraph),
            "savecolors" => self.requests.push(Request::SaveColors),
            "poweroff" | "shutdown" => self.run(Command::PowerOff),
            "reboot" => self.run(Command::Reboot),
            "color" => {
                let mut numbers = rest.split_whitespace().map(str::parse::<usize>);
                match (numbers.next(), numbers.next()) {
                    (Some(Ok(node)), Some(Ok(color))) if node < self.colors.len() && color < 4 => {
                        self.colors[node] = color as u8;
                        self.rebuild_system_scene();
                    }
                    _ => self.say("用法：color <节点号> <0-3>"),
                }
            }
            "open" => match self.store.resolve(rest) {
                Some(key) => self.open(key),
                None => self.say(Error::NotFound.text()),
            },
            "run" => match gos_compat::words(rest) {
                words if words.is_empty() => self.run(Command::Programs),
                words => self.requests.push(Request::Run(words)),
            },
            "programs" | "apps" => self.run(Command::Programs),
            "find" => {
                self.show_files();
                self.search = rest.into();
                self.say(format!("找到 {} 项", self.entries().len()));
            }
            "help" => self.say(
                "命令：run <程序> <参数>  open <路径>  find <文字>  files  system  engine  console  layout  reset  color  savecolors  reboot  poweroff",
            ),
            _ => self.say(format!("未知命令 {word}，输入 help 查看")),
        }
    }

    // ── Keyboard ─────────────────────────────────────────────────────────

    fn key(&mut self, press: KeyPress, held: u16) {
        if self.menu.is_some() {
            if press.key == Key::Named(Named::Escape) {
                self.menu = None;
            }
            return;
        }
        if self.focus == Focus::App && self.field.is_none() {
            return self.app_key(press);
        }
        if self.apps.list.is_some() && press.key == Key::Named(Named::Escape) {
            self.apps.list = None;
            return;
        }
        if let Some(command) = self.shortcut(press) {
            // A field keeps its own copy and paste keys.
            if self.field.is_none() || !matches!(command, Command::Copy | Command::Cut | Command::SelectAll) {
                if self.field.is_some() && command == Command::Paste {
                    let text = self.clipboard.replace('\n', " ");
                    self.type_field(&text);
                } else {
                    self.run(command);
                }
            }
            return;
        }
        if press.has(CTRL) {
            return;
        }
        if self.field.is_some() {
            return self.field_key(press);
        }
        match self.focus {
            Focus::Editor if self.in_editor() => self.editor_key(press),
            Focus::Shell => {
                // The terminal gets its keys from the graph; only these come here.
                if matches!(press.key, Key::Named(Named::Escape) | Key::Char('`')) {
                    self.run(Command::ToggleConsole);
                }
            }
            Focus::Files => self.files_key(press),
            _ => self.scene_key(press, held),
        }
    }

    fn shortcut(&self, press: KeyPress) -> Option<Command> {
        use Command::*;
        if self.focus == Focus::Shell && self.field.is_none() {
            return None;
        }
        let shift = press.has(SHIFT);
        if !press.has(CTRL) {
            return match press.key {
                Key::Named(Named::F2) => Some(Rename),
                Key::Char(' ') if shift && !self.text_entry() => Some(Maximize),
                _ => None,
            };
        }
        Some(match press.key {
            Key::Char('n' | 'N') => if shift { NewFolder } else { NewFile },
            Key::Char('s' | 'S') => Save,
            Key::Char('w' | 'W') => CloseTab,
            Key::Char('z' | 'Z') => if shift { Redo } else { Undo },
            Key::Char('y' | 'Y') => Redo,
            Key::Char('a' | 'A') => SelectAll,
            Key::Char('c' | 'C') => if shift { ToggleConsole } else { Copy },
            Key::Char('x' | 'X') => Cut,
            Key::Char('v' | 'V') => Paste,
            Key::Char('d' | 'D') => Duplicate,
            Key::Char('e' | 'E') => ToggleEngine,
            Key::Char('f' | 'F') => Find,
            Key::Char('h' | 'H') => Replace,
            Key::Char('p' | 'P') => Search,
            Key::Char('/' | '?') => Comment,
            Key::Char('1') => ShowScene,
            Key::Char('2') => ShowEditor,
            Key::Char('3') => ToggleInspector,
            Key::Char('4') => ToggleHierarchy,
            Key::Char('5') => ToggleProject,
            Key::Char(' ') => ToggleIme,
            Key::Char('`') => ShowApps,
            _ => return None,
        })
    }

    fn scene_key(&mut self, press: KeyPress, held: u16) {
        // While flying, these letters steer.
        if self.is_flying() || held & ALT != 0 {
            return;
        }
        let mut pan = |dx: f32, dy: f32| self.scene().camera.pan(dx, dy);
        match press.key {
            Key::Char('q' | 'Q') => self.tool = Tool::Hand,
            Key::Char('w' | 'W') => self.tool = Tool::Move,
            Key::Char('e' | 'E') => self.tool = Tool::Rotate,
            Key::Char('r' | 'R') => self.tool = Tool::Scale,
            Key::Char('f' | 'F') => self.run(Command::Frame),
            Key::Char('l' | 'L') => self.run(Command::Labels),
            Key::Char('`') => self.run(Command::ToggleConsole),
            Key::Char('/') | Key::Named(Named::Enter) => self.run(Command::CommandLine),
            Key::Named(Named::Tab) => {
                self.run(if self.files_in_view { Command::SystemGraph } else { Command::FileGraph })
            }
            Key::Named(Named::Delete) => self.delete_targets(),
            Key::Named(Named::Escape) => {
                self.picked_edge = None;
                self.select_in_scene(None, false);
            }
            Key::Named(Named::Left) => pan(40.0, 0.0),
            Key::Named(Named::Right) => pan(-40.0, 0.0),
            Key::Named(Named::Up) => pan(0.0, 40.0),
            Key::Named(Named::Down) => pan(0.0, -40.0),
            _ => {}
        }
    }

    fn files_key(&mut self, press: KeyPress) {
        let entries = self.entries();
        let at = entries.iter().position(|&e| Some(e) == self.file);
        let go = |desk: &mut Desk, i: usize| {
            if let Some(&key) = entries.get(i.min(entries.len().saturating_sub(1))) {
                desk.select_file(Some(key));
                let rows = desk.entry_rows();
                let i = i.min(entries.len() - 1);
                desk.entries_scroll = desk.entries_scroll.clamp((i + 1).saturating_sub(rows), i);
            }
        };
        match press.key {
            Key::Named(Named::Up) => go(self, at.unwrap_or(0).saturating_sub(1)),
            Key::Named(Named::Down) => go(self, at.map_or(0, |i| i + 1)),
            Key::Named(Named::Enter) => self.run(Command::Open),
            Key::Named(Named::Delete) => self.delete_targets(),
            Key::Named(Named::Backspace) => {
                let up = if self.search.is_empty() { self.store.parent(self.folder) } else { Some(self.folder) };
                self.enter_folder(up.unwrap_or(ROOT));
            }
            Key::Named(Named::Escape) => {
                self.search.clear();
                self.file = None;
            }
            Key::Char('`') => self.run(Command::ToggleConsole),
            _ => {}
        }
    }

    fn type_field(&mut self, text: &str) {
        let Some(field) = &mut self.field else { return };
        if field.text.len() + text.len() <= 200 {
            field.text.push_str(text);
        }
        if field.kind == FieldKind::Search {
            self.search = field.text.clone();
            self.entries_scroll = 0;
        }
    }

    fn field_key(&mut self, press: KeyPress) {
        match press.key {
            Key::Char(c) => self.type_field(c.encode_utf8(&mut [0; 4])),
            Key::Named(Named::Backspace) => {
                if let Some(field) = &mut self.field {
                    field.text.pop();
                }
                self.type_field("");
            }
            Key::Named(Named::Escape) => {
                if self.field.as_ref().is_some_and(|f| f.kind == FieldKind::Search) {
                    self.search.clear();
                }
                self.close_field();
            }
            Key::Named(Named::Enter) => self.submit_field(press.has(SHIFT)),
            _ => {}
        }
    }

    fn submit_field(&mut self, backwards: bool) {
        let Some(Field { kind, text }) = self.field.take() else { return };
        self.requests.push(Request::CancelIme);
        match kind {
            FieldKind::Command => {
                self.message.1 = 0;
                self.command_line(&text);
                if self.message().is_none() && !text.trim().is_empty() {
                    self.say(format!("> {}   OK", text.trim()));
                }
            }
            FieldKind::Search => {
                self.focus = Focus::Files;
                self.file = self.entries().first().copied();
            }
            FieldKind::Find => {
                self.find = text.clone();
                let found = self.buffer().is_some_and(|b| b.find(&text, backwards));
                let total = self.buffer().map_or(0, |b| b.matches(&text).len());
                self.say(if found { format!("共 {total} 处；回车下一处，Shift+回车上一处，Esc 结束") } else { "没有找到".into() });
                self.reveal_caret();
                self.field = Some(Field { kind, text });
            }
            FieldKind::Replace => {
                let find = self.find.clone();
                let n = self.buffer().map_or(0, |b| b.replace_all(&find, &text));
                self.say(format!("替换了 {n} 处"));
            }
            _ if text.is_empty() => {}
            FieldKind::NewFile | FieldKind::NewFolder => {
                let created = if kind == FieldKind::NewFile {
                    self.store.create_file(self.folder, &text, b"", self.clock)
                } else {
                    self.store.create_folder(self.folder, &text, self.clock)
                };
                match self.report(created) {
                    Some(key) => {
                        self.show_new_file();
                        self.select_file(Some(key));
                        if kind == FieldKind::NewFile {
                            self.open_file(key);
                        }
                    }
                    None => self.field = Some(Field { kind, text }),
                }
            }
            FieldKind::Rename(key) => {
                let renamed = self.store.rename(key, &text);
                if self.report(renamed).is_none() {
                    self.field = Some(Field { kind, text });
                } else if let Some(doc) = self.docs.iter_mut().find(|d| d.file == key) {
                    doc.extension = extension(&text).to_ascii_lowercase();
                    doc.language = Language::of(&doc.extension);
                    doc.colored = None;
                }
            }
            FieldKind::Tag(key) => {
                let tagged = self.store.toggle_tag(key, &text);
                self.report(tagged);
            }
            FieldKind::Refer(key) => {
                let to = self.store.resolve(&text).ok_or(Error::NotFound);
                let linked = to.and_then(|to| self.store.toggle_reference(key, to));
                self.report(linked);
            }
        }
    }

    fn editor_key(&mut self, press: KeyPress) {
        let shift = press.has(SHIFT);
        if !self.offers.is_empty() {
            let n = self.offers.len();
            match press.key {
                Key::Named(Named::Tab) if !shift => return self.accept_offer(),
                Key::Named(Named::Escape) => return self.dismiss_offers(),
                Key::Named(Named::Down) if press.has(ALT) => return self.offer = (self.offer + 1) % n,
                Key::Named(Named::Up) if press.has(ALT) => return self.offer = (self.offer + n - 1) % n,
                _ => {}
            }
        }
        let page = self.text_rows().max(2) - 1;
        let Some(buffer) = self.buffer() else { return };
        match press.key {
            Key::Char(c) => buffer.type_text(c.encode_utf8(&mut [0; 4])),
            Key::Named(named) => match named {
                Named::Enter => buffer.newline(),
                Named::Tab if shift => buffer.outdent(),
                Named::Tab => buffer.indent(),
                Named::Backspace => buffer.backspace(),
                Named::Delete => buffer.delete(),
                Named::Left if press.has(ALT) => buffer.move_caret(Motion::WordLeft, shift),
                Named::Right if press.has(ALT) => buffer.move_caret(Motion::WordRight, shift),
                Named::Left => buffer.move_caret(Motion::Left, shift),
                Named::Right => buffer.move_caret(Motion::Right, shift),
                Named::Up => buffer.move_caret(Motion::Up(1), shift),
                Named::Down => buffer.move_caret(Motion::Down(1), shift),
                Named::PageUp => buffer.move_caret(Motion::Up(page), shift),
                Named::PageDown => buffer.move_caret(Motion::Down(page), shift),
                Named::Home => buffer.move_caret(Motion::LineStart, shift),
                Named::End => buffer.move_caret(Motion::LineEnd, shift),
                Named::Escape => {
                    let caret = buffer.caret();
                    buffer.place(caret, false);
                }
                _ => {}
            },
        }
        self.reveal_caret();
    }

    // ── Editor ───────────────────────────────────────────────────────────

    /// Code templates for what stands before the caret.
    fn refresh_offers(&mut self, ime: &Engine) {
        let old = self.offers.first().map(|t| t.trigger);
        self.offers.clear();
        if self.field.is_none() && self.typing_in_editor() && !ime.is_composing() {
            let doc = &self.docs[self.doc];
            let typed = doc.buffer.typed_prefix();
            if typed.len() >= 2 && !doc.buffer.has_selection() && self.dismissed != Some(doc.buffer.revision()) {
                self.offers = templates(&doc.extension, typed);
                self.offers.truncate(6);
            }
        }
        if self.offers.first().map(|t| t.trigger) != old {
            self.offer = 0;
        }
        self.offer = self.offer.min(self.offers.len().saturating_sub(1));
    }

    fn dismiss_offers(&mut self) {
        self.dismissed = self.buffer().map(|b| b.revision());
    }

    fn accept_offer(&mut self) {
        let Some(offer) = self.offers.get(self.offer).copied() else { return };
        if let Some(buffer) = self.buffer() {
            let typed = buffer.typed_prefix().chars().count();
            buffer.insert_template(typed, offer.text);
        }
        self.dismiss_offers();
        self.reveal_caret();
    }

    pub(crate) fn text_rows(&self) -> usize {
        (self.text_area.h / crate::ui::LINE).max(1) as usize
    }

    fn reveal_caret(&mut self) {
        let rows = self.text_rows();
        if let Some(doc) = self.docs.get_mut(self.doc) {
            let line = doc.buffer.caret().line;
            doc.scroll = doc.scroll.clamp((line + 1).saturating_sub(rows), line);
        }
    }

    /// Text position at a screen position.
    fn text_pos(&self, x: f32, y: f32) -> Pos {
        let Some(doc) = self.docs.get(self.doc) else { return Pos::default() };
        let area = self.text_area;
        let row = (y as i32 - area.y).max(0) / crate::ui::LINE;
        let line = (doc.scroll + row as usize).min(doc.buffer.lines().len() - 1);
        let mut left = x as i32 - area.x + self.text_shift(doc);
        let mut col = 0;
        for c in doc.buffer.lines()[line].chars() {
            let w = 8 * gos_edit::width(c) as i32;
            if left < w / 2 {
                break;
            }
            left -= w;
            col += 1;
        }
        Pos::new(line, col)
    }

    /// Pixels scrolled off to the left so that the caret stays visible.
    pub(crate) fn text_shift(&self, doc: &Doc) -> i32 {
        let caret = doc.buffer.caret();
        let before: i32 = doc.buffer.lines()[caret.line].chars().take(caret.col).map(|c| 8 * gos_edit::width(c) as i32).sum();
        let room = self.text_area.w - 48;
        if before <= room { 0 } else { (before - room + 159) / 160 * 160 }
    }
}

/// FNV-1a, to notice changed terminal text.
fn gos_hash(cells: &[u16]) -> u64 {
    cells.iter().fold(0xCBF2_9CE4_8422_2325, |h, &c| (h ^ u64::from(c)).wrapping_mul(0x100_0000_01B3))
}
