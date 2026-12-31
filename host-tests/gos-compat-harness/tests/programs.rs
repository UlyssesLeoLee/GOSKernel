//! Real programs, compiled by this machine's compilers, run in the sandbox.
//! Without a compiler its tests are skipped, except in CI.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use gos_compat::sample;
use gos_compat_harness::Sandbox;

/// Compile a file from `programs/`; None if there is no such compiler.
fn build(source: &str, out: &str, line: &str) -> Option<PathBuf> {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let out = folder.join(out);
    let words: Vec<String> = line
        .split_whitespace()
        .map(|w| w.replace("{}", folder.to_str().unwrap()))
        .chain([format!("programs/{source}"), "-o".into(), out.to_str().unwrap().into()])
        .collect();
    let result = Command::new(&words[0]).args(&words[1..]).current_dir(env!("CARGO_MANIFEST_DIR")).output();
    match result {
        Ok(o) if o.status.success() => Some(out),
        Ok(o) if !words[0].starts_with("rustc") => panic!("{line}: {}", String::from_utf8_lossy(&o.stderr)),
        other if std::env::var_os("CI").is_some() => panic!("cannot run {line}: {other:?}"),
        _ => {
            eprintln!("skipped: no compiler for {source} ({line})");
            None
        }
    }
}

fn sandbox(files: &[&PathBuf]) -> Sandbox {
    let mut s = Sandbox::default();
    for file in files {
        s.add(&format!("/apps/{}", file.file_name().unwrap().to_str().unwrap()), &std::fs::read(file).unwrap());
    }
    s
}

/// Run to the end, typing `lines` as the program asks.
fn talk(s: &mut Sandbox, line: &str, lines: &[&str]) -> (i32, String) {
    let session = s.start(line);
    s.go(session, 60);
    for line in lines {
        s.world.paste(session, line);
        s.go(session, 60);
    }
    let output = s.output(session);
    (s.world.sessions[&session].ended.unwrap_or_else(|| panic!("waits for more:\n{output}")), output)
}

fn assert_has(output: &str, lines: &[&str]) {
    let mut rest = output;
    for line in lines {
        let Some(at) = rest.find(line) else { panic!("no {line:?} (or out of order) in:\n{output}") };
        rest = &rest[at + line.len()..];
    }
}

const HELLO: &[&str] = &["hello from C: 2 args, pi=3.1416", "arg 1: ask", "arg 2: b c", "0 1 2 3 5 7 8 9", "line one", "line two 7", "sum 1", "hi bob!"];

#[test]
fn the_smallest_programs() {
    let mut s = Sandbox::default();
    s.add("/apps/a", &sample::linux());
    s.add("/apps/b.exe", &sample::windows());
    assert_eq!(s.run("/apps/a").0, 0);
    let output = s.run("/apps/a").1;
    assert!(output.starts_with(sample::LINUX_TEXT), "{output}");
    let (code, output) = s.run("/apps/b.exe");
    assert!(output.starts_with(&sample::WINDOWS_TEXT.replace("\r\n", "\n")), "{output}");
    assert_eq!(code, 0);
}

#[test]
fn c_on_linux() {
    for (out, flags) in [("hello", "-static"), ("hellopie", "-static-pie")] {
        let Some(file) = build("hello.c", out, &format!("gcc -O2 {flags}")) else { return };
        let (code, output) = talk(&mut sandbox(&[&file]), &format!("/apps/{out} ask 'b c'"), &["bob\n"]);
        assert_has(&output, HELLO);
        assert_eq!(code, 7);
    }
}

#[test]
fn c_on_windows() {
    let Some(file) = build("hello.c", "helloc.exe", "x86_64-w64-mingw32-gcc -O2") else { return };
    let (code, output) = talk(&mut sandbox(&[&file]), "/apps/helloc.exe ask 'b c'", &["bob\n"]);
    assert_has(&output, HELLO);
    assert_eq!(code, 7);
}

#[test]
fn processes_and_signals_on_linux() {
    let Some(file) = build("posix.c", "posix", "gcc -O2 -static -w") else { return };
    let mut s = sandbox(&[&file]);
    let (code, output) = talk(&mut s, "/apps/posix", &["k"]);
    assert_has(&output, &["read 0", "child signal 11", "child code 11", "hits 10", "recovered 2", "thread 0x5", "own memory 3", "poll 0", "waited 1", "denied 1", "key? 107"]);
    assert_eq!(code, 0);
    assert_eq!(talk(&mut s, "/apps/posix crash", &[]).0, 128 + 11);
    // One that takes all memory ends alone.
    let (code, output) = talk(&mut s, "/apps/posix eat", &[]);
    assert_eq!(code, 128 + 9);
    assert_has(&output, &["内存上限"]);
    assert_eq!(talk(&mut s, "/apps/posix", &["k"]).0, 0);
}

#[test]
fn avx_registers_belong_to_each_thread() {
    if !std::arch::is_x86_feature_detected!("avx2") {
        return;
    }
    for (out, compiler) in [("avx", "gcc"), ("avx.exe", "x86_64-w64-mingw32-gcc")] {
        let Some(file) = build("avx.c", out, &format!("{compiler} -O2 -static -march=x86-64-v3")) else { return };
        let (code, output) = sandbox(&[&file]).run(&format!("/apps/{out}"));
        assert_has(&output, &["avx 1 avx2 1", "threads 1 1", "handler 1 kept 1"]);
        assert_eq!(code, 0);
    }
}

/// The kernel does this when the program's edge to the files goes away.
#[test]
fn files_can_be_taken_away_while_a_program_runs() {
    let Some(file) = build("files.c", "files", "gcc -O2 -static") else { return };
    let Some(exe) = build("files.c", "files.exe", "x86_64-w64-mingw32-gcc -O2") else { return };
    for name in ["files", "files.exe"] {
        let mut s = sandbox(&[&file, &exe]);
        let session = s.start(&format!("/apps/{name}"));
        s.go(session, 60);
        for allowed in [false, true] {
            s.world.allow_files(session, allowed);
            s.world.paste(session, "\n");
            s.go(session, 60);
        }
        let output = s.output(session);
        assert_has(&output, &["write 1 read 1", "write 0 read 0", "write 1 read 1"]);
        assert!(s.world.sessions[&session].ended.is_some());
    }
}

#[test]
fn an_endless_program_can_be_stopped() {
    let Some(file) = build("posix.c", "spin", "gcc -O2 -static -w") else { return };
    let mut s = sandbox(&[&file]);
    let session = s.start("/apps/spin spin");
    let start = Instant::now();
    let mut turns = 0;
    while start.elapsed() < Duration::from_millis(100) {
        let tid = s.world.next(&mut s.disk).expect("always has work");
        let (regs, space) = s.world.context(tid).unwrap();
        let trap = space.run(regs);
        s.world.trap(&mut s.disk, tid, trap);
        turns += 1;
    }
    assert!(turns > 2, "it is interrupted");
    s.world.stop(&mut s.disk, session);
    s.go(session, 5);
    assert!(s.world.sessions[&session].ended.is_some());
}

#[test]
fn windows_api_exceptions_and_libraries() {
    let Some(dll) = build("triple.c", "triple.dll", "x86_64-w64-mingw32-gcc -O2 -shared") else { return };
    let Some(file) = build("win.cpp", "win.exe", "x86_64-w64-mingw32-g++ -std=c++17 -O2 -static {}/triple.dll -xc++") else { return };
    let mut s = sandbox(&[&dll, &file]);
    let (code, output) = talk(&mut s, "/apps/win.exe", &[]);
    assert_has(&output, &[
        "dll here", "你好", r"exe C:\apps\win.exe", "event 0", "all 0", "total 4000 code 5", "timeout 258", "own 8", "mine 7", "found Mixed.txt 5",
        "any case 1", "denied 1 5", "guard gone", "guard gone", "guard gone", "caught deep", "vectored 9", "dll 42", "by name 15", "child said", "code 42",
        "i am two words", "a=1", "b=2",
    ]);
    assert_eq!(code, 0);
    let (code, output) = talk(&mut s, "/apps/win.exe crash", &[]);
    assert_has(&output, &["读取了无效的地址 0x8"]);
    assert_eq!(code as u32, 0xC000_0005);
    let (code, output) = talk(&mut s, "/apps/win.exe uncaught", &[]);
    assert_has(&output, &["what():  deep"]);
    assert_eq!(code, 3);
}

/// One source for both systems.
#[test]
fn rust_on_both() {
    let targets = [("threads", "rustc -O -C target-feature=+crt-static"), ("threads.exe", "rustc -O --target x86_64-pc-windows-gnu")];
    for (out, line) in targets {
        let Some(file) = build("threads.rs", out, line) else { continue };
        let mut s = sandbox(&[&file]);
        let (code, output) = talk(&mut s, &format!("/apps/{out} 中文"), &["typed\n"]);
        assert_has(&output, &[
            "args [\"中文\"]", "joined [0, 2, 4, 6] sum 6000", "got message", "late true true", "map 961", "read \"file\\n\"", "folder [\"d\", \"r.txt\"]",
            "missing Err(NotFound)", "denied Err(PermissionDenied)", "caught true", "line \"typed\"",
        ]);
        assert_eq!(code, 3);
        assert!(s.disk.nodes.contains_key("/home/threads/d/e"));
    }
}

#[test]
fn go_on_both() {
    for (out, system) in [("routines", "linux"), ("routines.exe", "windows")] {
        if Command::new("go").arg("version").output().is_err() {
            return eprintln!("skipped: no Go");
        }
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
        let file = folder.join(out);
        let ok = Command::new("go")
            .args(["build", "-o", file.to_str().unwrap(), "programs/routines.go"])
            .env("GOOS", system)
            .env("CGO_ENABLED", "0")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .status();
        assert!(ok.unwrap().success());
        let (code, output) = talk(&mut sandbox(&[&file]), &format!("/apps/{out} z"), &[]);
        assert_has(&output, &["[z]", "sum 285", "gc ok", "recovered: runtime error"]);
        assert_eq!(code, 0);
    }
}

#[test]
fn what_is_no_program_is_refused() {
    let mut s = Sandbox::default();
    for (name, data) in [("a", &b""[..]), ("b", b"text"), ("c", b"\x7FELF"), ("d", b"MZ")] {
        s.add(&format!("/apps/{name}"), data);
        assert!(s.world.launch(&mut s.disk, &format!("/apps/{name}"), &[]).is_err());
    }
    assert!(s.world.launch(&mut s.disk, "/apps/none", &[]).is_err());
    assert_eq!(s.world.processes().count(), 0);
}

/// Damaged files must not do more than fail.
#[test]
fn damaged_programs_are_harmless() {
    let mut seed = 1u32;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize
    };
    for original in [sample::linux(), sample::windows()] {
        for _ in 0..300 {
            let mut data = original.clone();
            for _ in 0..1 + random() % 4 {
                let at = random() % data.len();
                data[at] = random() as u8;
            }
            let mut s = Sandbox::default();
            s.add("/apps/x", &data);
            let Ok(session) = s.world.launch(&mut s.disk, "/apps/x", &[]) else { continue };
            for _ in 0..50 {
                let Some(tid) = s.world.next(&mut s.disk) else { break };
                let (regs, space) = s.world.context(tid).unwrap();
                let trap = space.run(regs);
                s.world.trap(&mut s.disk, tid, trap);
            }
            s.world.stop(&mut s.disk, session);
        }
    }
}
