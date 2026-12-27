//! gos-vm: boots GOS directly on the hypervisor API built into the host OS.
//! No QEMU, no firmware image, no disk image.

// Without a window nothing produces input, but the devices still model it.
#![cfg_attr(not(feature = "gui"), allow(dead_code))]

#[cfg(feature = "gui")]
mod gui;
mod hv;
mod loader;
mod machine;
mod memory;
mod pic;
mod pit;
mod ps2;
mod uart;
mod video;
mod vm;

use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;

use machine::Machine;
use uart::Uart;

const USAGE: &str = "\
gos-vm - run GOS on the hypervisor built into this operating system

usage: gos-vm [options]

  --kernel FILE      kernel ELF to boot (default: the embedded one, else
                     target/x86_64-gos-kernel/release/gos-kernel)
  --memory MIB       guest memory (default 256)
  --com2 ADDR        serve COM2 (k-chat) on a TCP address, e.g. 127.0.0.1:14444
  --com3 ADDR        serve COM3 (k-vk-host), e.g. 127.0.0.1:14445
  --headless         no window; COM1 still goes to standard output
  --until TEXT       headless: succeed once COM1 prints TEXT
  --timeout SECONDS  headless: fail if still running after this long
  --screenshot FILE  headless: save the screen as PPM when --until matches
";

/// Set GOS_KERNEL_ELF when building to get a single self-contained executable.
const EMBEDDED: Option<&[u8]> = include!(concat!(env!("OUT_DIR"), "/embedded_kernel.rs"));

struct Options {
    kernel: Option<PathBuf>,
    memory_mib: usize,
    com2: Option<SocketAddr>,
    com3: Option<SocketAddr>,
    headless: bool,
    until: Option<String>,
    timeout: Option<Duration>,
    screenshot: Option<PathBuf>,
}

fn parse(args: impl Iterator<Item = String>) -> Result<Option<Options>, String> {
    let mut o = Options {
        kernel: None,
        memory_mib: 256,
        com2: None,
        com3: None,
        headless: cfg!(not(feature = "gui")),
        until: None,
        timeout: None,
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
            "--headless" => o.headless = true,
            "--until" => o.until = Some(value()?),
            "--timeout" => o.timeout = Some(Duration::from_secs(number(&arg, value()?)?)),
            "--screenshot" => o.screenshot = Some(value()?.into()),
            "-h" | "--help" => return Ok(None),
            _ => return Err(format!("unknown option '{arg}'\n\n{USAGE}")),
        }
    }
    // The framebuffer sits at 3.5 GiB; the kernel itself needs about 64 MiB.
    if !(64..=3072).contains(&o.memory_mib) {
        return Err("--memory must be between 64 and 3072".into());
    }
    if !o.headless && (o.until.is_some() || o.timeout.is_some() || o.screenshot.is_some()) {
        return Err("--until, --timeout and --screenshot need --headless".into());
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

enum Outcome {
    Matched,
    Stopped(String),
}

fn run(o: Options) -> Result<(), String> {
    let kernel = kernel_image(o.kernel.as_deref())?;
    let (outcome, done) = mpsc::channel();

    let matched = outcome.clone();
    let until = o.until.clone().map(String::into_bytes);
    let mut tail = Vec::new();
    let com1 = Uart::with_sink(move |bytes| {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(bytes);
        let _ = out.flush();
        if let Some(text) = &until {
            tail.extend_from_slice(bytes);
            if tail.windows(text.len().max(1)).any(|w| w == text) {
                let _ = matched.send(Outcome::Matched);
            }
            // Keep just enough to match across two chunks.
            tail.drain(..tail.len().saturating_sub(text.len()));
        }
    });
    let port = |addr: Option<SocketAddr>| match addr {
        Some(a) => Uart::tcp(a).map_err(|e| format!("cannot listen on {a}: {e}")),
        None => Ok(Uart::default()),
    };
    let machine = Machine::new(com1, port(o.com2)?, port(o.com3)?);
    let memory = o.memory_mib << 20;

    #[cfg(feature = "gui")]
    if !o.headless {
        let events = gui::event_loop()?;
        let vm = vm::start(&kernel, memory, machine, gui::stopper(&events))?;
        return gui::run(events, vm).map_err(|e| format!("GOS stopped: {e}"));
    }

    let vm = vm::start(&kernel, memory, machine, move |reason| {
        let _ = outcome.send(Outcome::Stopped(reason));
    })?;
    let result = match o.timeout {
        Some(t) => done.recv_timeout(t).map_err(|_| format!("timed out after {}s", t.as_secs()))?,
        None => done.recv().map_err(|e| e.to_string())?,
    };
    match result {
        Outcome::Matched => match &o.screenshot {
            Some(path) => screenshot(&vm, path),
            None => Ok(()),
        },
        Outcome::Stopped(reason) => Err(format!("GOS stopped: {reason}")),
    }
}

fn screenshot(vm: &vm::Vm, path: &Path) -> Result<(), String> {
    let mut pixels = Vec::new();
    let mode = vm.screen(&mut pixels).ok_or("the guest has not set a video mode")?;
    let mut ppm = format!("P6\n{} {}\n255\n", mode.width, mode.height).into_bytes();
    ppm.extend(pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
    std::fs::write(path, ppm).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Started from Explorer, the console vanishes with the process, so windowed
/// runs also report errors in a dialog.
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

fn main() -> ExitCode {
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
    match run(options) {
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
    fn option_validation() {
        let o = args("--headless --until ready --timeout 5 --com3 127.0.0.1:14445").unwrap().unwrap();
        assert_eq!(o.timeout, Some(Duration::from_secs(5)));
        assert_eq!(o.com3.unwrap().port(), 14445);
        for bad in ["--memory 8", "--memory x", "--kernel", "--bogus", "--headless --screenshot a"] {
            assert!(args(bad).is_err(), "{bad}");
        }
        assert!(args("--help").unwrap().is_none());
    }
}
