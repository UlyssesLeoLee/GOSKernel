//! Linux KVM backend. Uses none of KVM's in-kernel devices, so Linux and
//! Windows exercise the same device models.

use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Once;

use kvm_bindings::{
    kvm_regs, kvm_segment, kvm_userspace_memory_region, KVM_MAX_CPUID_ENTRIES,
};
use kvm_ioctls::{Kvm, VcpuExit, VcpuFd, VmFd};

use super::*;

const KVM_INTERRUPT: libc::c_ulong = 0x4004_AE86;

pub struct KvmVcpu {
    vcpu: VcpuFd,
    /// Where KVM expects the result of the current port read.
    read_slot: Option<(*mut u8, usize)>,
    _vm: VmFd,
    _regions: Vec<Arc<Region>>,
}

struct Kicker {
    thread: libc::pthread_t,
    immediate_exit: *const AtomicU8,
}
// SAFETY: a thread id and a pointer that is only used atomically.
unsafe impl Send for Kicker {}
unsafe impl Sync for Kicker {}

impl Kicker {
    fn kick(&self) {
        // The flag covers a kick that lands just before KVM_RUN, the signal
        // one that lands during it.
        // SAFETY: the vCPU thread, and with it the kvm_run mapping, lives until
        // the process exits (see vm::start).
        unsafe {
            (*self.immediate_exit).store(1, Ordering::SeqCst);
            libc::pthread_kill(self.thread, libc::SIGUSR1);
        }
    }
}

extern "C" fn ignore_signal(_: libc::c_int) {}

fn install_signal_handler() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: a handler that does nothing. No SA_RESTART: KVM_RUN has to
        // return EINTR.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = ignore_signal as *const () as usize;
            libc::sigaction(libc::SIGUSR1, &action, std::ptr::null_mut());
        }
    });
}

fn err<T: std::fmt::Display>(what: &str) -> impl FnOnce(T) -> String + '_ {
    move |e| format!("{what}: {e}")
}

pub fn create(regions: Vec<Arc<Region>>, entry: &Entry) -> Result<(Box<dyn Vcpu>, Kick), String> {
    install_signal_handler();
    let kvm = Kvm::new().map_err(|e| {
        format!(
            "cannot open /dev/kvm: {e}\nEnable CPU virtualization in the firmware setup and \
             make sure your user may access /dev/kvm (usually the \"kvm\" group)."
        )
    })?;
    let vm = kvm.create_vm().map_err(err("KVM_CREATE_VM"))?;
    vm.set_tss_address(0xFFFB_D000).map_err(err("KVM_SET_TSS_ADDR"))?;
    for (slot, r) in regions.iter().enumerate() {
        let region = kvm_userspace_memory_region {
            slot: slot as u32,
            flags: 0,
            guest_phys_addr: r.base,
            memory_size: r.len() as u64,
            userspace_addr: r.host_ptr() as u64,
        };
        // SAFETY: the vCPU we return keeps `regions` alive.
        unsafe { vm.set_user_memory_region(region) }.map_err(err("KVM_SET_USER_MEMORY_REGION"))?;
    }
    let mut vcpu = vm.create_vcpu(0).map_err(err("KVM_CREATE_VCPU"))?;
    let cpuid = kvm.get_supported_cpuid(KVM_MAX_CPUID_ENTRIES).map_err(err("cpuid"))?;
    vcpu.set_cpuid2(&cpuid).map_err(err("KVM_SET_CPUID2"))?;

    let mut s = vcpu.get_sregs().map_err(err("KVM_GET_SREGS"))?;
    s.cr0 = CR0;
    s.cr3 = entry.cr3;
    s.cr4 = CR4;
    s.efer = EFER;
    let flat = |selector, type_, l, db| kvm_segment {
        selector,
        limit: u32::MAX,
        type_,
        present: 1,
        s: 1,
        l,
        db,
        g: 1,
        ..Default::default()
    };
    s.cs = flat(CODE_SELECTOR, 0xB, 1, 0);
    let data = flat(DATA_SELECTOR, 0x3, 0, 1);
    (s.ds, s.es, s.fs, s.gs, s.ss) = (data, data, data, data, data);
    s.tr = kvm_segment {
        selector: TASK_SELECTOR,
        limit: 0x67,
        type_: 0xB,
        present: 1,
        ..Default::default()
    };
    vcpu.set_sregs(&s).map_err(err("KVM_SET_SREGS"))?;
    vcpu.set_regs(&kvm_regs {
        rip: entry.rip,
        rsp: entry.rsp,
        rdi: entry.rdi,
        rflags: RFLAGS,
        ..Default::default()
    })
    .map_err(err("KVM_SET_REGS"))?;

    let kicker = Kicker {
        // SAFETY: always valid for the calling thread.
        thread: unsafe { libc::pthread_self() },
        immediate_exit: (&raw const vcpu.get_kvm_run().immediate_exit).cast(),
    };
    let kick: Kick = Arc::new(move || kicker.kick());
    Ok((Box::new(KvmVcpu { vcpu, read_slot: None, _vm: vm, _regions: regions }), kick))
}

impl KvmVcpu {
    fn fatal(&self, what: String) -> Exit {
        let rip = self.vcpu.get_regs().map(|r| r.rip).unwrap_or(0);
        Exit::Fatal(format!("{what} (rip {rip:#x})"))
    }
}

impl Vcpu for KvmVcpu {
    fn run(&mut self) -> Result<Exit, String> {
        self.read_slot = None;
        let exit = match self.vcpu.run() {
            Ok(VcpuExit::IoIn(port, data)) => {
                self.read_slot = Some((data.as_mut_ptr(), data.len()));
                match data.len() {
                    size @ (1 | 2 | 4) => Ok(Exit::IoRead { port, size: size as u8 }),
                    _ => Err(format!("string I/O on port {port:#x} is not supported")),
                }
            }
            Ok(VcpuExit::IoOut(port, data)) => {
                let mut val = [0; 4];
                match data.len() {
                    size @ (1 | 2 | 4) => {
                        val[..size].copy_from_slice(data);
                        let val = u32::from_le_bytes(val);
                        Ok(Exit::IoWrite { port, size: size as u8, val })
                    }
                    _ => Err(format!("string I/O on port {port:#x} is not supported")),
                }
            }
            Ok(VcpuExit::Hlt) => Ok(Exit::Halt),
            Ok(VcpuExit::IrqWindowOpen) => {
                self.vcpu.get_kvm_run().request_interrupt_window = 0;
                Ok(Exit::Resume)
            }
            Ok(VcpuExit::MmioRead(addr, _) | VcpuExit::MmioWrite(addr, _)) => {
                Err(format!("access to unmapped physical address {addr:#x}"))
            }
            Ok(VcpuExit::Shutdown) => Err("triple fault".into()),
            Ok(other) => Err(format!("unexpected KVM exit {other:?}")),
            Err(e) if e.errno() == libc::EINTR || e.errno() == libc::EAGAIN => {
                self.vcpu.set_kvm_immediate_exit(0);
                Ok(Exit::Resume)
            }
            Err(e) => return Err(format!("KVM_RUN: {e}")),
        };
        Ok(exit.unwrap_or_else(|what| self.fatal(what)))
    }

    fn complete_read(&mut self, val: u32) -> Result<(), String> {
        let (ptr, len) = self.read_slot.take().expect("no read in progress");
        // SAFETY: points into the kvm_run mapping owned by `self.vcpu`; `len`
        // was checked to be at most 4. KVM consumes it on the next run.
        unsafe { ptr.copy_from_nonoverlapping(val.to_le_bytes().as_ptr(), len) };
        Ok(())
    }

    fn can_inject(&mut self) -> bool {
        let run = self.vcpu.get_kvm_run();
        run.ready_for_interrupt_injection != 0 && run.if_flag != 0
    }

    fn interrupts_enabled(&mut self) -> bool {
        self.vcpu.get_kvm_run().if_flag != 0
    }

    fn inject(&mut self, vector: u8) -> Result<(), String> {
        let irq = vector as u32; // struct kvm_interrupt { __u32 irq; }
        // SAFETY: valid vCPU fd and argument.
        match unsafe { libc::ioctl(self.vcpu.as_raw_fd(), KVM_INTERRUPT, &irq) } {
            0 => Ok(()),
            _ => Err(format!("KVM_INTERRUPT: {}", std::io::Error::last_os_error())),
        }
    }

    fn request_window(&mut self) -> Result<(), String> {
        self.vcpu.get_kvm_run().request_interrupt_window = 1;
        Ok(())
    }
}
