//! Loads a Linux program: static, position-independent, or dynamically linked
//! if its loader is in the file graph.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::cpu::Regs;
use crate::files::Host;
use crate::mem::{page_of, Fault, Memory, Space, EXEC, PAGE, READ, TOP, WRITE};
use crate::win;
use crate::world::{Pid, Process, Program};

const STACK: u64 = 8 << 20;
const STACK_TOP: u64 = TOP - 0x1_0000;
const PROGRAM_BASE: u64 = 0x10_0000_0000;
const LOADER_BASE: u64 = 0x18_0000_0000;

const LOAD: u32 = 1;
const INTERP: u32 = 3;
const PHDR: u32 = 6;

struct Loaded {
    entry: u64,
    base: u64,
    headers: u64,
    count: u16,
    end: u64,
    loader: Option<String>,
}

fn word<const N: usize>(b: &[u8], at: usize) -> u64 {
    let mut out = [0; 8];
    if let Some(part) = b.get(at..at + N) {
        out[..N].copy_from_slice(part);
    }
    u64::from_le_bytes(out)
}

pub(crate) fn read<H: Host>(h: &mut H, path: &str, at: u64, len: u64) -> Option<Vec<u8>> {
    let mut out = vec![0; usize::try_from(len).ok().filter(|&l| l <= 1 << 20)?];
    (h.read(path, at, &mut out)? == out.len()).then_some(out)
}

/// Copy part of a file into memory, piece by piece.
pub(crate) fn copy_in<H: Host>(h: &mut H, mem: &mut Memory<impl Space>, path: &str, at: u64, len: u64, to: u64) -> Result<(), String> {
    const PIECE: u64 = 64 * 1024;
    let mut done = 0;
    while done < len {
        let part = PIECE.min(len - done);
        let bytes = read(h, path, at + done, part).ok_or("程序文件不完整")?;
        mem.poke(to + done, &bytes).map_err(|_| "程序太大，超出沙盒的内存上限")?;
        done += part;
    }
    Ok(())
}

fn map<H: Host>(h: &mut H, mem: &mut Memory<impl Space>, path: &str, base_if_movable: u64) -> Result<Loaded, String> {
    let bad = || format!("{path} 不是完整的 64 位 Linux 程序");
    let head = read(h, path, 0, 64).ok_or_else(bad)?;
    if head[4] == 1 {
        return Err("这是 32 位程序；目前只支持 64 位程序".into());
    }
    if head[..6] != *b"\x7FELF\x02\x01" || word::<2>(&head, 18) != 62 {
        return Err("这个程序不是为 x86-64 处理器编译的".into());
    }
    let movable = match word::<2>(&head, 16) {
        2 => false,
        3 => true,
        _ => return Err(bad()),
    };
    let (table, count) = (word::<8>(&head, 32), word::<2>(&head, 56) as u16);
    if word::<2>(&head, 54) != 56 {
        return Err(bad());
    }
    let table_bytes = read(h, path, table, u64::from(count) * 56).ok_or_else(bad)?;
    let base = if movable { base_if_movable } else { 0 };
    let mut out = Loaded { entry: base.wrapping_add(word::<8>(&head, 24)), base, headers: 0, count, end: 0, loader: None };
    for ph in table_bytes.chunks_exact(56) {
        let (kind, flags) = (word::<4>(ph, 0) as u32, word::<4>(ph, 4));
        let [offset, address, file_len, len] = [8, 16, 32, 40].map(|at| word::<8>(ph, at));
        let start = base.checked_add(address).filter(|s| s.checked_add(len).is_some_and(|e| e < TOP)).ok_or_else(bad)?;
        match kind {
            INTERP => {
                let name = read(h, path, offset, file_len.min(256)).ok_or_else(bad)?;
                out.loader = Some(String::from_utf8_lossy(name.split(|&b| b == 0).next().unwrap_or(&[])).into_owned());
            }
            PHDR => out.headers = start,
            LOAD if len > 0 => {
                if file_len > len {
                    return Err(bad());
                }
                let access = [(4, READ), (2, WRITE), (1, EXEC)].iter().filter(|(f, _)| flags & f != 0).fold(0, |a, (_, b)| a | b);
                // Segments may share a page; keep what is already there.
                let (first, last) = (page_of(start), (start + len).next_multiple_of(PAGE));
                let from = if mem.is_free(first, PAGE) { first } else { first + PAGE };
                if from < last {
                    mem.map(from, last - from, access).ok_or_else(bad)?;
                }
                copy_in(h, mem, path, offset, file_len, start)?;
                out.end = out.end.max(last);
                if out.headers == 0 && (offset..offset.saturating_add(file_len)).contains(&table) {
                    out.headers = start + (table - offset);
                }
            }
            _ => {}
        }
    }
    if out.end == 0 {
        return Err(bad());
    }
    Ok(out)
}

pub(crate) fn load<S: Space, H: Host>(
    procs: &mut BTreeMap<Pid, Process<S>>,
    h: &mut H,
    pid: Pid,
    program: &Program,
) -> Result<(Regs, win::Thread), String> {
    let p = procs.get_mut(&pid).ok_or("no such process")?;
    let mem = &mut p.mem;
    let main = map(h, mem, program.path, PROGRAM_BASE)?;
    p.heap = (main.end, main.end);
    let mut start = main.entry;
    let mut loader_base = 0;
    if let Some(path) = &main.loader {
        if h.stat(path).is_none() {
            return Err(format!("这个程序需要动态库：文件图里没有 {path}。请使用静态链接的版本"));
        }
        let loader = map(h, mem, path, LOADER_BASE)?;
        (start, loader_base) = (loader.entry, loader.base);
    }
    let random = [h.random(), h.random()];
    let sp = stack(mem, program, &main, loader_base, random).map_err(|_| "参数太长")?;
    Ok((Regs::new(start, sp), win::Thread::default()))
}

/// Arguments, environment and auxiliary vector, as the ABI wants them.
fn stack(mem: &mut Memory<impl Space>, program: &Program, main: &Loaded, loader: u64, random: [u64; 2]) -> Result<u64, Fault> {
    mem.map(STACK_TOP - STACK, STACK, READ | WRITE).ok_or(Fault)?;
    let mut at = STACK_TOP;
    let mut push = |mem: &mut Memory<_>, bytes: &[u8]| {
        at -= bytes.len() as u64 + 1;
        // Leaves a zero behind the bytes.
        if at < STACK_TOP - STACK / 4 { Err(Fault) } else { mem.write(at, bytes).map(|()| at) }
    };
    let name = push(mem, program.path.as_bytes())?;
    let args = program.args.iter().map(|a| push(mem, a.as_bytes())).collect::<Result<Vec<_>, _>>()?;
    let env = program.env.iter().map(|a| push(mem, a.as_bytes())).collect::<Result<Vec<_>, _>>()?;
    let platform = push(mem, b"x86_64")?;
    let seed = push(mem, &random.map(u64::to_le_bytes).concat())?;

    let mut words = vec![args.len() as u64];
    words.extend(args);
    words.push(0);
    words.extend(env);
    words.push(0);
    for (key, value) in [
        (3, main.headers),
        (4, 56),
        (5, main.count.into()),
        (6, PAGE),
        (7, loader),
        (8, 0),
        (9, main.entry),
        (11, 1000),
        (12, 1000),
        (13, 1000),
        (14, 1000),
        (15, platform),
        (16, 0x0783_FBFF),
        (17, 100),
        (23, 0),
        (25, seed),
        (31, name),
        (0, 0),
    ] {
        words.extend([key, value]);
    }
    let sp = (seed - 8 * words.len() as u64) & !15;
    for (i, w) in words.iter().enumerate() {
        mem.put_u64(sp + 8 * i as u64, *w)?;
    }
    Ok(sp)
}
