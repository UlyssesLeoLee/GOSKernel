//! Loads a Windows program and the DLLs that come with it.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use crate::cpu::Regs;
use crate::elf::{copy_in, read};
use crate::files::{self, Host};
use crate::mem::{Fault, Memory, Space, EXEC, PAGE, READ, TOP, WRITE};
use crate::win;
use crate::world::{Pid, Process, Program};

#[derive(Clone, Debug)]
pub struct Module {
    /// File name in lower case.
    pub name: String,
    pub path: String,
    pub base: u64,
    pub size: u64,
    /// Zero if it has none.
    pub entry: u64,
    /// Range of unwind entries.
    pub unwind: (u64, u64),
    pub tls: Option<Tls>,
    exports: (u64, u64),
    stack: u64,
}

/// Initial content of the thread-local variables of a module.
#[derive(Clone, Debug)]
pub struct Tls {
    pub data: (u64, u64),
    pub zeroes: u64,
    pub callbacks: Vec<u64>,
}

fn word<const N: usize>(b: &[u8], at: usize) -> Option<u64> {
    let mut out = [0; 8];
    out[..N].copy_from_slice(b.get(at..at + N)?);
    Some(u64::from_le_bytes(out))
}

impl Module {
    fn directory(&self, mem: &mut Memory<impl Space>, index: u64) -> Result<(u64, u64), Fault> {
        let pe = self.base + u64::from(mem.u32(self.base + 60)?);
        if u64::from(mem.u32(pe + 24 + 108)?) <= index {
            return Ok((0, 0));
        }
        let at = pe + 24 + 112 + 8 * index;
        Ok((mem.u32(at)?.into(), mem.u32(at + 4)?.into()))
    }

    /// Address of an exported function, or the name it is forwarded to.
    pub fn export(&self, mem: &mut Memory<impl Space>, wanted: &Symbol) -> Result<Option<Export>, Fault> {
        let (table, size) = self.exports;
        if size == 0 {
            return Ok(None);
        }
        let at = self.base + table;
        let [first, count, names, functions, name_list, ordinals] =
            [16, 20, 24, 28, 32, 36].map(|o| mem.u32(at + o).map(u64::from));
        let (first, count, names, functions, name_list, ordinals) = (first?, count?, names?, functions?, name_list?, ordinals?);
        let index = match wanted {
            Symbol::Ordinal(n) => u64::from(*n).checked_sub(first),
            Symbol::Name(wanted) => {
                // The names are sorted.
                let (mut low, mut high) = (0, names);
                loop {
                    if low >= high {
                        break None;
                    }
                    let middle = (low + high) / 2;
                    let at = mem.u32(self.base + name_list + 4 * middle)?;
                    let name = mem.cstr(self.base + u64::from(at))?;
                    match name.as_slice().cmp(wanted.as_bytes()) {
                        core::cmp::Ordering::Less => low = middle + 1,
                        core::cmp::Ordering::Greater => high = middle,
                        core::cmp::Ordering::Equal => break Some(mem.u16(self.base + ordinals + 2 * middle)?.into()),
                    }
                }
            }
        };
        let Some(index) = index.filter(|&i| i < count) else { return Ok(None) };
        let rva = u64::from(mem.u32(self.base + functions + 4 * index)?);
        Ok(match rva {
            0 => None,
            _ if (table..table + size).contains(&rva) => Some(Export::Forward(mem.string(self.base + rva)?)),
            _ => Some(Export::At(self.base + rva)),
        })
    }
}

pub enum Symbol {
    Name(String),
    Ordinal(u32),
}

pub enum Export {
    At(u64),
    Forward(String),
}

/// Map one image and prepare everything that does not involve other modules.
fn map<H: Host>(h: &mut H, mem: &mut Memory<impl Space>, path: &str) -> Result<Module, String> {
    let bad = || format!("{path} 不是完整的 64 位 Windows 程序");
    let size = h.stat(path).map_or(0, |s| s.size);
    let head = read(h, path, 0, size.min(PAGE)).ok_or_else(bad)?;
    let pe = word::<4>(&head, 60).ok_or_else(bad)? as usize;
    let get2 = |at: usize| word::<2>(&head, pe + at).ok_or_else(bad);
    let get4 = |at: usize| word::<4>(&head, pe + at).ok_or_else(bad);
    let get8 = |at: usize| word::<8>(&head, pe + at).ok_or_else(bad);
    if get4(0)? != 0x4550 {
        return Err(format!("{path} 是 16 位或 DOS 程序，不能运行"));
    }
    if get2(4)? != 0x8664 || get2(24)? != 0x20B {
        return Err("这是 32 位或其他处理器的 Windows 程序；目前只支持 x64 程序".into());
    }
    if get4(24 + 224)? != 0 && get4(24 + 228)? != 0 {
        return Err("这是 .NET 程序，需要 .NET 运行时；目前不支持".into());
    }
    let (sections, optional) = (get2(6)? as usize, get2(20)? as usize);
    let (entry, wanted, size, headers) = (get4(40)?, get8(48)?, get4(80)?.next_multiple_of(PAGE), get4(84)?);
    if size == 0 || size > 1 << 30 {
        return Err(bad());
    }
    let base = if wanted % 0x1_0000 == 0 && wanted < TOP && mem.is_free(wanted, size) {
        wanted
    } else {
        mem.find(size, 0x1_0000).ok_or("内存不足")?
    };
    mem.map(base, size, READ | WRITE).ok_or("内存不足")?;
    copy_in(h, mem, path, 0, headers.min(size), base)?;
    let mut protect = vec![(base, headers.next_multiple_of(PAGE), READ)];
    for i in 0..sections {
        let at = 24 + optional + 40 * i;
        let [len, rva, file_len, offset, flags] = [8, 12, 16, 20, 36].map(|o| get4(at + o));
        let (len, rva, file_len, offset, flags) = (len?, rva?, file_len?, offset?, flags?);
        let len = if len == 0 { file_len } else { len };
        if rva + len > size {
            return Err(bad());
        }
        copy_in(h, mem, path, offset, file_len.min(len), base + rva)?;
        let access = [(0x4000_0000, READ), (0x8000_0000, WRITE), (0x2000_0000, EXEC)];
        let access = access.iter().filter(|(bit, _)| flags & bit != 0).fold(0, |a, (_, b)| a | b);
        if len > 0 {
            protect.push((base + rva, len, access));
        }
    }
    let mut module = Module {
        name: files::name(path).to_lowercase(),
        path: path.to_string(),
        base,
        size,
        entry: if entry == 0 { 0 } else { base + entry },
        unwind: (0, 0),
        tls: None,
        exports: (0, 0),
        stack: get8(24 + 72)?,
    };
    module.finish(mem, base.wrapping_sub(wanted)).map_err(|_| bad())?;
    for (at, len, access) in protect {
        mem.protect(at, len, access).ok_or_else(bad)?;
    }
    Ok(module)
}

impl Module {
    fn finish(&mut self, mem: &mut Memory<impl Space>, moved: u64) -> Result<(), Fault> {
        if moved != 0 {
            self.relocate(mem, moved)?;
        }
        self.exports = self.directory(mem, 0)?;
        let (rva, len) = self.directory(mem, 3)?;
        self.unwind = (self.base + rva, self.base + rva + len / 12 * 12);
        let (rva, len) = self.directory(mem, 9)?;
        if len > 0 {
            let at = self.base + rva;
            let (start, end, mut list) = (mem.u64(at)?, mem.u64(at + 8)?, mem.u64(at + 24)?);
            let zeroes = mem.u32(at + 32)?.into();
            let mut callbacks = Vec::new();
            while list != 0 && callbacks.len() < 64 {
                match mem.u64(list)? {
                    0 => break,
                    f => callbacks.push(f),
                }
                list += 8;
            }
            self.tls = Some(Tls { data: (start, end.max(start)), zeroes, callbacks });
        }
        Ok(())
    }

    fn relocate(&self, mem: &mut Memory<impl Space>, moved: u64) -> Result<(), Fault> {
        let (rva, len) = self.directory(mem, 5)?;
        if len == 0 {
            return Err(Fault); // it has to be where it asked for
        }
        let (mut at, end) = (self.base + rva, self.base + rva + len);
        while at + 8 <= end {
            let (page, block) = (u64::from(mem.u32(at)?), u64::from(mem.u32(at + 4)?));
            if block < 8 {
                break;
            }
            for entry in mem.bytes(at + 8, block - 8)?.chunks_exact(2) {
                let entry = u16::from_le_bytes([entry[0], entry[1]]);
                let to = self.base + page + u64::from(entry & 0xFFF);
                match entry >> 12 {
                    10 => {
                        let v = mem.u64(to)?.wrapping_add(moved);
                        mem.put_u64(to, v)?;
                    }
                    3 => {
                        let v = mem.u32(to)?.wrapping_add(moved as u32);
                        mem.put_u32(to, v)?;
                    }
                    _ => {}
                }
            }
            at += block;
        }
        Ok(())
    }

    /// Tell the program which slot its thread-local variables have.
    fn set_tls_index(&self, mem: &mut Memory<impl Space>, index: u32) -> Result<(), Fault> {
        let (rva, _) = self.directory(mem, 9)?;
        let at = mem.u64(self.base + rva + 16)?;
        mem.poke(at, &index.to_le_bytes())
    }
}

/// Load a module with all it needs.  Those it needs end up before it in the
/// result, which is the order to initialise them in.
pub(crate) fn add<S: Space, H: Host>(h: &mut H, p: &mut Process<S>, path: &str) -> Result<Vec<usize>, String> {
    let module = map(h, &mut p.mem, path)?;
    let index = p.win.modules.len();
    if index >= 64 {
        return Err("DLL 太多".into());
    }
    if module.tls.is_some() {
        module.set_tls_index(&mut p.mem, index as u32).map_err(|_| "TLS 表损坏")?;
    }
    let (base, name) = (module.base, module.name.clone());
    let (table, len) = module.directory(&mut p.mem, 1).map_err(|_| "导入表损坏")?;
    p.win.modules.push(module);
    let mut order = Vec::new();
    let mut at = base + table;
    while len > 0 {
        let broken = |_| format!("{name} 的导入表损坏");
        let entry = [0, 12, 16].map(|o| p.mem.u32(at + o).map(u64::from));
        let (names, dll, slots) = (entry[0].map_err(broken)?, entry[1].map_err(broken)?, entry[2].map_err(broken)?);
        if dll == 0 {
            break;
        }
        let dll = p.mem.string(base + dll).map_err(broken)?.to_lowercase();
        order.extend(need(h, p, &dll)?);
        let mut i = 0;
        loop {
            let entry = p.mem.u64(base + if names != 0 { names } else { slots } + 8 * i).map_err(broken)?;
            if entry == 0 {
                break;
            }
            let symbol = if entry >> 63 != 0 {
                Symbol::Ordinal(entry as u32 & 0xFFFF)
            } else {
                Symbol::Name(p.mem.string(base + entry + 2).map_err(broken)?)
            };
            let to = match resolve(p, &dll, &symbol, 0) {
                Some(to) => to,
                None => win::missing(p, &dll, &symbol).ok_or("缺少的函数太多")?,
            };
            p.mem.poke(base + slots + 8 * i, &to.to_le_bytes()).map_err(broken)?;
            i += 1;
        }
        at += 20;
    }
    order.push(index);
    Ok(order)
}

/// Make sure that a DLL is there: loaded, built in, or loaded now.
pub(crate) fn need<S: Space, H: Host>(h: &mut H, p: &mut Process<S>, dll: &str) -> Result<Vec<usize>, String> {
    if win::is_core(dll) || p.win.modules.iter().any(|m| m.name == dll) {
        return Ok(Vec::new());
    }
    let folder = files::parent(&p.exe).to_string();
    if let Some((name, _)) = h.list(&folder).unwrap_or_default().into_iter().find(|(n, _)| n.to_lowercase() == dll) {
        return add(h, p, &files::normalise(&folder, &name));
    }
    if win::is_builtin(dll) {
        return Ok(Vec::new());
    }
    Err(format!("缺少 {dll}：请把它放在程序旁边"))
}

/// Where a function is, following forwarders.
pub(crate) fn resolve<S: Space>(p: &mut Process<S>, dll: &str, symbol: &Symbol, depth: u32) -> Option<u64> {
    let native = p.win.modules.iter().find(|m| m.name == dll).cloned();
    match native {
        Some(module) => match module.export(&mut p.mem, symbol).ok()?? {
            Export::At(at) => Some(at),
            Export::Forward(to) if depth < 8 => {
                let (dll, name) = to.rsplit_once('.')?;
                let symbol = match name.strip_prefix('#').and_then(|n| n.parse().ok()) {
                    Some(n) => Symbol::Ordinal(n),
                    None => Symbol::Name(name.into()),
                };
                resolve(p, &format!("{}.dll", dll.to_lowercase()), &symbol, depth + 1)
            }
            Export::Forward(_) => None,
        },
        None => match symbol {
            Symbol::Name(name) => win::builtin(name),
            Symbol::Ordinal(n) => win::by_ordinal(dll, *n),
        },
    }
}

pub(crate) fn load<S: Space, H: Host>(
    procs: &mut BTreeMap<Pid, Process<S>>,
    h: &mut H,
    pid: Pid,
    program: &Program,
) -> Result<(Regs, win::Thread), String> {
    let seed = h.random();
    let p = procs.get_mut(&pid).ok_or("no such process")?;
    win::prepare(p, program).ok_or("内存不足")?;
    let order = add(h, p, program.path)?;
    let (base, entry, stack) = {
        let exe = &p.win.modules[0];
        (exe.base, exe.entry, exe.stack)
    };
    if entry == 0 {
        return Err("这是一个 DLL，不是程序".into());
    }
    win::start(p, pid, base, entry, stack.clamp(1 << 20, 8 << 20), &order, seed).ok_or_else(|| "内存不足".into())
}
