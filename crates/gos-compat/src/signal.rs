//! Linux signals.

use alloc::collections::BTreeMap;

use crate::cpu::{Regs, FLAGS, OWN_FLAGS};
use crate::files::Host;
use crate::mem::{Fault, Memory, Space};
use crate::world::{Pid, Tid, World};

pub const INTERRUPT: u32 = 2;
pub const QUIT: u32 = 3;
pub const ILLEGAL: u32 = 4;
pub const TRAP: u32 = 5;
pub const ARITHMETIC: u32 = 8;
pub const KILL: u32 = 9;
pub const SEGMENT: u32 = 11;
pub const PIPE: u32 = 13;
pub const TERMINATE: u32 = 15;
pub const CHILD: u32 = 17;
const STOP: u32 = 19;
/// Child, continue, stops, urgent, window change: nothing happens by default.
const HARMLESS: u64 = 1 << 17 | 1 << 18 | 1 << 20 | 1 << 21 | 1 << 22 | 1 << 23 | 1 << 28;

const DEFAULT: u64 = 0;
const IGNORE: u64 = 1;

const RESTART: u64 = 0x1000_0000;
const ON_STACK: u64 = 0x0800_0000;
const NO_DEFER: u64 = 0x4000_0000;
const RESET: u64 = 0x8000_0000;

#[derive(Clone, Copy, Debug, Default)]
pub struct Action {
    pub handler: u64,
    pub flags: u64,
    pub restorer: u64,
    pub mask: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Signals {
    pub actions: BTreeMap<u32, Action>,
}

impl Signals {
    /// Handlers are gone with the old program, ignored signals stay ignored.
    pub fn for_new_program(&self) -> Self {
        Signals { actions: self.actions.iter().filter(|(_, a)| a.handler == IGNORE).map(|(&s, &a)| (s, a)).collect() }
    }

    fn get(&self, signal: u32) -> Action {
        self.actions.get(&signal).copied().unwrap_or_default()
    }
}

/// Per task: bit `n - 1` stands for signal `n`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Mask {
    pub blocked: u64,
    pub pending: u64,
    /// Alternate stack: address and size.
    pub stack: (u64, u64),
    /// Address of the pending fault, if it is one.
    pub address: Option<u64>,
}

fn bit(signal: u32) -> u64 {
    1 << (signal - 1)
}

/// A signal that is due and would do something.
pub fn pending<S: Space>(w: &World<S>, tid: Tid) -> bool {
    w.tasks.get(&tid).is_some_and(|t| t.signals.pending & !t.signals.blocked != 0)
}

pub fn handled<S: Space>(w: &World<S>, tid: Tid, signal: u32) -> bool {
    w.tasks.get(&tid).is_some_and(|t| {
        t.signals.blocked & bit(signal) == 0 && w.procs.get(&t.pid).is_some_and(|p| p.signals.get(signal).handler > IGNORE)
    })
}

pub fn raise<S: Space>(w: &mut World<S>, tid: Tid, signal: u32, address: Option<u64>) {
    if let Some(t) = w.tasks.get_mut(&tid) {
        t.signals.pending |= bit(signal);
        t.signals.address = address;
    }
}

impl<S: Space> World<S> {
    /// Send a signal to a process.
    pub(crate) fn signal(&mut self, pid: Pid, signal: u32) {
        let candidates = || self.tasks.iter().filter(|(_, t)| t.pid == pid);
        let open = candidates().find(|(_, t)| t.signals.blocked & bit(signal) == 0);
        if let Some(tid) = open.or(candidates().next()).map(|(&tid, _)| tid) {
            self.signal_task(tid, signal);
        }
    }

    pub(crate) fn signal_task(&mut self, tid: Tid, signal: u32) {
        let Some(task) = self.tasks.get(&tid) else { return };
        let Some(p) = self.procs.get(&task.pid) else { return };
        let handler = p.signals.get(signal).handler;
        if handler == IGNORE || handler == DEFAULT && HARMLESS & 1 << signal != 0 {
            return;
        }
        raise(self, tid, signal, None);
        self.events += 1;
    }
}

/// End the system call that a task waits in, so that it can take a signal.
pub fn interrupt<S: Space>(w: &mut World<S>, tid: Tid) {
    let Some(task) = w.tasks.get(&tid) else { return };
    let due = (task.signals.pending & !task.signals.blocked).trailing_zeros() + 1;
    let again = w.procs.get(&task.pid).is_some_and(|p| p.signals.get(due).flags & RESTART != 0);
    let Some(task) = w.tasks.get_mut(&tid) else { return };
    task.wait = None;
    task.futex = 0;
    if again {
        task.regs.rip -= 2; // back to the `syscall` instruction
    } else {
        task.regs.rax = -4i64 as u64; // EINTR
    }
}

/// Let a task take its pending signals.  False if it did not survive.
pub fn deliver<S: Space, H: Host<Space = S>>(w: &mut World<S>, h: &mut H, tid: Tid) -> bool {
    loop {
        let Some(task) = w.tasks.get_mut(&tid) else { return false };
        let due = task.signals.pending & (!task.signals.blocked | bit(KILL) | bit(STOP));
        if due == 0 || task.wait.is_some() {
            return true;
        }
        let signal = due.trailing_zeros() + 1;
        task.signals.pending &= !bit(signal);
        let pid = task.pid;
        let Some(p) = w.procs.get_mut(&pid) else { return false };
        let action = if signal == KILL { Action::default() } else { p.signals.get(signal) };
        match action.handler {
            IGNORE => continue,
            DEFAULT if HARMLESS & 1 << signal != 0 => continue,
            DEFAULT => {
                w.end_process(h, pid, signal.into());
                return false;
            }
            _ => {}
        }
        if action.flags & RESET != 0 {
            p.signals.actions.remove(&signal);
        }
        if enter(&mut p.mem, &mut task.regs, &mut task.signals, signal, action).is_err() {
            w.end_process(h, pid, SEGMENT.into());
            return false;
        }
    }
}

/// Floating-point registers as `xsave` lays them out: 512 bytes of `fxsave`, a
/// header, the upper halves of ymm.  Then a mark that the kernel ABI wants.
const FX: u64 = YMM + 256 + 4;
const HEADER: u64 = 512;
const YMM: u64 = HEADER + 64;
/// Description of the above in the unused end of the `fxsave` part.
const ABOUT: u64 = 464;
const MARKS: [u32; 2] = [0x4650_5853, 0x4650_5845];
/// x87, SSE, AVX
const PARTS: u64 = 7;
/// Return address, `ucontext`, `siginfo`.
const CONTEXT: u64 = 8;
const REGISTERS: u64 = CONTEXT + 40;
const OLD_MASK: u64 = CONTEXT + 40 + 256;
const INFO: u64 = OLD_MASK + 128;
const FRAME: u64 = INFO + 128;

/// The registers in the order of `struct sigcontext`.
fn slots(r: &mut Regs) -> [&mut u64; 18] {
    [
        &mut r.r8, &mut r.r9, &mut r.r10, &mut r.r11, &mut r.r12, &mut r.r13, &mut r.r14, &mut r.r15, &mut r.rdi,
        &mut r.rsi, &mut r.rbp, &mut r.rbx, &mut r.rdx, &mut r.rax, &mut r.rcx, &mut r.rsp, &mut r.rip, &mut r.rflags,
    ]
}

fn enter(mem: &mut Memory<impl Space>, regs: &mut Regs, mask: &mut Mask, signal: u32, action: Action) -> Result<(), Fault> {
    let (stack, size) = mask.stack;
    let outside = !(stack..stack.saturating_add(size)).contains(&regs.rsp);
    let top = if action.flags & ON_STACK != 0 && size > 0 && outside { stack + size } else { regs.rsp.wrapping_sub(128) };
    let fx = top.wrapping_sub(FX) & !63;
    let frame = (fx.wrapping_sub(FRAME) & !15).wrapping_sub(8);
    mem.write(fx, &regs.fx)?;
    mem.fill(fx + ABOUT, YMM - ABOUT, 0)?;
    mem.put_u32(fx + ABOUT, MARKS[0])?;
    mem.put_u32(fx + ABOUT + 4, FX as u32)?;
    mem.put_u64(fx + ABOUT + 8, PARTS)?;
    mem.put_u32(fx + ABOUT + 16, FX as u32 - 4)?;
    mem.put_u64(fx + HEADER, PARTS)?;
    mem.write(fx + YMM, &regs.ymm)?;
    mem.put_u32(fx + FX - 4, MARKS[1])?;
    mem.fill(frame, FRAME, 0)?;
    mem.put_u64(frame, action.restorer)?;
    mem.put_u64(frame + CONTEXT + 16, stack)?;
    mem.put_u64(frame + CONTEXT + 32, size)?;
    for (i, slot) in slots(regs).into_iter().enumerate() {
        mem.put_u64(frame + REGISTERS + 8 * i as u64, *slot)?;
    }
    mem.put_u64(frame + REGISTERS + 18 * 8, 0x002B_0000_0000_0033)?;
    let address = mask.address.unwrap_or(0);
    mem.put_u64(frame + REGISTERS + 22 * 8, address)?; // cr2
    mem.put_u64(frame + REGISTERS + 23 * 8, fx)?;
    mem.put_u64(frame + OLD_MASK, mask.blocked)?;
    mem.put_u32(frame + INFO, signal)?;
    mem.put_u32(frame + INFO + 8, u32::from(mask.address.is_some()))?;
    mem.put_u64(frame + INFO + 16, address)?;
    mask.address = None;
    mask.blocked |= action.mask | if action.flags & NO_DEFER == 0 { bit(signal) } else { 0 };
    regs.rsp = frame;
    regs.rip = action.handler;
    regs.rax = 0;
    regs.rflags = FLAGS;
    (regs.rdi, regs.rsi, regs.rdx) = (signal.into(), frame + INFO, frame + CONTEXT);
    Ok(())
}

/// `rt_sigreturn`: the handler's return address has been popped.
pub fn leave(mem: &mut Memory<impl Space>, regs: &mut Regs, mask: &mut Mask) -> Result<(), Fault> {
    let frame = regs.rsp.wrapping_sub(8);
    for (i, slot) in slots(regs).into_iter().enumerate() {
        *slot = mem.u64(frame + REGISTERS + 8 * i as u64)?;
    }
    regs.rflags = regs.rflags & OWN_FLAGS | FLAGS;
    let fx = mem.u64(frame + REGISTERS + 23 * 8)?;
    if fx != 0 {
        mem.read(fx, &mut regs.fx)?;
        // Loading reserved MXCSR bits would fault inside the kernel.
        regs.fx[26..28].fill(0);
        regs.ymm.fill(0);
        if mem.u32(fx + ABOUT)? == MARKS[0] {
            mem.read(fx + YMM, &mut regs.ymm)?;
        }
    }
    mask.blocked = mem.u64(frame + OLD_MASK)?;
    Ok(())
}
