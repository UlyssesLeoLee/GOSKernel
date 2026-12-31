//! Linux and Windows programs on the desktop: the list to start them from and
//! the window with the terminal of the one in front.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use gos_compat::{Kind, Screen, COLORS, COLS, ROWS};
use gos_files::NodeKind;
use gos_protocol::keys::{Key, KeyPress, Named, CTRL, SHIFT};

use crate::canvas::{Canvas, Rect, SCREEN};
use crate::desk::{Command, Desk, Focus, Hit, Request};
use crate::ui::{ACCENT, DIM, EDGE, HEAD, LINE, PANEL, SELECT, TAB, TEXT};
use crate::W;

/// A program that was started and whose window is not closed.
#[derive(Clone, Copy)]
pub struct App<'a> {
    pub session: u32,
    pub name: &'a str,
    /// Exit code of a program that has ended.
    pub ended: Option<i32>,
    pub screen: &'a Screen,
}

/// A program that can be started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub path: String,
    pub kind: Kind,
}

/// Rows of the list of programs.
const LISTED: usize = 18;

#[derive(Default)]
pub(crate) struct Apps {
    /// Programs that the kernel found outside the file graph.
    shared: Vec<Program>,
    /// The list, while it is open.
    pub list: Option<Vec<Program>>,
    scroll: usize,
    /// Open windows and whether their programs have ended, as of this frame.
    windows: Vec<(u32, String, bool)>,
    front: Option<u32>,
    /// The window in front is hidden.
    hidden: bool,
}

impl Apps {
    pub fn window_name(&self, i: usize) -> Option<&str> {
        self.windows.get(i).map(|w| w.1.as_str())
    }
}

impl Desk {
    /// The program whose window can be seen.
    pub fn app_shown(&self) -> Option<u32> {
        self.apps.front.filter(|_| !self.apps.hidden)
    }

    /// Bring a program's window to the front and give it the keyboard.
    pub fn show_app(&mut self, session: u32, name: &str) {
        if !self.apps.windows.iter().any(|w| w.0 == session) {
            self.apps.windows.push((session, name.into(), false));
        }
        self.apps.front = Some(session);
        self.apps.hidden = false;
        self.apps.list = None;
        self.menu = None;
        self.field = None;
        self.console = false;
        self.focus = Focus::App;
        self.settle_soon();
    }

    /// Show the window that was in front last, or the list when there is none.
    pub fn show_apps(&mut self) {
        match self.apps.front {
            Some(session) => self.show_app(session, ""),
            None => self.run(Command::Programs),
        }
    }

    pub(crate) fn hide_app(&mut self) {
        self.apps.hidden = true;
        if self.focus == Focus::App {
            self.focus = Focus::Scene;
        }
    }

    /// Programs outside the file graph.
    pub fn set_programs(&mut self, programs: Vec<Program>) {
        self.apps.shared = programs;
        if self.apps.list.is_some() {
            self.list_programs();
        }
    }

    pub(crate) fn list_programs(&mut self) {
        let kind = |key: gos_files::NodeKey| {
            let inside = self.store.kind(key) == Some(NodeKind::File) && !self.store.is_inside(key, gos_files::TRASH);
            let kind = Kind::of(self.store.read(key).filter(|_| inside)?)?;
            Some(Program { path: self.store.path(key), kind })
        };
        let mut list: Vec<Program> = self.store.graph().nodes().filter_map(|(key, _)| kind(key)).collect();
        list.extend(self.apps.shared.iter().cloned());
        list.sort_by_cached_key(|p| p.path.to_ascii_lowercase());
        list.dedup();
        self.apps.list = Some(list);
        self.apps.scroll = 0;
        self.settle_soon();
    }

    pub(crate) fn scroll_programs(&mut self, by: isize) {
        let most = self.apps.list.as_ref().map_or(0, |l| l.len().saturating_sub(LISTED));
        self.apps.scroll = self.apps.scroll.saturating_add_signed(by).min(most);
    }

    pub(crate) fn start_listed(&mut self, i: usize) {
        if let Some(program) = self.apps.list.take().and_then(|l| l.into_iter().nth(i)) {
            self.requests.push(Request::Run(Vec::from([program.path])));
        }
    }

    pub(crate) fn window_clicked(&mut self, i: usize) {
        if let Some(&(session, ..)) = self.apps.windows.get(i) {
            self.show_app(session, "");
        }
    }

    pub(crate) fn close_app(&mut self) {
        if let Some(session) = self.app_shown() {
            self.requests.push(Request::CloseApp(session));
        }
    }

    /// A key for the program in front.  Everything goes there except what is
    /// pressed together with Ctrl and Shift, and Ctrl+` to leave (and to come back).
    pub(crate) fn app_key(&mut self, press: KeyPress) {
        let Some(session) = self.app_shown() else { return };
        if press.has(CTRL) {
            match press.key {
                Key::Char('`') => return self.hide_app(),
                Key::Char('c' | 'C') if press.has(SHIFT) => return self.requests.push(Request::CopyApp(session)),
                Key::Char('w' | 'W') if press.has(SHIFT) => return self.close_app(),
                Key::Char('v' | 'V') if press.has(SHIFT) => {
                    let text = self.clipboard_text();
                    return self.requests.push(Request::PasteApp(session, text));
                }
                _ => {}
            }
        }
        let ended = self.apps.windows.iter().any(|w| w.0 == session && w.2);
        match press.key {
            Key::Named(Named::Escape | Named::Enter) if ended => self.close_app(),
            _ if ended => {}
            Key::Named(Named::PageUp) if press.has(SHIFT) => self.requests.push(Request::ScrollApp(session, ROWS as i32 - 1)),
            Key::Named(Named::PageDown) if press.has(SHIFT) => {
                self.requests.push(Request::ScrollApp(session, 1 - ROWS as i32));
            }
            _ => self.requests.push(Request::AppKey(session, press)),
        }
    }

    /// Take over which windows there are.  Returns something that changes
    /// whenever they look different.
    pub(crate) fn follow_apps(&mut self, apps: &[App]) -> u64 {
        let same = apps.len() == self.apps.windows.len()
            && apps.iter().zip(&self.apps.windows).all(|(a, w)| (a.session, a.name, a.ended.is_some()) == (w.0, w.1.as_str(), w.2));
        if !same {
            self.apps.windows = apps.iter().map(|a| (a.session, a.name.to_string(), a.ended.is_some())).collect();
            if !self.apps.windows.iter().any(|w| Some(w.0) == self.apps.front) {
                self.apps.front = self.apps.windows.last().map(|w| w.0);
                // Closing one window must not hand the keyboard to another.
                self.hide_app();
            }
        }
        let revision = apps.iter().find(|a| Some(a.session) == self.app_shown()).map_or(0, |a| a.screen.revision + 1);
        revision << 8 | (apps.len() as u64) << 1 | apps.iter().filter(|a| a.ended.is_some()).count() as u64
    }

    pub(crate) fn draw_app(&mut self, c: &mut Canvas, apps: &[App]) {
        let Some(app) = apps.iter().find(|a| Some(a.session) == self.app_shown()) else { return };
        let (w, h) = (COLS as i32 * 8 + 16, ROWS as i32 * 16 + 12);
        let bottom = self.areas().status.y - 2;
        let mut r = Rect::new((W as i32 - w) / 2, bottom - h - TAB, w, h + TAB);
        let focused = self.focus() == Focus::App;
        self.zone(r, Hit::AppBody);
        c.fill(r, COLORS[0]);
        c.frame(Rect::new(r.x - 1, r.y - 1, r.w + 2, r.h + 2), if focused { ACCENT } else { EDGE });
        let head = r.take_top(TAB);
        c.fill(head, HEAD);
        c.clip_to(Rect::new(head.x, head.y, head.w - 34, head.h));
        let mut x = head.x + 4;
        for (i, (session, name, ended)) in self.apps.windows.clone().into_iter().enumerate() {
            let title = if ended { format!("{name}（已结束）") } else { name };
            x = self.button(c, x, head.y + 2, &title, Hit::AppWindow(i), session == app.session);
        }
        let note = match app.ended {
            Some(code) => format!("退出码 {code}，回车关闭"),
            None => "Ctrl+` 返回桌面  Ctrl+Shift+C/V 复制/粘贴".into(),
        };
        c.label(x + 8, head.y + 4, head.right() - 40 - x, &note, DIM);
        c.clip_to(SCREEN);
        self.button(c, head.right() - 28, head.y + 2, "x", Hit::Do(Command::CloseApp), false);

        let (x0, y0) = (r.x + 8, r.y + 6);
        let place = |row: usize, col: usize| (x0 + col as i32 * 8, y0 + row as i32 * 16);
        for row in 0..ROWS {
            let line = app.screen.line(row);
            for (col, cell) in line.iter().enumerate().filter(|(_, cell)| cell.bg != 0) {
                let (x, y) = place(row, col);
                c.fill(Rect::new(x, y, 8, 16), COLORS[usize::from(cell.bg)]);
            }
            for (col, cell) in line.iter().enumerate().filter(|(_, cell)| !matches!(cell.ch, '\0' | ' ')) {
                let (x, y) = place(row, col);
                symbol(c, x, y, cell.ch, COLORS[usize::from(cell.fg)]);
            }
        }
        if let Some((row, col)) = app.screen.cursor().filter(|_| app.ended.is_none()) {
            let (x, y) = place(row, col);
            self.caret_at = (x, y + 18);
            if focused {
                c.fill(Rect::new(x, y + 13, 8, 3), COLORS[15]);
            } else {
                c.frame(Rect::new(x, y, 8, 16), DIM);
            }
        }
    }

    pub(crate) fn draw_programs(&mut self, c: &mut Canvas) {
        let Some(list) = self.apps.list.clone() else { return };
        let rows = list.len().clamp(1, LISTED) as i32;
        let h = TAB + rows * LINE + 34;
        let mut r = Rect::new((W as i32 - 560) / 2, self.areas().status.y - 8 - h, 560, h);
        self.zone(r, Hit::ProgramArea);
        c.fill(r, PANEL);
        c.frame(r, ACCENT);
        let head = r.take_top(TAB);
        c.fill(head, HEAD);
        c.text(head.x + 8, head.y + 4, &format!("程序（{}）", list.len()), TEXT);
        self.button(c, head.right() - 28, head.y + 2, "x", Hit::Do(Command::Programs), false);
        // Windows that are open already.
        c.clip_to(Rect::new(head.x, head.y, head.w - 34, head.h));
        let mut x = head.x + 100;
        for (i, (_, name, _)) in self.apps.windows.clone().into_iter().enumerate() {
            x = self.button(c, x, head.y + 2, &name, Hit::AppWindow(i), false);
        }
        c.clip_to(SCREEN);
        if list.is_empty() {
            c.text(r.x + 10, r.y + 2, "没有找到 Linux 或 Windows 程序", TEXT);
        }
        for (i, program) in list.iter().enumerate().skip(self.apps.scroll).take(LISTED) {
            let line = Rect::new(r.x + 1, r.y + (i - self.apps.scroll) as i32 * LINE, r.w - 2, LINE);
            let hit = Hit::Program(i);
            if self.hover == hit {
                c.fill(line, SELECT);
            }
            let kind = if program.kind == Kind::Windows { "Windows" } else { "Linux" };
            c.text(line.x + 10, line.y + 1, kind, DIM);
            c.label(line.x + 80, line.y + 1, line.w - 90, &program.path, TEXT);
            self.zone(line, hit);
        }
        c.label(r.x + 10, r.bottom() - 26, r.w - 20, "把程序放进 GOS 的 apps 文件夹；带参数启动：run <程序> <参数>", DIM);
    }

    #[doc(hidden)]
    pub fn programs_shown(&self) -> Option<Vec<String>> {
        self.apps.list.as_ref().map(|l| l.iter().map(|p| p.path.clone()).collect())
    }
}

/// Line drawing has to join up, which the font's glyphs do not.
fn symbol(c: &mut Canvas, x: i32, y: i32, ch: char, color: u32) {
    let code = match ch {
        '─' | '━' | '═' => 0xC4,
        '│' | '┃' | '║' => 0xB3,
        '┌' | '╔' | '╭' | '┏' => 0xDA,
        '┐' | '╗' | '╮' | '┓' => 0xBF,
        '└' | '╚' | '╰' | '┗' => 0xC0,
        '┘' | '╝' | '╯' | '┛' => 0xD9,
        '├' | '╠' | '┣' => 0xC3,
        '┤' | '╣' | '┫' => 0xB4,
        '┬' | '╦' | '┳' => 0xC2,
        '┴' | '╩' | '┻' => 0xC1,
        '┼' | '╬' | '╋' => 0xC5,
        '█' => 0xDB,
        '░' | '▒' | '▓' => 0xB1,
        '▀' => return c.fill(Rect::new(x, y, 8, 8), color),
        '▄' => return c.fill(Rect::new(x, y + 8, 8, 8), color),
        '▌' => return c.fill(Rect::new(x, y, 4, 16), color),
        '▐' => return c.fill(Rect::new(x + 4, y, 4, 16), color),
        _ => {
            c.glyph(x, y, ch, color);
            return;
        }
    };
    crate::ui::vga_symbol(c, x, y, code, color);
}
