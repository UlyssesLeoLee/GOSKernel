//! Structured exceptions: raising, unwinding the stack with the tables in the
//! modules, and calling the handlers they name.  C++ exceptions, Rust panics
//! and Go's recovery from faults are all built on this.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::cpu::{Regs, FLAGS, OWN_FLAGS};
use crate::files::Host;
use crate::mem::{Fault, Memory, Space};
use crate::win::*;
use crate::world::{Tid, World};

/// Offsets in `CONTEXT`.
const CONTEXT_FLAGS: u64 = 0x30;
const CONTEXT_EFLAGS: u64 = 0x44;
const CONTEXT_GENERAL: u64 = 0x78;
const CONTEXT_RIP: u64 = 0xF8;
const CONTEXT_FLOAT: u64 = 0x100;
const CONTEXT_SIZE: u64 = 0x4D0;
const RECORD_SIZE: u64 = 0x98;
const DISPATCHER_SIZE: u64 = 0x50;

const RSP: usize = 4;

const UNWINDING: u32 = 2;
const TARGET: u32 = 0x20;
/// What a function has a handler for.
const FOR_EXCEPTIONS: u8 = 1;
const FOR_UNWINDING: u8 = 2;

type C<'a, 'b, S, H> = &'a mut Api<'b, S, H>;

apis! { c, name;
    "AddVectoredExceptionHandler" | "RtlAddVectoredExceptionHandler" | "AddVectoredContinueHandler" => {
        let (first, handler) = (c.int(0)?, c.a(1)?);
        // Continue handlers only watch.
        if !name.contains("Continue") {
            let list = &mut c.state()?.vectored;
            list.insert(if first != 0 { 0 } else { list.len() }, handler);
        }
        handler
    },
    "RemoveVectoredExceptionHandler" | "RemoveVectoredContinueHandler" => {
        let handler = c.a(0)?;
        c.state()?.vectored.retain(|&h| h != handler);
        1
    },
    "SetUnhandledExceptionFilter" => {
        let filter = c.a(0)?;
        core::mem::replace(&mut c.state()?.filter, filter)
    },
    "UnhandledExceptionFilter" => 1,
    "RaiseException" | "RaiseFailFastException" | "__fastfail" => {
        if name != "RaiseException" {
            c.kill("程序放弃了运行（fail fast）", 0xC000_0409);
            return Err(Stop::Kept);
        }
        let (code, flags, count, values) = (c.int(0)?, c.int(1)?, c.int(2)?.min(15), c.a(3)?);
        let values = (0..u64::from(count)).map(|i| Ok(c.mem()?.u64(values + 8 * i)?)).collect::<Result<Vec<_>>>()?;
        let context = caller(c)?;
        raise(c, context, code, flags & 1, &values)?
    },
    "RtlCaptureContext" => {
        let (at, context) = (c.a(0)?, caller(c)?);
        save(c.mem()?, at, &context)?;
        0
    },
    "RtlRestoreContext" => {
        let at = c.a(0)?;
        install(c, at)?
    },
    "NtContinue" => {
        let at = c.a(0)?;
        install(c, at)?
    },
    "GetThreadContext" | "SetThreadContext" | "NtGetContextThread" | "NtSetContextThread" => {
        let (h, at) = (c.a(0)?, c.a(1)?);
        let crate::files::Object::Thread(tid, _) = c.object(h)? else { return fail(INVALID_HANDLE) };
        let Some(task) = c.w.tasks.get_mut(&tid) else { return fail(INVALID_HANDLE) };
        let Some(p) = c.w.procs.get_mut(&task.pid) else { return fail(INVALID_HANDLE) };
        if name.contains("Get") {
            save(&mut p.mem, at, &task.regs)?;
        } else {
            load(&mut p.mem, at, &mut task.regs)?;
        }
        u64::from(!name.starts_with("Nt"))
    },
    "RtlLookupFunctionEntry" => {
        let (pc, base) = (c.a(0)?, c.a(1)?);
        match entry_for(c, pc)? {
            Some(e) => {
                c.mem()?.put_u64(base, e.base)?;
                e.at
            }
            None => {
                c.mem()?.put_u64(base, 0)?;
                0
            }
        }
    },
    "RtlPcToFileHeader" => {
        let (pc, at) = (c.a(0)?, c.a(1)?);
        let base = c.state()?.modules.iter().find(|m| (m.base..m.base + m.size).contains(&pc)).map_or(0, |m| m.base);
        c.mem()?.put_u64(at, base)?;
        base
    },
    "RtlAddFunctionTable" | "RtlDeleteFunctionTable" | "RtlInstallFunctionTableCallback" => 1,
    "RtlVirtualUnwind" => {
        let (kind, base, pc, at, context) = (c.int(0)?, c.a(1)?, c.a(2)?, c.a(3)?, c.a(4)?);
        let (data, frame) = (c.a(5)?, c.a(6)?);
        let mut regs = Regs::new(0, 0);
        load(c.mem()?, context, &mut regs)?;
        regs.rip = pc;
        let entry = Entry { at, base };
        let done = unwind_one(c.mem()?, &mut regs, Some(&entry))?;
        save(c.mem()?, context, &regs)?;
        c.mem()?.put_u64(frame, done.frame)?;
        c.mem()?.put_u64(data, done.data)?;
        if u32::from(done.kinds) & kind != 0 { done.handler } else { 0 }
    },
    "RtlUnwindEx" | "RtlUnwind" => {
        let (frame, to, record, value) = (c.a(0)?, c.a(1)?, c.a(2)?, c.a(3)?);
        let context = if name == "RtlUnwindEx" { c.a(4)? } else { 0 };
        unwind(c, frame, to, record, value, context)?
    },
    "__C_specific_handler" => {
        let (record, frame, context, dispatcher) = (c.a(0)?, c.a(1)?, c.a(2)?, c.a(3)?);
        let next = c.mem()?.u32(dispatcher + 0x48)?;
        scope_step(c, Scope { record, frame, context, dispatcher, next, pointers: 0 })?
    },

    "_setjmp" | "_setjmpex" | "__intrinsic_setjmp" | "__intrinsic_setjmpex" | "setjmp" => {
        let (at, r) = (c.a(0)?, caller(c)?);
        let list = [0, r.rbx, r.rsp, r.rbp, r.rsi, r.rdi, r.r12, r.r13, r.r14, r.r15, r.rip, 0x027F_0000_1F80];
        for (i, v) in list.into_iter().enumerate() {
            c.mem()?.put_u64(at + 8 * i as u64, v)?;
        }
        // xmm6 to xmm15
        c.mem()?.write(at + 96, &r.fx[256..416])?;
        0
    },
    "longjmp" => {
        let (at, value) = (c.a(0)?, c.int(1)?);
        let mut v = [0; 11];
        for (i, v) in v.iter_mut().enumerate() {
            *v = c.mem()?.u64(at + 8 * i as u64)?;
        }
        let float = c.mem()?.bytes(at + 96, 160)?;
        let r = c.regs()?;
        [r.rbx, r.rsp, r.rbp, r.rsi, r.rdi, r.r12, r.r13, r.r14, r.r15, r.rip] = [v[1], v[2], v[3], v[4], v[5], v[6], v[7], v[8], v[9], v[10]];
        r.fx[256..416].copy_from_slice(&float);
        r.rax = value.max(1).into();
        forget_frames(c)?;
        return Err(Stop::Kept);
    },
}

// ── Contexts ─────────────────────────────────────────────────────────────

fn general(r: &mut Regs) -> [&mut u64; 16] {
    [
        &mut r.rax, &mut r.rcx, &mut r.rdx, &mut r.rbx, &mut r.rsp, &mut r.rbp, &mut r.rsi, &mut r.rdi, &mut r.r8, &mut r.r9,
        &mut r.r10, &mut r.r11, &mut r.r12, &mut r.r13, &mut r.r14, &mut r.r15,
    ]
}

fn save<S: Space>(mem: &mut Memory<S>, at: u64, regs: &Regs) -> core::result::Result<(), Fault> {
    let mut regs = regs.clone();
    mem.fill(at, CONTEXT_FLOAT, 0)?;
    mem.put_u32(at + CONTEXT_FLAGS, 0x0010_000F)?;
    mem.put_u32(at + CONTEXT_FLAGS + 4, 0x1F80)?;
    mem.put_u16(at + 0x38, 0x33)?;
    mem.put_u16(at + 0x42, 0x2B)?;
    mem.put_u32(at + CONTEXT_EFLAGS, regs.rflags as u32)?;
    for (i, v) in general(&mut regs).into_iter().enumerate() {
        mem.put_u64(at + CONTEXT_GENERAL + 8 * i as u64, *v)?;
    }
    mem.put_u64(at + CONTEXT_RIP, regs.rip)?;
    mem.write(at + CONTEXT_FLOAT, &regs.fx)
}

fn load<S: Space>(mem: &mut Memory<S>, at: u64, regs: &mut Regs) -> core::result::Result<(), Fault> {
    let flags = mem.u32(at + CONTEXT_FLAGS)?;
    if flags & 1 != 0 {
        regs.rsp = mem.u64(at + CONTEXT_GENERAL + 8 * RSP as u64)?;
        regs.rip = mem.u64(at + CONTEXT_RIP)?;
        regs.rflags = u64::from(mem.u32(at + CONTEXT_EFLAGS)?) & OWN_FLAGS | FLAGS;
    }
    if flags & 2 != 0 {
        for (i, v) in general(regs).into_iter().enumerate().filter(|(i, _)| *i != RSP) {
            *v = mem.u64(at + CONTEXT_GENERAL + 8 * i as u64)?;
        }
    }
    if flags & 8 != 0 {
        mem.read(at + CONTEXT_FLOAT, &mut regs.fx)?;
        // Reserved bits would fault when the kernel loads them.
        regs.fx[26..28].fill(0);
    }
    Ok(())
}

/// The registers as they will be when the current call returns.
fn caller<S: Space, H: Host<Space = S>>(c: C<S, H>) -> Result<Regs> {
    let mut r = c.regs()?.clone();
    r.rip = c.mem()?.u64(r.rsp)?;
    r.rsp += 8;
    r.rcx = r.r10;
    Ok(r)
}

/// Go on with a context from the program's memory.
fn install<S: Space, H: Host<Space = S>>(c: C<S, H>, at: u64) -> Result<u64> {
    let mut regs = c.regs()?.clone();
    load(c.mem()?, at, &mut regs)?;
    *c.regs()? = regs;
    forget_frames(c)?;
    Err(Stop::Kept)
}

/// Calls that were made further down the stack will not return any more.
fn forget_frames<S: Space, H: Host<Space = S>>(c: C<S, H>) -> Result<()> {
    let rsp = c.regs()?.rsp;
    let frames = &mut c.thread()?.frames;
    while frames.len() > 1 && frames.last().is_some_and(|f| f.rsp < rsp) {
        frames.pop();
    }
    Ok(())
}

// ── Unwinding one function ───────────────────────────────────────────────

/// An entry of a module's function table.
#[derive(Clone, Copy)]
struct Entry {
    at: u64,
    base: u64,
}

fn entry_for<S: Space, H: Host<Space = S>>(c: C<S, H>, pc: u64) -> Result<Option<Entry>> {
    let p = c.p()?;
    let Some(m) = p.win.modules.iter().find(|m| (m.base..m.base + m.size).contains(&pc)) else { return Ok(None) };
    let rva = (pc - m.base) as u32;
    let (mut low, mut high) = (0, (m.unwind.1 - m.unwind.0) / 12);
    while low < high {
        let middle = (low + high) / 2;
        let at = m.unwind.0 + 12 * middle;
        if rva < p.mem.u32(at)? {
            high = middle;
        } else if rva >= p.mem.u32(at + 4)? {
            low = middle + 1;
        } else {
            return Ok(Some(Entry { at, base: m.base }));
        }
    }
    Ok(None)
}

#[derive(Default)]
struct Unwound {
    /// The function's frame, as handlers know it.
    frame: u64,
    handler: u64,
    data: u64,
    kinds: u8,
}

/// Turn the registers within a function into those of its caller.
fn unwind_one<S: Space>(mem: &mut Memory<S>, r: &mut Regs, entry: Option<&Entry>) -> core::result::Result<Unwound, Fault> {
    let mut out = Unwound { frame: r.rsp, ..Unwound::default() };
    let Some(entry) = entry else {
        // A function without an entry has not touched the stack.
        r.rip = mem.u64(r.rsp)?;
        r.rsp += 8;
        return Ok(out);
    };
    let begin = mem.u32(entry.at)?;
    let mut offset = (r.rip - entry.base) as u32 - begin;
    let mut info = entry.base + u64::from(mem.u32(entry.at + 8)?);
    let mut machine = false;
    for depth in 0..32 {
        let head = mem.u32(info)?.to_le_bytes();
        let (kinds, count, register) = (head[0] >> 3, u64::from(head[2]), usize::from(head[3] & 15));
        let above = 16 * u64::from(head[3] >> 4);
        let codes = (0..count).map(|i| mem.u16(info + 4 + 2 * i)).collect::<core::result::Result<Vec<_>, _>>()?;
        let done = |code: u16| u32::from(code as u8) <= offset;
        // The frame register only counts once it has been set.
        let set = register != 0 && (offset >= head[1].into() || codes.iter().any(|&code| code >> 8 & 15 == 3 && done(code)));
        let frame = if set { general(r)[register].wrapping_sub(above) } else { r.rsp };
        if depth == 0 {
            out.frame = frame;
        }
        let mut i = 0;
        while i < codes.len() {
            let code = codes[i];
            let (operation, value) = (code >> 8 & 15, usize::from(code >> 12));
            let slot = |k: usize| u64::from(codes.get(i + k).copied().unwrap_or(0));
            let far = slot(1) | slot(2) << 16;
            let (used, active) = (match operation {
                0 | 2 | 3 | 10 => 1,
                1 if value == 0 => 2,
                1 | 5 | 9 => 3,
                _ => 2,
            }, done(code));
            if active {
                match operation {
                    0 => {
                        *general(r)[value] = mem.u64(r.rsp)?;
                        r.rsp += 8;
                    }
                    1 => r.rsp = r.rsp.wrapping_add(if value == 0 { 8 * slot(1) } else { far }),
                    2 => r.rsp += 8 * value as u64 + 8,
                    3 => r.rsp = frame,
                    4 => *general(r)[value] = mem.u64(frame.wrapping_add(8 * slot(1)))?,
                    5 => *general(r)[value] = mem.u64(frame.wrapping_add(far))?,
                    8 | 9 => {
                        let from = frame.wrapping_add(if operation == 8 { 16 * slot(1) } else { far });
                        let at = 160 + 16 * value;
                        mem.read(from, &mut r.fx[at..at + 16])?;
                    }
                    10 => {
                        let at = r.rsp + 8 * value as u64;
                        (r.rip, r.rsp) = (mem.u64(at)?, mem.u64(at + 24)?);
                        machine = true;
                    }
                    _ => {}
                }
            }
            i += used;
        }
        let after = info + 4 + 2 * count.next_multiple_of(2);
        if kinds & 4 != 0 {
            // The rest of the prologue is described elsewhere.
            info = entry.base + u64::from(mem.u32(after + 8)?);
            offset = u32::MAX;
            continue;
        }
        if kinds & 3 != 0 {
            out.kinds = kinds & 3;
            out.handler = entry.base + u64::from(mem.u32(after)?);
            out.data = after + 4;
        }
        break;
    }
    if !machine {
        r.rip = mem.u64(r.rsp)?;
        r.rsp += 8;
    }
    Ok(out)
}

/// Fill in a `DISPATCHER_CONTEXT`.
fn describe<S: Space>(mem: &mut Memory<S>, at: u64, pc: u64, entry: &Entry, f: &Unwound, context: u64, to: u64) -> core::result::Result<(), Fault> {
    for (i, v) in [pc, entry.base, entry.at, f.frame, to, context, f.handler, f.data, 0, 0].into_iter().enumerate() {
        mem.put_u64(at + 8 * i as u64, v)?;
    }
    Ok(())
}

/// Step from this library's own call back into the function that caused it.
fn cross<S: Space, H: Host<Space = S>>(c: C<S, H>, r: &mut Regs, depth: &mut usize) -> Result<bool> {
    let index = c.thread()?.frames.len().checked_sub(*depth + 1);
    *depth += 1;
    let Some(index) = index.filter(|&i| i > 0) else { return Ok(false) };
    let frame = &c.thread()?.frames[index];
    match &frame.what {
        What::Raise(raise) => *r = (*raise.origin).clone(),
        // Raised while leaving a function: that one gets to see it too.
        What::Unwind(unwind) => {
            let here = unwind.here;
            load(c.mem()?, here, r)?;
        }
        What::Thread => return Ok(false),
        _ => {
            r.rsp = frame.rsp;
            r.rip = c.mem()?.u64(r.rsp)?;
            r.rsp += 8;
        }
    }
    Ok(true)
}

// ── Raising ──────────────────────────────────────────────────────────────

/// Looking for a handler, function by function.
pub struct Raise {
    pointers: u64,
    record: u64,
    /// Registers where it happened; handlers may change this record of them.
    context: u64,
    origin: Box<Regs>,
    /// Where the search has got to.
    walk: u64,
    dispatcher: u64,
    vectored: usize,
    /// Calls of this library that the search has passed.
    depth: usize,
    /// The program's last filter has been asked.
    last: bool,
    /// A function's own handler was called, not a vectored one.
    own: bool,
}

fn raise<S: Space, H: Host<Space = S>>(c: C<S, H>, context: Regs, code: u32, flags: u32, values: &[u64]) -> Result<u64> {
    let size = 2 * CONTEXT_SIZE + RECORD_SIZE + DISPATCHER_SIZE + 0x20;
    let at = context.rsp.wrapping_sub(size + 128) & !63;
    let (record, copy, walk) = (at, at + 0xC0, at + 0xC0 + CONTEXT_SIZE);
    let dispatcher = walk + CONTEXT_SIZE;
    let pointers = dispatcher + DISPATCHER_SIZE;
    let mem = c.mem()?;
    mem.fill(record, RECORD_SIZE, 0)?;
    mem.put_u32(record, code)?;
    mem.put_u32(record + 4, flags)?;
    mem.put_u64(record + 16, context.rip)?;
    mem.put_u32(record + 24, values.len() as u32)?;
    for (i, v) in values.iter().enumerate() {
        mem.put_u64(record + 32 + 8 * i as u64, *v)?;
    }
    save(mem, copy, &context)?;
    save(mem, walk, &context)?;
    mem.put_u64(pointers, record)?;
    mem.put_u64(pointers + 8, copy)?;
    let r = c.regs()?;
    (r.rsp, r.rip) = (at, context.rip);
    step(c, Raise { pointers, record, context: copy, origin: Box::new(context), walk, dispatcher, vectored: 0, depth: 0, last: false, own: false })
}

fn step<S: Space, H: Host<Space = S>>(c: C<S, H>, mut s: Raise) -> Result<u64> {
    if let Some(&handler) = c.state()?.vectored.get(s.vectored) {
        s.vectored += 1;
        return c.enter(handler, &[s.pointers], What::Raise(s));
    }
    let mut r = Regs::new(0, 0);
    load(c.mem()?, s.walk, &mut r)?;
    loop {
        if r.rip == RETURN {
            if !cross(c, &mut r, &mut s.depth)? {
                break;
            }
            continue;
        }
        if r.rip == 0 {
            break;
        }
        let (pc, sp) = (r.rip, r.rsp);
        let entry = entry_for(c, pc)?;
        let Ok(f) = unwind_one(c.mem()?, &mut r, entry.as_ref()) else { break };
        if r.rsp <= sp {
            break;
        }
        if let Some(entry) = entry.filter(|_| f.kinds & FOR_EXCEPTIONS != 0) {
            s.own = true;
            save(c.mem()?, s.walk, &r)?;
            describe(c.mem()?, s.dispatcher, pc, &entry, &f, s.walk, 0)?;
            return c.enter(f.handler, &[s.record, f.frame, s.context, s.dispatcher], What::Raise(s));
        }
    }
    let filter = c.state()?.filter;
    if filter != 0 && !s.last {
        s.last = true;
        return c.enter(filter, &[s.pointers], What::Raise(s));
    }
    unhandled(c, &s)
}

pub fn raise_goes_on<S: Space, H: Host<Space = S>>(c: C<S, H>, s: Raise, value: i32) -> Result<u64> {
    let resume = if s.last {
        match value {
            -1 => true,
            _ => return unhandled(c, &s),
        }
    } else {
        value == if s.own { 0 } else { -1 }
    };
    if resume {
        // A context holds only the lower halves.
        c.regs()?.ymm = s.origin.ymm;
        install(c, s.context)
    } else { step(c, s) }
}

fn unhandled<S: Space, H: Host<Space = S>>(c: C<S, H>, s: &Raise) -> Result<u64> {
    let mem = c.mem()?;
    let (code, at, access, address) = (mem.u32(s.record)?, mem.u64(s.record + 16)?, mem.u64(s.record + 32)?, mem.u64(s.record + 40)?);
    let what: String = match code {
        0xC000_0005 => {
            let how = match access {
                0 => "读取",
                1 => "写入",
                _ => "执行",
            };
            format!("{how}了无效的地址 {address:#x}")
        }
        0xC000_0094 => "除以零".into(),
        0xC000_001D => "CPU 不支持的指令".into(),
        0xC000_00FD => "栈溢出".into(),
        0x8000_0003 => "断点".into(),
        0xE06D_7363 => "没有捕获的 C++ 异常".into(),
        _ => format!("没有处理的异常 {code:#x}"),
    };
    c.kill(&format!("程序出错：{what}（指令 {at:#x}）"), code);
    Err(Stop::Kept)
}

/// A fault in the program.  False if it is beyond handling.
pub(crate) fn fault<S: Space, H: Host<Space = S>>(w: &mut World<S>, h: &mut H, tid: Tid, code: u32, values: &[u64]) -> bool {
    let Some(task) = w.tasks.get(&tid) else { return true };
    let (pid, context) = (task.pid, (*task.regs).clone());
    let mut c = Api { w, h, tid, pid };
    match raise(&mut c, context, code, 0, values) {
        Err(Stop::Kept) => true,
        _ => !c.w.tasks.contains_key(&tid),
    }
}

// ── Unwinding to a handler ───────────────────────────────────────────────

/// Leaving functions one by one, letting each clean up.
pub struct Unwind {
    frame: u64,
    to: u64,
    record: u64,
    value: u64,
    /// The caller's context record, which handlers get to see.
    context: u64,
    /// Registers of the function being left, and then of its caller.
    here: u64,
    dispatcher: u64,
    depth: usize,
    /// The handler of the target itself is running.
    arrived: bool,
}

fn unwind<S: Space, H: Host<Space = S>>(c: C<S, H>, frame: u64, to: u64, record: u64, value: u64, context: u64) -> Result<u64> {
    let mut r = caller(c)?;
    r.rax = value;
    let size = 2 * CONTEXT_SIZE + RECORD_SIZE + DISPATCHER_SIZE + 0x20;
    let at = r.rsp.wrapping_sub(size + 256) & !63;
    let (own, here) = (at, at + 0xC0);
    let spare = here + CONTEXT_SIZE;
    let dispatcher = spare + CONTEXT_SIZE;
    let mem = c.mem()?;
    let record = if record == 0 {
        mem.fill(own, RECORD_SIZE, 0)?;
        mem.put_u32(own, 0xC000_0027)?;
        mem.put_u64(own + 16, r.rip)?;
        own
    } else {
        record
    };
    let flags = mem.u32(record + 4)?;
    mem.put_u32(record + 4, flags | UNWINDING)?;
    save(mem, here, &r)?;
    let context = if context == 0 { spare } else { context };
    save(mem, context, &r)?;
    let regs = c.regs()?;
    (regs.rsp, regs.rip) = (at, r.rip);
    leave(c, Unwind { frame, to, record, value, context, here, dispatcher, depth: 0, arrived: false })
}

fn leave<S: Space, H: Host<Space = S>>(c: C<S, H>, mut s: Unwind) -> Result<u64> {
    let mut r = Regs::new(0, 0);
    loop {
        load(c.mem()?, s.here, &mut r)?;
        if s.arrived {
            r.rip = s.to;
            r.rax = s.value;
            save(c.mem()?, s.here, &r)?;
            return install(c, s.here);
        }
        if r.rip == RETURN {
            if !cross(c, &mut r, &mut s.depth)? {
                return Err(Stop::Fault);
            }
            save(c.mem()?, s.here, &r)?;
            continue;
        }
        let (pc, sp) = (r.rip, r.rsp);
        let entry = entry_for(c, pc)?;
        let f = unwind_one(c.mem()?, &mut r, entry.as_ref())?;
        if r.rsp <= sp || s.frame != 0 && f.frame > s.frame {
            return Err(Stop::Fault); // the target is not on this stack
        }
        let target = f.frame == s.frame;
        s.arrived = target;
        if let Some(entry) = entry.filter(|_| f.kinds & FOR_UNWINDING != 0) {
            let flags = c.mem()?.u32(s.record + 4)?;
            c.mem()?.put_u32(s.record + 4, if target { flags | TARGET } else { flags })?;
            describe(c.mem()?, s.dispatcher, pc, &entry, &f, s.here, s.to)?;
            return c.enter(f.handler, &[s.record, f.frame, s.context, s.dispatcher], What::Unwind(s));
        }
        if !target {
            save(c.mem()?, s.here, &r)?;
        }
    }
}

pub fn unwind_goes_on<S: Space, H: Host<Space = S>>(c: C<S, H>, s: Unwind) -> Result<u64> {
    if !s.arrived {
        let mut r = Regs::new(0, 0);
        load(c.mem()?, s.here, &mut r)?;
        let entry = entry_for(c, r.rip)?;
        unwind_one(c.mem()?, &mut r, entry.as_ref())?;
        save(c.mem()?, s.here, &r)?;
    }
    leave(c, s)
}

// ── `__try` in C ─────────────────────────────────────────────────────────

/// `__C_specific_handler` going through a function's table of `__try` blocks.
pub struct Scope {
    record: u64,
    frame: u64,
    context: u64,
    dispatcher: u64,
    next: u32,
    pointers: u64,
}

fn scope_step<S: Space, H: Host<Space = S>>(c: C<S, H>, mut s: Scope) -> Result<u64> {
    let mem = c.mem()?;
    let flags = mem.u32(s.record + 4)?;
    let (pc, base) = (mem.u64(s.dispatcher)?, mem.u64(s.dispatcher + 8)?);
    let (to, table) = (mem.u64(s.dispatcher + 0x20)?, mem.u64(s.dispatcher + 0x38)?);
    let rva = pc.wrapping_sub(base);
    let count = mem.u32(table)?;
    while s.next < count {
        let at = table + 4 + 16 * u64::from(s.next);
        let mem = c.mem()?;
        let (begin, end) = (u64::from(mem.u32(at)?), u64::from(mem.u32(at + 4)?));
        let (handler, target) = (u64::from(mem.u32(at + 8)?), u64::from(mem.u32(at + 12)?));
        s.next += 1;
        if !(begin..end).contains(&rva) {
            continue;
        }
        if flags & UNWINDING != 0 {
            // Arrived in the same block: what is further out stays.
            if flags & TARGET != 0 && (begin..end).contains(&to.wrapping_sub(base)) && target == 0 {
                break;
            }
            if target != 0 {
                if flags & TARGET != 0 && base + target == to {
                    break;
                }
                continue;
            }
            // `__finally`
            c.mem()?.put_u32(s.dispatcher + 0x48, s.next)?;
            let frame = s.frame;
            return c.enter(base + handler, &[1, frame], What::Scope(s));
        }
        if target == 0 {
            continue;
        }
        if handler == 1 {
            return execute(c, &s, base + target);
        }
        // The filter gets the usual pair of pointers.
        if s.pointers == 0 {
            let r = c.regs()?;
            r.rsp -= 16;
            s.pointers = r.rsp;
            let (record, context, at) = (s.record, s.context, s.pointers);
            c.mem()?.put_u64(at, record)?;
            c.mem()?.put_u64(at + 8, context)?;
        }
        let args = [s.pointers, s.frame];
        return c.enter(base + handler, &args, What::Scope(s));
    }
    finish(c, &s, 1)
}

/// Return from the handler, giving back the room for the pointers.
fn finish<S: Space, H: Host<Space = S>>(c: C<S, H>, s: &Scope, value: u64) -> Result<u64> {
    if s.pointers != 0 {
        c.regs()?.rsp = s.pointers + 16;
    }
    Ok(value)
}

fn execute<S: Space, H: Host<Space = S>>(c: C<S, H>, s: &Scope, to: u64) -> Result<u64> {
    finish(c, s, 0)?;
    let code = c.mem()?.u32(s.record)?;
    unwind(c, s.frame, to, s.record, code.into(), s.context)
}

pub fn scope_goes_on<S: Space, H: Host<Space = S>>(c: C<S, H>, s: Scope, value: i32) -> Result<u64> {
    if c.mem()?.u32(s.record + 4)? & UNWINDING != 0 {
        return scope_step(c, s);
    }
    match value {
        0 => scope_step(c, s),
        1.. => {
            let base = c.mem()?.u64(s.dispatcher + 8)?;
            let table = c.mem()?.u64(s.dispatcher + 0x38)?;
            let target = c.mem()?.u32(table + 4 + 16 * u64::from(s.next - 1) + 12)?;
            execute(c, &s, base + u64::from(target))
        }
        _ => finish(c, &s, 0),
    }
}
