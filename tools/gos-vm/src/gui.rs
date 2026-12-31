//! Host window: shows the guest framebuffer, forwards keyboard and mouse.

use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::dpi::LogicalSize;
use winit::event::{DeviceEvent, ElementState, Event, MouseButton, MouseScrollDelta, StartCause, WindowEvent};
use winit::event_loop::{ControlFlow, EventLoop, EventLoopBuilder, EventLoopProxy};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowBuilder};

use crate::vm::{End, Vm};

const REFRESH: Duration = Duration::from_millis(16);
/// The kernel doubles mouse deltas itself (k-desk MOUSE_SENSITIVITY).
const MOUSE_SCALE: f64 = 0.5;

const TITLE: &str = "GOS - click to capture the mouse";
const TITLE_CAPTURED: &str = "GOS - press Right Ctrl to release the mouse";

/// Sent when the guest can no longer run.
pub struct GuestStopped(pub End);

pub fn event_loop() -> Result<EventLoop<GuestStopped>, String> {
    EventLoopBuilder::with_user_event().build().map_err(|e| format!("cannot open a window: {e}"))
}

pub fn stopper(events: &EventLoop<GuestStopped>) -> impl FnOnce(End) + Send + 'static {
    let proxy: EventLoopProxy<GuestStopped> = events.create_proxy();
    move |reason| drop(proxy.send_event(GuestStopped(reason)))
}

/// Returns when the window closes or the guest ends.
/// Dropped files go to the folder `apps`.
pub fn run(events: EventLoop<GuestStopped>, vm: Arc<Vm>, apps: Option<PathBuf>) -> Result<End, String> {
    let window = WindowBuilder::new()
        .with_title(TITLE)
        .with_inner_size(LogicalSize::new(1280, 720))
        .build(&events)
        .map_err(|e| format!("cannot open a window: {e}"))?;
    let window = Rc::new(window);
    let context = softbuffer::Context::new(window.clone()).map_err(|e| e.to_string())?;
    let mut surface =
        softbuffer::Surface::new(&context, window.clone()).map_err(|e| e.to_string())?;

    let mut input = Input::new(&vm, &window);
    let mut frame = Vec::new();
    let mut result = Ok(End::PowerOff);

    events
        .run(|event, target| match event {
            Event::NewEvents(StartCause::Init | StartCause::ResumeTimeReached { .. }) => {
                window.request_redraw();
                target.set_control_flow(ControlFlow::WaitUntil(Instant::now() + REFRESH));
            }
            Event::UserEvent(GuestStopped(end)) => {
                result = Ok(end);
                target.exit();
            }
            Event::DeviceEvent { event: DeviceEvent::MouseMotion { delta }, .. } => {
                input.motion(delta)
            }
            Event::WindowEvent { event, .. } => match event {
                WindowEvent::CloseRequested => target.exit(),
                WindowEvent::DroppedFile(path) => {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let done = apps.as_ref().map(|apps| crate::share::add(apps, &path));
                    window.set_title(&match done {
                        Some(Ok(())) => format!("GOS - added {name}; click Programs to start it"),
                        Some(Err(e)) => format!("GOS - cannot copy {name}: {e}"),
                        None => "GOS - there is no folder for programs".into(),
                    });
                }
                WindowEvent::Focused(false) => input.release(),
                WindowEvent::KeyboardInput { event, .. } => {
                    if let PhysicalKey::Code(code) = event.physical_key {
                        input.key(code, event.state == ElementState::Pressed);
                    }
                }
                WindowEvent::MouseInput { state, button, .. } => {
                    input.button(button, state == ElementState::Pressed)
                }
                WindowEvent::MouseWheel { delta, .. } => input.wheel(delta),
                WindowEvent::RedrawRequested => {
                    if let Err(e) = draw(&vm, &window, &mut surface, &mut frame) {
                        result = Err(e);
                        target.exit();
                    }
                }
                _ => {}
            },
            _ => {}
        })
        .map_err(|e| e.to_string())?;
    result
}

fn draw(
    vm: &Vm,
    window: &Window,
    surface: &mut softbuffer::Surface<Rc<Window>, Rc<Window>>,
    frame: &mut Vec<u32>,
) -> Result<(), String> {
    let size = window.inner_size();
    let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
        return Ok(()); // minimised
    };
    surface.resize(w, h).map_err(|e| e.to_string())?;
    let mut out = surface.buffer_mut().map_err(|e| e.to_string())?;
    match vm.screen(frame) {
        Some(m) => scale(frame, (m.width, m.height), &mut out, (size.width as usize, size.height as usize)),
        None => out.fill(0),
    }
    out.present().map_err(|e| e.to_string())
}

/// Nearest-neighbour scaling with the aspect ratio kept and black borders.
fn scale(src: &[u32], (sw, sh): (usize, usize), dst: &mut [u32], (dw, dh): (usize, usize)) {
    let (w, h) = if dw * sh <= dh * sw { (dw, dw * sh / sw) } else { (dh * sw / sh, dh) };
    let (left, top) = ((dw - w) / 2, (dh - h) / 2);
    let columns: Vec<usize> = (0..w).map(|x| x * sw / w).collect();
    for (y, row) in dst.chunks_exact_mut(dw).enumerate() {
        if y < top || y >= top + h {
            row.fill(0);
            continue;
        }
        let line = &src[(y - top) * sh / h * sw..][..sw];
        row[..left].fill(0);
        row[left + w..].fill(0);
        for (px, &x) in row[left..left + w].iter_mut().zip(&columns) {
            *px = line[x] & 0x00FF_FFFF;
        }
    }
}

struct Input {
    vm: Arc<Vm>,
    window: Rc<Window>,
    captured: bool,
    held: BTreeSet<Scancode>,
    buttons: u8,
    /// Motion too small to report yet.
    rest: (f64, f64),
    wheel_rest: f64,
}

impl Input {
    fn new(vm: &Arc<Vm>, window: &Rc<Window>) -> Self {
        Input {
            vm: vm.clone(),
            window: window.clone(),
            captured: false,
            held: BTreeSet::new(),
            buttons: 0,
            rest: (0.0, 0.0),
            wheel_rest: 0.0,
        }
    }

    fn capture(&mut self) {
        let grabbed = self
            .window
            .set_cursor_grab(CursorGrabMode::Locked)
            .or_else(|_| self.window.set_cursor_grab(CursorGrabMode::Confined));
        if grabbed.is_ok() {
            self.captured = true;
            self.window.set_cursor_visible(false);
            self.window.set_title(TITLE_CAPTURED);
        }
    }

    /// Give the pointer back and let go of everything the guest thinks is held.
    fn release(&mut self) {
        let _ = self.window.set_cursor_grab(CursorGrabMode::None);
        self.window.set_cursor_visible(true);
        self.window.set_title(TITLE);
        self.captured = false;
        self.buttons = 0;
        let held = std::mem::take(&mut self.held);
        self.vm.input(|m| {
            m.mouse_buttons(0);
            for code in held {
                m.key(code.bytes(false).as_slice());
            }
        });
    }

    fn key(&mut self, key: KeyCode, pressed: bool) {
        if key == KeyCode::ControlRight {
            if pressed && self.captured {
                self.release();
            }
            return;
        }
        let Some(code) = scancode(key) else { return };
        // A release without a press belongs to a key we already let go.
        let relevant = if pressed {
            self.held.insert(code);
            true
        } else {
            self.held.remove(&code)
        };
        if relevant {
            self.vm.input(|m| m.key(code.bytes(pressed).as_slice()));
        }
    }

    fn button(&mut self, button: MouseButton, pressed: bool) {
        if !self.captured {
            if pressed && button == MouseButton::Left {
                self.capture();
            }
            return;
        }
        let bit = match button {
            MouseButton::Left => 1,
            MouseButton::Right => 2,
            MouseButton::Middle => 4,
            _ => return,
        };
        self.buttons = if pressed { self.buttons | bit } else { self.buttons & !bit };
        let buttons = self.buttons;
        self.vm.input(|m| m.mouse_buttons(buttons));
    }

    fn wheel(&mut self, delta: MouseScrollDelta) {
        /// Touchpads report pixels; about this many make a notch.
        const NOTCH_PIXELS: f64 = 40.0;
        if !self.captured {
            return;
        }
        let turned = self.wheel_rest
            + match delta {
                MouseScrollDelta::LineDelta(_, y) => f64::from(y),
                MouseScrollDelta::PixelDelta(p) => p.y / NOTCH_PIXELS,
            };
        self.wheel_rest = turned.fract();
        let notches = turned.trunc() as i32;
        if notches != 0 {
            self.vm.input(|m| m.mouse_wheel(notches));
        }
    }

    fn motion(&mut self, (dx, dy): (f64, f64)) {
        if !self.captured {
            return;
        }
        let x = self.rest.0 + dx * MOUSE_SCALE;
        let y = self.rest.1 + dy * MOUSE_SCALE;
        self.rest = (x.fract(), y.fract());
        let (x, y) = (x.trunc() as i32, y.trunc() as i32);
        if (x, y) != (0, 0) {
            // Host Y grows downwards, PS/2 Y upwards.
            self.vm.input(|m| m.mouse_move(x, -y));
        }
    }
}

/// Scancode set 1 make code, optionally behind an 0xE0 prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Scancode {
    extended: bool,
    make: u8,
}

impl Scancode {
    fn bytes(self, pressed: bool) -> Vec<u8> {
        let code = if pressed { self.make } else { self.make | 0x80 };
        if self.extended { vec![0xE0, code] } else { vec![code] }
    }
}

fn scancode(key: KeyCode) -> Option<Scancode> {
    use KeyCode::*;
    let plain = |make| Some(Scancode { extended: false, make });
    let extended = |make| Some(Scancode { extended: true, make });
    match key {
        Escape => plain(0x01),
        Digit1 => plain(0x02),
        Digit2 => plain(0x03),
        Digit3 => plain(0x04),
        Digit4 => plain(0x05),
        Digit5 => plain(0x06),
        Digit6 => plain(0x07),
        Digit7 => plain(0x08),
        Digit8 => plain(0x09),
        Digit9 => plain(0x0A),
        Digit0 => plain(0x0B),
        Minus => plain(0x0C),
        Equal => plain(0x0D),
        Backspace => plain(0x0E),
        Tab => plain(0x0F),
        KeyQ => plain(0x10),
        KeyW => plain(0x11),
        KeyE => plain(0x12),
        KeyR => plain(0x13),
        KeyT => plain(0x14),
        KeyY => plain(0x15),
        KeyU => plain(0x16),
        KeyI => plain(0x17),
        KeyO => plain(0x18),
        KeyP => plain(0x19),
        BracketLeft => plain(0x1A),
        BracketRight => plain(0x1B),
        Enter => plain(0x1C),
        ControlLeft => plain(0x1D),
        KeyA => plain(0x1E),
        KeyS => plain(0x1F),
        KeyD => plain(0x20),
        KeyF => plain(0x21),
        KeyG => plain(0x22),
        KeyH => plain(0x23),
        KeyJ => plain(0x24),
        KeyK => plain(0x25),
        KeyL => plain(0x26),
        Semicolon => plain(0x27),
        Quote => plain(0x28),
        Backquote => plain(0x29),
        ShiftLeft => plain(0x2A),
        Backslash => plain(0x2B),
        KeyZ => plain(0x2C),
        KeyX => plain(0x2D),
        KeyC => plain(0x2E),
        KeyV => plain(0x2F),
        KeyB => plain(0x30),
        KeyN => plain(0x31),
        KeyM => plain(0x32),
        Comma => plain(0x33),
        Period => plain(0x34),
        Slash => plain(0x35),
        ShiftRight => plain(0x36),
        AltLeft => plain(0x38),
        Space => plain(0x39),
        CapsLock => plain(0x3A),
        F1 => plain(0x3B),
        F2 => plain(0x3C),
        F3 => plain(0x3D),
        F4 => plain(0x3E),
        F5 => plain(0x3F),
        F6 => plain(0x40),
        F7 => plain(0x41),
        F8 => plain(0x42),
        F9 => plain(0x43),
        F10 => plain(0x44),
        F11 => plain(0x57),
        F12 => plain(0x58),
        Numpad7 => plain(0x47),
        Numpad8 => plain(0x48),
        Numpad9 => plain(0x49),
        NumpadSubtract => plain(0x4A),
        Numpad4 => plain(0x4B),
        Numpad5 => plain(0x4C),
        Numpad6 => plain(0x4D),
        NumpadAdd => plain(0x4E),
        Numpad1 => plain(0x4F),
        Numpad2 => plain(0x50),
        Numpad3 => plain(0x51),
        Numpad0 => plain(0x52),
        NumpadDecimal => plain(0x53),
        NumpadMultiply => plain(0x37),
        NumpadDivide => extended(0x35),
        NumpadEnter => extended(0x1C),
        AltRight => extended(0x38),
        Home => extended(0x47),
        ArrowUp => extended(0x48),
        PageUp => extended(0x49),
        ArrowLeft => extended(0x4B),
        ArrowRight => extended(0x4D),
        End => extended(0x4F),
        ArrowDown => extended(0x50),
        PageDown => extended(0x51),
        Insert => extended(0x52),
        Delete => extended(0x53),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scancodes_encode_make_and_break() {
        assert_eq!(scancode(KeyCode::KeyA).unwrap().bytes(true), [0x1E]);
        assert_eq!(scancode(KeyCode::KeyA).unwrap().bytes(false), [0x9E]);
        assert_eq!(scancode(KeyCode::ArrowUp).unwrap().bytes(false), [0xE0, 0xC8]);
    }

    #[test]
    fn scaling_keeps_aspect_and_fills_borders() {
        let src = [1, 2, 3, 4];
        let mut dst = [9; 6 * 2];
        scale(&src, (2, 2), &mut dst, (6, 2));
        assert_eq!(dst, [0, 0, 1, 2, 0, 0, 0, 0, 3, 4, 0, 0]);
        let mut dst = [9; 16];
        scale(&src, (2, 2), &mut dst, (4, 4));
        assert_eq!(dst[..8], [1, 1, 2, 2, 1, 1, 2, 2]);
        // Extreme window shapes must not panic.
        for size in [(1, 1), (1, 500), (500, 1)] {
            scale(&[7; 1920 * 1080], (1920, 1080), &mut vec![9; size.0 * size.1], size);
        }
    }
}
