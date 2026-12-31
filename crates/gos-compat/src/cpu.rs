//! Registers of a program, and why it stopped running.

/// The kernel's assembly knows this layout.
#[derive(Clone)]
#[repr(C, align(16))]
pub struct Regs {
    pub rax: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rbx: u64,
    pub rsp: u64,
    pub rbp: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rip: u64,
    pub rflags: u64,
    pub fs: u64,
    pub gs: u64,
    /// As stored by `fxsave64`.
    pub fx: [u8; 512],
    /// Upper halves of the ymm registers.
    pub ymm: [u8; 256],
}

/// Interrupts on, reserved bit set.
pub const FLAGS: u64 = 0x202;
/// Flags that a program may choose itself.
pub const OWN_FLAGS: u64 = 0x240CD5;

impl Regs {
    pub fn new(rip: u64, rsp: u64) -> Self {
        let mut fx = [0; 512];
        fx[..2].copy_from_slice(&0x037Fu16.to_le_bytes());
        fx[24..28].copy_from_slice(&0x1F80u32.to_le_bytes());
        Regs {
            rax: 0, rcx: 0, rdx: 0, rbx: 0, rsp, rbp: 0, rsi: 0, rdi: 0, r8: 0, r9: 0, r10: 0, r11: 0, r12: 0, r13: 0,
            r14: 0, r15: 0, rip, rflags: FLAGS, fs: 0, gs: 0, fx,
            ymm: [0; 256],
        }
    }

    /// Low half of an xmm register.
    pub fn xmm(&self, i: usize) -> u64 {
        let at = 160 + 16 * i;
        u64::from_le_bytes([0, 1, 2, 3, 4, 5, 6, 7].map(|k| self.fx[at + k]))
    }

    pub fn set_xmm(&mut self, i: usize, v: u64) {
        let at = 160 + 16 * i;
        self.fx[at..at + 8].copy_from_slice(&v.to_le_bytes());
        self.fx[at + 8..at + 16].fill(0);
        self.ymm[16 * i..16 * i + 16].fill(0);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trap {
    Syscall,
    /// The time slice ended or a device wants attention.
    Interrupt,
    Fault { vector: u8, error: u64, address: u64 },
}
