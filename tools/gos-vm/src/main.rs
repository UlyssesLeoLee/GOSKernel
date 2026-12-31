//! gos-vm: boots GOS directly on the hypervisor API built into the host OS.
//! No QEMU, no firmware image, no terminal window.

// Without a window nothing produces input, but the devices still model it.
#![cfg_attr(not(feature = "gui"), allow(dead_code))]

// Started from Explorer, only the GOS window opens.
#![cfg_attr(all(windows, feature = "gui"), windows_subsystem = "windows")]

mod disk;
#[cfg(feature = "gui")]
mod gui;
mod hv;
mod loader;
mod machine;
mod memory;
mod pic;
mod pit;
mod ps2;
mod rtc;
mod share;
mod uart;
mod video;
mod vm;

use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use machine::Machine;
use uart::Uart;
use vm::End;

const USAGE: &str = "\
gos-vm - run GOS on the hypervisor built into this operating system

usage: gos-vm [options]

  --kernel FILE      kernel ELF to boot (default: the embedded one, else
                     target/x86_64-gos-kernel/release/gos-kernel)
  --memory MIB       guest memory (default 256)
  --com2 ADDR        serve COM2 (k-chat) on a TCP address, e.g. 127.0.0.1:14444
  --com3 ADDR        serve COM3 (k-vk-host), e.g. 127.0.0.1:14445
  --disk FILE        disk to keep files on; created if missing (default: the
                     user's GOS folder, see below; none with --headless)
  --no-disk          keep files in memory only
  --apps DIR         folder with Linux and Windows programs, which GOS can only
                     read (default: apps in the GOS folder; none with --headless)
  --run COMMAND      start a program from there, for example --run \"tool.exe -v\";
                     its output also goes to standard output
  --headless         no window
  --until TEXT       headless: succeed once COM1 prints TEXT
  --timeout SECONDS  headless: fail if still running after this long
  --type TEXT        headless: type TEXT, all at once, after the first frame
  --screenshot FILE  headless: save the screen as PPM when --until matches

GOS folder: %LOCALAPPDATA%\\GOS on Windows, ~/Library/Application Support/GOS on
macOS, ~/.local/share/gos elsewhere. It holds disk.img, the folder apps
and, for windowed runs, the last boot log. Files dropped on the window are
copied to apps. The kernel's COM1 output also goes to standard output.
";

/// Set GOS_KERNEL_ELF when building to get a single self-contained executable.
const EMBEDDED: Option<&[u8]> = include!(concat!(env!("OUT_DIR"), "/embedded_kernel.rs"));

struct Options {
    kernel: Option<PathBuf>,
    memory_mib: usize,
    com2: Option<SocketAddr>,
    com3: Option<SocketAddr>,
    disk: Option<PathBuf>,
    no_disk: bool,
    apps: Option<PathBuf>,
    run: Option<String>,
    headless: bool,
    until: Option<String>,
    timeout: Option<Duration>,
    type_text: Option<String>,
    screenshot: Option<PathBuf>,
}

fn parse(args: impl Iterator<Item = String>) -> Result<Option<Options>, String> {
    let mut o = Options {
        kernel: None,
        memory_mib: 256,
        com2: None,
        com3: None,
        disk: None,
        no_disk: false,
        apps: None,
        run: None,
        headless: cfg!(not(feature = "gui")),
        until: None,
        timeout: None,
        type_text: None,
        screenshot: None,
    };
    let mut args = args;
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        fn number<T: std::str::FromStr>(arg: &str, v: String) -> Result<T, String> {
            v.parse().map_err(|_| format!("{arg}: invalid value '{v}'"))
        }
        match arg.as_str() {
            "--kernel" => o.kernel = Some(value()?.into()),
            "--memory" => o.memory_mib = number(&arg, value()?)?,
            "--com2" => o.com2 = Some(number(&arg, value()?)?),
            "--com3" => o.com3 = Some(number(&arg, value()?)?),
            "--disk" => o.disk = Some(value()?.into()),
            "--no-disk" => o.no_disk = true,
            "--apps" => o.apps = Some(value()?.into()),
            "--run" => o.run = Some(value()?),
            "--headless" => o.headless = true,
            "--until" => o.until = Some(value()?),
            "--timeout" => o.timeout = Some(Duration::from_secs(number(&arg, value()?)?)),
            "--type" => o.type_text = Some(value()?),
            "--screenshot" => o.screenshot = Some(value()?.into()),
            "-h" | "--help" => return Ok(None),
            _ => return Err(format!("unknown option '{arg}'\n\n{USAGE}")),
        }
    }
    // The framebuffer sits at 3.5 GiB; the kernel itself needs about 64 MiB.
    if !(64..=3072).contains(&o.memory_mib) {
        return Err("--memory must be between 64 and 3072".into());
    }
    let test_only = o.until.is_some()
        || o.timeout.is_some()
        || o.type_text.is_some()
        || o.screenshot.is_some();
    if !o.headless && test_only {
        return Err("--until, --timeout, --type and --screenshot need --headless".into());
    }
    if let Some(c) = o.type_text.iter().flat_map(|t| t.chars()).find(|&c| ps2::make_code(c).is_none()) {
        return Err(format!("--type: only a-z, 0-9 and space are supported, not {c:?}"));
    }
    if o.disk.is_some() && o.no_disk {
        return Err("--disk and --no-disk exclude each other".into());
    }
    if o.run.is_some() && o.headless && o.apps.is_none() {
        return Err("--run needs --apps when there is no window".into());
    }
    if o.screenshot.is_some() && o.until.is_none() {
        return Err("--screenshot needs --until".into());
    }
    Ok(Some(o))
}

fn kernel_image(path: Option<&Path>) -> Result<Vec<u8>, String> {
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("cannot read {}: {e}", p.display()));
    if let Some(p) = path {
        return read(p);
    }
    if let Some(k) = EMBEDDED {
        return Ok(k.to_vec());
    }
    let relative = "target/x86_64-gos-kernel/release/gos-kernel";
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    match cwd.ancestors().map(|d| d.join(relative)).find(|p| p.is_file()) {
        Some(p) => read(&p),
        None => Err("no kernel found. Build it in the repository root with\n\n    \
             cargo build -p gos-kernel --release\n\nor pass --kernel FILE."
            .into()),
    }
}

/// Where this user's GOS keeps its files.
fn home() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        var("LOCALAPPDATA").map(|p| p.join("GOS"))
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|p| p.join("Library/Application Support/GOS"))
    } else {
        var("XDG_DATA_HOME").or_else(|| var("HOME").map(|p| p.join(".local/share"))).map(|p| p.join("gos"))
    }
}

fn open_disk(o: &Options) -> Result<disk::Ata, String> {
    let default = || home().filter(|_| !o.headless).map(|p| p.join("disk.img"));
    let path = if o.no_disk { None } else { o.disk.clone().or_else(default) };
    let file = path.map(|p| disk::open(&p)).transpose()?;
    disk::Ata::new(file).map_err(|e| format!("cannot read the disk: {e}"))
}

/// The folder of programs, made if it is the default one and missing.
fn apps_folder(o: &Options) -> Option<PathBuf> {
    let default = || {
        let apps = home().filter(|_| !o.headless)?.join("apps");
        std::fs::create_dir_all(&apps).ok()?;
        Some(apps)
    };
    o.apps.clone().or_else(default)
}

/// Printed by the kernel once its first frame is on screen.
const FIRST_FRAME: &str = "LOOP #1 ";

/// Finds a text in a byte stream, also across chunk boundaries.
struct Matcher {
    text: Vec<u8>,
    tail: Vec<u8>,
}

impl Matcher {
    fn new(text: &str) -> Self {
        Matcher { text: text.as_bytes().to_vec(), tail: Vec::new() }
    }

    fn feed(&mut self, bytes: &[u8]) -> bool {
        self.tail.extend_from_slice(bytes);
        let found = self.tail.windows(self.text.len().max(1)).any(|w| w == self.text);
        self.tail.drain(..self.tail.len().saturating_sub(self.text.len()));
        found
    }
}

enum Outcome {
    FirstFrame,
    Matched,
    Stopped(End),
}

fn run(o: Options) -> Result<End, String> {
    let kernel = kernel_image(o.kernel.as_deref())?;
    let disk = open_disk(&o)?;
    let apps = apps_folder(&o);
    let share = match &apps {
        Some(apps) => share::Share::new(apps, o.run.as_deref().unwrap_or(""))?,
        None => share::Share::default(),
    };
    let (outcome, done) = mpsc::channel();

    let matched = outcome.clone();
    let mut until = o.until.as_deref().map(Matcher::new);
    let mut first_frame = o.type_text.as_ref().map(|_| Matcher::new(FIRST_FRAME));
    // Without a terminal the log file is the only place to look.
    let mut log = home().filter(|_| !o.headless).and_then(|p| std::fs::File::create(p.join("boot.log")).ok());
    let com1 = Uart::with_sink(move |bytes| {
        if let Some(log) = &mut log {
            let _ = log.write_all(bytes);
        }
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(bytes);
        let _ = out.flush();
        if first_frame.as_mut().is_some_and(|m| m.feed(bytes)) {
            first_frame = None;
            let _ = matched.send(Outcome::FirstFrame);
        }
        if until.as_mut().is_some_and(|m| m.feed(bytes)) {
            let _ = matched.send(Outcome::Matched);
        }
    });
    let port = |addr: Option<SocketAddr>| match addr {
        Some(a) => Uart::tcp(a).map_err(|e| format!("cannot listen on {a}: {e}")),
        None => Ok(Uart::default()),
    };
    let machine = Machine::new(com1, port(o.com2)?, port(o.com3)?, disk, share);
    let memory = o.memory_mib << 20;

    #[cfg(feature = "gui")]
    if !o.headless {
        let events = gui::event_loop()?;
        let vm = vm::start(&kernel, memory, machine, gui::stopper(&events))?;
        return gui::run(events, vm, apps);
    }

    let vm = vm::start(&kernel, memory, machine, move |reason| {
        let _ = outcome.send(Outcome::Stopped(reason));
    })?;
    let deadline = o.timeout.map(|t| Instant::now() + t);
    let next = || match deadline {
        Some(d) => done
            .recv_timeout(d.saturating_duration_since(Instant::now()))
            .map_err(|_| "timed out".to_string()),
        None => done.recv().map_err(|e| e.to_string()),
    };
    let mut result = next()?;
    if let Outcome::FirstFrame = result {
        vm.input(|m| {
            for make in o.type_text.iter().flat_map(|t| t.chars()).filter_map(ps2::make_code) {
                m.key(&[make]);
                m.key(&[make | 0x80]);
            }
        });
        result = next()?;
    }
    match result {
        Outcome::FirstFrame => unreachable!("reported once"),
        Outcome::Matched => match &o.screenshot {
            Some(path) => screenshot(&vm, path).map(|()| End::PowerOff),
            None => Ok(End::PowerOff),
        },
        Outcome::Stopped(End::Failed(reason)) => Ok(End::Failed(reason)),
        Outcome::Stopped(_) if o.until.is_some() => Err("GOS shut down before --until matched".into()),
        Outcome::Stopped(end) => Ok(end),
    }
}

fn screenshot(vm: &vm::Vm, path: &Path) -> Result<(), String> {
    let mut pixels = Vec::new();
    let mode = vm.screen(&mut pixels).ok_or("the guest has not set a video mode")?;
    let mut ppm = format!("P6\n{} {}\n255\n", mode.width, mode.height).into_bytes();
    ppm.extend(pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
    std::fs::write(path, ppm).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Windowed runs have no console to print errors to.
#[cfg(all(windows, feature = "gui"))]
fn error_dialog(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (text, title) = (wide(message), wide("gos-vm"));
    // SAFETY: both strings are NUL-terminated and outlive the call.
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
    }
}

/// Print to the terminal this was started from, if there was one.
#[cfg(all(windows, feature = "gui"))]
fn join_console() {
    use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    // SAFETY: no preconditions; it fails harmlessly without a parent console.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// Start over in a new process.  It waits for this one to release the disk.
fn restart() -> Result<(), String> {
    std::env::current_exe()
        .and_then(|exe| std::process::Command::new(exe).args(std::env::args_os().skip(1)).spawn())
        .map(drop)
        .map_err(|e| format!("cannot restart: {e}"))
}

fn main() -> ExitCode {
    #[cfg(all(windows, feature = "gui"))]
    join_console();
    let options = match parse(std::env::args().skip(1)) {
        Ok(Some(o)) => o,
        Ok(None) => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("gos-vm: {e}");
            return ExitCode::from(2);
        }
    };
    #[cfg(all(windows, feature = "gui"))]
    let windowed = !options.headless;
    let result = run(options).and_then(|end| match end {
        End::PowerOff => Ok(()),
        End::Reboot => restart(),
        End::Failed(reason) => Err(format!("GOS stopped: {reason}")),
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("gos-vm: {e}");
            #[cfg(all(windows, feature = "gui"))]
            if windowed {
                error_dialog(&e);
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Result<Option<Options>, String> {
        parse(s.split_whitespace().map(String::from))
    }

    #[test]
    fn matcher_spans_chunks() {
        let mut m = Matcher::new("LOOP #60 ");
        assert!(!m.feed(b"LOOP #1 LOOP #6"));
        assert!(m.feed(b"0 svc"));
        assert!(!m.feed(b"=5us LOOP #600"));
    }

    #[test]
    fn option_validation() {
        let o = args("--headless --until ready --timeout 5 --com3 127.0.0.1:14445").unwrap().unwrap();
        assert_eq!(o.timeout, Some(Duration::from_secs(5)));
        assert_eq!(o.com3.unwrap().port(), 14445);
        for bad in ["--memory 8", "--memory x", "--kernel", "--bogus", "--headless --screenshot a", "--headless --type é", "--disk a --no-disk", "--headless --run x"] {
            assert!(args(bad).is_err(), "{bad}");
        }
        assert!(args("--help").unwrap().is_none());
    }
}
