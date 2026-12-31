//! The same source as a Linux and as a Windows program.
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    println!("args {args:?}");
    let sum = Arc::new(Mutex::new(0u64));
    let threads: Vec<_> = (0..4)
        .map(|i| {
            let sum = sum.clone();
            thread::spawn(move || {
                for _ in 0..1000 {
                    *sum.lock().unwrap() += i;
                }
                i * 2
            })
        })
        .collect();
    let results: Vec<u64> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    println!("joined {results:?} sum {}", sum.lock().unwrap());
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        tx.send("message").unwrap();
    });
    println!("got {}", rx.recv().unwrap());
    let pair = (Mutex::new(()), Condvar::new());
    let start = Instant::now();
    let (_lock, late) = pair.1.wait_timeout(pair.0.lock().unwrap(), Duration::from_millis(30)).unwrap();
    println!("late {} {}", late.timed_out(), start.elapsed() >= Duration::from_millis(30));
    let map: HashMap<u32, u32> = (0..1000).map(|i| (i, i * i)).collect();
    println!("map {}", map[&31]);
    std::fs::write("r.txt", "file\n").unwrap();
    println!("read {:?}", std::fs::read_to_string("r.txt").unwrap());
    std::fs::create_dir_all("d/e").unwrap();
    let mut names: Vec<_> = std::fs::read_dir(".").unwrap().map(|e| e.unwrap().file_name()).collect();
    names.sort();
    println!("folder {names:?}");
    std::fs::remove_file("r.txt").unwrap();
    println!("missing {:?}", std::fs::read("/nope").map_err(|e| e.kind()));
    println!("denied {:?}", std::fs::write("/apps/x", "").map_err(|e| e.kind()));
    println!("caught {}", thread::spawn(|| panic!("boom")).join().is_err());
    print!("> ");
    std::io::stdout().flush().unwrap();
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).unwrap();
    println!("line {:?}", line.trim_end());
    std::process::exit(3)
}
