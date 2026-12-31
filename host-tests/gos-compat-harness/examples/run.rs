//! Runs a program from this machine: `cargo run --example run -- FILE [ARGS]`.
//! Lines from standard input go to its terminal.
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
fn main() {}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn main() {
    use std::io::BufRead;
    let mut args = std::env::args().skip(1);
    let file = args.next().expect("which program?");
    let name = file.rsplit('/').next().unwrap();
    let mut sandbox = gos_compat_harness::Sandbox::default();
    sandbox.add(&format!("/apps/{name}"), &std::fs::read(&file).unwrap());
    let folder = std::path::Path::new(&file).parent().unwrap();
    for dll in std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "dll")) {
        sandbox.add(&format!("/apps/{}", dll.file_name().unwrap().to_str().unwrap()), &std::fs::read(&dll).unwrap());
    }
    let line = std::iter::once(format!("/apps/{name}")).chain(args.map(|a| format!("'{a}'"))).collect::<Vec<_>>().join(" ");
    let session = sandbox.start(&line);
    let mut input = std::io::stdin().lock().lines();
    loop {
        sandbox.go(session, 60);
        if sandbox.world.sessions[&session].ended.is_some() {
            break;
        }
        match input.next() {
            Some(line) => sandbox.world.paste(session, &(line.unwrap() + "\n")),
            None => break println!("[waiting for input]"),
        }
    }
    print!("{}", sandbox.output(session));
    println!("{:?} -> {:?}", sandbox.world.sessions[&session].terminal.screen.text().lines().last(), sandbox.world.sessions[&session].ended);
    for path in sandbox.disk.nodes.keys().filter(|p| p.starts_with("/home/")) {
        println!("{path}");
    }
}
