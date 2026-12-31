#![no_std]
//! The desktop's place in the kernel graph.
//!
//! `gos-desk` draws and interprets input but knows no runtime.  This crate owns
//! it and turns what it decides into graph operations:
//!
//! * `input.focus -[Use]-> shell | scene | files | editor` is the keyboard
//!   focus.  Moving the edge, by a click or by a Cypher statement, moves the
//!   focus.
//! * `files.store -[Mount]-> disk.volume` exists while the file graph is backed
//!   by a disk; without it files last until power-off.
//! * `editor.entry -[Mount]-> clipboard.mount` carries copied text both ways.
//! * `input.focus` can also use `compat.console`, the terminal of the Linux or
//!   Windows program in front; `k-compat` describes the edges of programs.
//! * A Spawn signal to `scene.view`, `files.store` or `editor.entry` shows it.
//!
//! [`service`] does everything that takes the runtime's lock.  [`frame`] runs
//! inside the kernel's render path and must not.

extern crate alloc;

mod disk;
mod nodes;
mod programs;
mod system;

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::Ordering::Relaxed;

use gos_desk::{Command, Desk, Focus, Info, Input, Request, CONSOLE_COLS, CONSOLE_ROWS};
use gos_files::volume::VolumeError;
use gos_files::Store;
use gos_hal::keys;
use gos_protocol::keys::{Key, KeyPress, Named, CTRL};
use gos_protocol::{
    INPUT_KEY_DOWN, INPUT_KEY_PAGE_DOWN, INPUT_KEY_PAGE_UP, INPUT_KEY_UP, Signal, VectorAddress, CLIPBOARD_DATA_BEGIN, CLIPBOARD_DATA_COMMIT, IME_CONTROL_DESKTOP_CANCEL,
    IME_CONTROL_DESKTOP_TOGGLE, INPUT_CONTROL_FOCUS,
};

pub use nodes::*;

const TICKS_PER_SECOND: u64 = 120;
/// The desktop's 1280 pixels need less travel than a text screen's 80 columns.
const MOUSE_SENSITIVITY: f32 = 2.0;
const CONSOLE: usize = CONSOLE_COLS * CONSOLE_ROWS;

struct Session {
    desk: Desk,
    volume: disk::Backing,
    sandbox: programs::Sandbox,
    requests: Vec<Request>,
    /// Graph epoch the desktop has seen.
    epoch: u64,
    refreshed: u64,
    /// Target of the focus edge, and a move that is on its way.
    focus: u8,
    moving: Option<u8>,
    /// Signals sent to the input method, and when the last one was.
    asked: (u32, u64),
    /// Clipboard contents already taken over.
    commits: usize,
    synced: u64,
    /// Seconds since 1970 at tick 0; 0 without a clock.
    boot_time: u64,
    console: Vec<u16>,
    off: Option<Request>,
}

static SESSION: spin::Mutex<Option<Session>> = spin::Mutex::new(None);

fn code(focus: Focus) -> u8 {
    match focus {
        Focus::Scene => keys::FOCUS_SCENE,
        Focus::Files => keys::FOCUS_FILES,
        Focus::Editor => keys::FOCUS_EDITOR,
        Focus::Shell => keys::FOCUS_SHELL,
        Focus::App => keys::FOCUS_APP,
    }
}

/// Mount the disk and build the desktop.  Call once, after the heap is up.
pub fn start(log: &mut dyn Write) {
    let ticks = gos_runtime::pit_tick_count();
    let now = gos_hal::rtc::now();
    let (volume, store) = disk::mount();
    let _ = writeln!(
        log,
        "DESK disk={} files={} clock={now}",
        match &volume {
            disk::Backing::Mounted { damaged: false, .. } => "mounted",
            disk::Backing::Mounted { damaged: true, .. } => "mounted, last change damaged",
            disk::Backing::Absent => "none",
            disk::Backing::Foreign => "foreign",
            disk::Backing::Broken => "unreadable",
        },
        store.as_ref().map_or(0, |s| s.graph().nodes().count()),
    );
    let store = store.unwrap_or_else(|| Store::new());
    for (reading, word, weight) in store.learned() {
        k_ime::teach(reading, word, weight);
    }
    let mut desk = Desk::new(store);
    match &volume {
        disk::Backing::Mounted { damaged: true, .. } => desk.say("上次关机时有一次写入未完成，已忽略那一条记录"),
        disk::Backing::Mounted { .. } => {}
        disk::Backing::Absent => desk.say("没有磁盘：文件只保存在内存中，关机后消失"),
        disk::Backing::Foreign => desk.say("磁盘不是 GOS 卷，未改动它；文件只保存在内存中"),
        disk::Backing::Broken => desk.say("磁盘无法读取；文件只保存在内存中"),
    }
    if matches!(volume, disk::Backing::Mounted { .. }) {
        nodes::connect_disk();
    }
    let (sandbox, first) = programs::Sandbox::new();
    let _ = writeln!(log, "COMPAT share={}", if sandbox.has_share() { "yes" } else { "none" });
    let mut session = Session {
        desk,
        volume,
        sandbox,
        requests: Vec::new(),
        epoch: 0,
        refreshed: ticks,
        focus: keys::FOCUS_SCENE,
        moving: None,
        asked: (k_ime::answered(), ticks),
        commits: k_shell::clipboard_commits(),
        synced: ticks,
        boot_time: now.saturating_sub(ticks / TICKS_PER_SECOND),
        console: alloc::vec![0; CONSOLE],
        off: None,
    };
    let _ = post(FOCUS_VEC, Signal::Control { cmd: INPUT_CONTROL_FOCUS, val: keys::FOCUS_SCENE });
    session.look_at_graph(ticks);
    if let Some(colors) = disk::load_colors(&mut session.volume).filter(|c| c.len() == session.desk.colors().len()) {
        session.desk.set_colors(&colors);
    }
    if let Some(line) = first {
        session.sandbox.start(&mut session.desk, &gos_compat::words(&line), ticks, true);
    }
    *SESSION.lock() = Some(session);
}

fn post(to: VectorAddress, signal: Signal) -> bool {
    gos_runtime::post_signal(to, signal).is_ok()
}

/// Exchange state with the graph and the disk.  Call between supervisor cycles.
/// Returns true if there are more keys to handle after another cycle.
pub fn service() -> bool {
    let mut guard = SESSION.lock();
    let Some(s) = guard.as_mut() else { return false };
    let ticks = gos_runtime::pit_tick_count();

    if let Some(view) = nodes::take_activated() {
        s.show(view);
    }
    s.sandbox.set_clock(s.clock(ticks));
    let starting = s.sandbox.service(&mut s.desk, ticks);
    s.look_at_graph(ticks);
    for request in core::mem::take(&mut s.requests) {
        s.carry_out(request);
    }
    let more = s.type_keys(ticks);
    s.move_focus();
    keys::mirror_focus(s.focus());
    s.exchange_clipboard();
    for (reading, word) in k_ime::take_learned() {
        s.desk.store.learn(&reading, &word);
    }
    if s.off.is_some() || ticks.wrapping_sub(s.synced) >= TICKS_PER_SECOND {
        s.synced = ticks;
        if let Err(e) = disk::sync(&mut s.volume, &mut s.desk.store) {
            s.desk.say(match e {
                VolumeError::Full => "磁盘已满，最近的修改未写入",
                _ => "写入磁盘失败，最近的修改只在内存中",
            });
            // A failed write must not turn into a lost one: stay on.
            s.off = None;
        }
    }
    match s.off.take() {
        Some(request) => {
            if request == Request::Reboot {
                power::reboot();
            } else {
                power::off();
            }
            s.desk.say("这台机器不支持软件关机或重启；文件已保存，可以直接断电");
        }
        None => {}
    }
    more || starting
}

/// Let programs run until something else has to be done.  Returns false if
/// they all wait.
pub fn run_programs() -> bool {
    let mut guard = SESSION.lock();
    guard.as_mut().is_some_and(|s| s.sandbox.run(&mut s.desk.store))
}

/// Output of the program that the launcher asked for.
pub fn take_output() -> Vec<u8> {
    SESSION.lock().as_mut().map(|s| s.sandbox.take_output()).unwrap_or_default()
}

impl Session {
    /// Seconds since 1970, or 0.
    fn clock(&self, ticks: u64) -> u64 {
        if self.boot_time == 0 { 0 } else { self.boot_time + ticks / TICKS_PER_SECOND }
    }

    fn focus(&self) -> u8 {
        code(self.desk.focus())
    }

    /// Send a signal to the input method.  Until it is answered, no further key
    /// is looked at: the answer can change what that key means.
    fn ask_ime(&mut self, signal: Signal) {
        if post(k_ime::NODE_VEC, signal) {
            self.asked = (self.asked.0.wrapping_add(1), gos_runtime::pit_tick_count());
        }
    }

    /// Hand the desktop its keys one by one, by way of the input method while
    /// text is being composed.  Returns true if it has to wait for an answer.
    fn type_keys(&mut self, ticks: u64) -> bool {
        loop {
            if self.asked.0 != k_ime::answered() {
                if ticks.saturating_sub(self.asked.1) < TICKS_PER_SECOND / 2 {
                    return true;
                }
                self.asked.0 = k_ime::answered(); // its node is down; type without it
            }
            let press = if let Some(press) = keys::COMPOSED.pop() {
                press
            } else if let Some(press) = keys::DESKTOP.pop() {
                let text = self.desk.text_entry();
                if press.key == Key::Named(Named::ShiftTap) {
                    if text {
                        self.carry_out(Request::ToggleIme);
                    }
                    continue;
                }
                if text && k_ime::composes() {
                    keys::COMPOSE.push(press);
                    self.ask_ime(Signal::Data { from: FOCUS_VEC.as_u64(), byte: 0 });
                    continue;
                }
                press
            } else {
                return false;
            };
            // Typed before the keyboard driver knew that the shell has the focus.
            let leaves = matches!(press.key, Key::Named(Named::Escape) | Key::Char('`'));
            if self.focus() == keys::FOCUS_SHELL && !leaves {
                shell_byte(press).into_iter().for_each(k_ps2::inject_byte);
                continue;
            }
            self.desk.press(press, keys::HELD.load(Relaxed));
            for request in self.desk.take_requests() {
                self.carry_out(request);
            }
        }
    }

    /// Take over a changed kernel graph.
    fn look_at_graph(&mut self, ticks: u64) {
        let epoch = gos_runtime::graph_epoch();
        let changed = epoch != self.epoch;
        if !changed && ticks.wrapping_sub(self.refreshed) < TICKS_PER_SECOND {
            return;
        }
        (self.epoch, self.refreshed) = (epoch, ticks);
        let (nodes, edges) = system::snapshot(|vector| self.sandbox.name_of(vector));
        self.desk.set_system(nodes, edges);
        if changed {
            self.desk.set_palette(system::palette());
        }

        let Some(target) = nodes::focused() else { return };
        if target == self.focus && self.moving.is_none() {
            return;
        }
        if self.moving == Some(target) {
            self.moving = None;
        } else if target != self.focus {
            // Someone else moved the edge.
            self.moving = None;
            self.show(target);
        }
        self.focus = target;
    }

    fn show(&mut self, view: u8) {
        if code(self.desk.focus()) == view {
            return;
        }
        match view {
            keys::FOCUS_SHELL => {
                if self.desk.console_shown() {
                    self.desk.run(Command::ToggleConsole);
                }
                self.desk.run(Command::ToggleConsole);
            }
            keys::FOCUS_EDITOR => self.desk.run(Command::ShowEditor),
            keys::FOCUS_FILES => self.desk.show_files(),
            keys::FOCUS_APP => self.desk.show_apps(),
            _ => self.desk.run(Command::ShowScene),
        }
    }

    fn move_focus(&mut self) {
        let wanted = code(self.desk.focus());
        if wanted == self.moving.unwrap_or(self.focus) {
            return;
        }
        if post(FOCUS_VEC, Signal::Control { cmd: INPUT_CONTROL_FOCUS, val: wanted }) {
            self.moving = Some(wanted);
        }
    }

    fn exchange_clipboard(&mut self) {
        if let Some(text) = nodes::take_pasted() {
            self.desk.set_clipboard(text);
        }
        let commits = k_shell::clipboard_commits();
        if commits != self.commits {
            self.commits = commits;
            // The clipboard node answers with one Data signal per byte.
            post(k_shell::CLIPBOARD_NODE_VEC, Signal::Call { from: EDITOR_VEC.as_u64() });
        }
    }

    fn carry_out(&mut self, request: Request) {
        match request {
            Request::ToggleIme => {
                self.ask_ime(Signal::Control { cmd: IME_CONTROL_DESKTOP_TOGGLE, val: 0 });
            }
            Request::CancelIme => {
                self.ask_ime(Signal::Control { cmd: IME_CONTROL_DESKTOP_CANCEL, val: 0 });
            }
            Request::SaveColors => {
                let saved = disk::save_colors(&mut self.volume, self.desk.colors());
                self.desk.say(if saved { "颜色已保存" } else { "没有 GOS 磁盘，颜色未保存" });
            }
            Request::Clipboard(text) => self.publish(&text),
            Request::FindPrograms => self.desk.set_programs(self.sandbox.find_programs()),
            Request::Run(line) => self.sandbox.start(&mut self.desk, &line, gos_runtime::pit_tick_count(), false),
            Request::AppKey(session, press) => self.sandbox.press(&mut self.desk.store, session, press),
            Request::PasteApp(session, text) => self.sandbox.paste(session, &text),
            Request::ScrollApp(session, lines) => self.sandbox.scroll(session, lines),
            Request::CloseApp(session) => self.sandbox.close(&mut self.desk.store, session),
            Request::CopyApp(session) => {
                if let Some(text) = self.sandbox.text(session) {
                    self.desk.set_clipboard(text.clone());
                    self.publish(&text);
                    self.desk.say("已复制终端中的文字");
                }
            }
            Request::PowerOff | Request::Reboot => self.off = Some(request),
        }
    }

    /// Hand copied text to the clipboard node.  Longer texts stay whole inside
    /// the desktop; the node could only keep a truncated copy.
    fn publish(&mut self, text: &str) {
        let framing = |b: &u8| matches!(b, CLIPBOARD_DATA_BEGIN..=0xFF);
        if text.is_empty() || text.len() > k_shell::CLIPBOARD_MAX_BYTES || text.as_bytes().iter().any(framing) {
            return;
        }
        let send = |byte| post(k_shell::CLIPBOARD_NODE_VEC, Signal::Data { from: EDITOR_VEC.as_u64(), byte });
        send(CLIPBOARD_DATA_BEGIN);
        for byte in text.bytes() {
            send(byte);
        }
        if send(CLIPBOARD_DATA_COMMIT) {
            self.commits += 1; // our own; no need to fetch it back
        }
    }
}

/// The byte the keyboard driver would have sent to the shell.
fn shell_byte(press: KeyPress) -> Option<u8> {
    Some(match press.key {
        Key::Char(c) if press.has(CTRL) => c as u8 & 0x1F,
        Key::Char(c) => u8::try_from(c).ok().filter(u8::is_ascii)?,
        Key::Named(name) => match name {
            Named::Backspace => 0x08,
            Named::Tab => b'\t',
            Named::Enter => b'\n',
            Named::Delete => 0x7F,
            Named::Up => INPUT_KEY_UP,
            Named::Down => INPUT_KEY_DOWN,
            Named::PageUp => INPUT_KEY_PAGE_UP,
            Named::PageDown => INPUT_KEY_PAGE_DOWN,
            _ => return None,
        },
    })
}

/// Feed the desktop this frame's mouse input and draw.  Returns whether it drew.
/// Takes no runtime lock.
pub fn frame(pixels: &mut [u32], depth: &mut [f32]) -> bool {
    let mut guard = SESSION.lock();
    let Some(s) = guard.as_mut() else { return false };
    let ticks = gos_runtime::pit_tick_count();
    let (dx, dy, buttons) = k_mouse::take_motion();
    if s.desk.console_shown() {
        read_console(&mut s.console);
    }
    let (used, _, total) = k_heap::heap_stats();
    let clock = s.clock(ticks);
    let apps = s.sandbox.windows();
    let info = Info { heap: (used, total), disk: s.volume.used() };
    let (drew, requests) = k_ime::with_desktop(|ime| {
        let input = Input {
            dx: dx as f32 * MOUSE_SENSITIVITY,
            dy: -dy as f32 * MOUSE_SENSITIVITY,
            wheel: k_mouse::take_wheel(),
            buttons,
            held: keys::HELD.load(Relaxed),
            ticks,
            clock,
            ime,
            console: &s.console,
            apps: &apps,
            info,
        };
        s.desk.frame(&input, pixels, depth)
    });
    s.requests.extend(requests);
    drew
}

/// Copy the shell's text screen.
fn read_console(cells: &mut [u16]) {
    let text = (gos_hal::phys::phys_offset() + 0xB8000) as *const u16;
    for (i, cell) in cells.iter_mut().enumerate().take(CONSOLE) {
        // SAFETY: the VGA text buffer, 80 by 25 cells, inside the physical
        // memory window; volatile because it is device memory.
        *cell = unsafe { text.add(i).read_volatile() };
    }
}

mod power {
    use x86_64::instructions::port::Port;

    /// Returns if the machine does not support it.
    pub fn off() {
        // SAFETY: the ACPI power-management port of gos-vm and QEMU's PIIX4
        // (0x604), then of older QEMU and Bochs.
        unsafe {
            Port::<u16>::new(0x604).write(0x2000);
            Port::<u16>::new(0xB004).write(0x2000);
        }
    }

    pub fn reboot() {
        // SAFETY: the keyboard controller's pulse on the reset line.
        unsafe { Port::<u8>::new(0x64).write(0xFE) };
    }
}

/// Text collected from clipboard bytes; anything but UTF-8 is dropped.
fn text_of(bytes: Vec<u8>) -> Option<String> {
    String::from_utf8(bytes).ok().filter(|t| !t.is_empty())
}
