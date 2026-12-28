//! Windows Hypervisor Platform backend.
//!
//! WinHvPlatform.dll only exists once the optional Windows feature is on, so
//! it is loaded at run time: linking it would make gos-vm fail to start with an
//! unhelpful missing-DLL dialog.

use std::ffi::c_void;
use std::sync::Arc;

use windows_sys::core::{w, HRESULT};
use windows_sys::Win32::System::Hypervisor::*;
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

use super::*;

const NOT_ENABLED: &str = "Windows Hypervisor Platform is not available.\n\
    Enable it once, then restart Windows. In an administrator PowerShell:\n\n    \
    Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform -All\n\n\
    CPU virtualization (Intel VT-x or AMD-V) must also be enabled in the firmware setup.";

type Handle = WHV_PARTITION_HANDLE;

// Bits of WHV_X64_VP_EXECUTION_STATE.
const INTERRUPTION_PENDING: u16 = 1 << 6;
const INTERRUPT_SHADOW: u16 = 1 << 12;

macro_rules! api {
    ($($field:ident = $name:ident($($arg:ty),*);)*) => {
        #[derive(Clone, Copy)]
        struct Api { $($field: unsafe extern "system" fn($($arg),*) -> HRESULT,)* }

        impl Api {
            #[allow(clippy::missing_transmute_annotations)] // types come from the fields
            fn load() -> Result<Self, String> {
                // SAFETY: constant, NUL-terminated names; system directory only.
                unsafe {
                    let dll = LoadLibraryExW(
                        w!("WinHvPlatform.dll"),
                        std::ptr::null_mut(),
                        LOAD_LIBRARY_SEARCH_SYSTEM32,
                    );
                    if dll.is_null() {
                        return Err(NOT_ENABLED.into());
                    }
                    Ok(Api { $($field: std::mem::transmute(
                        GetProcAddress(dll, concat!(stringify!($name), "\0").as_ptr()).ok_or(concat!(
                            "this Windows version lacks ", stringify!($name)))?
                    ),)* })
                }
            }
        }
    };
}

api! {
    get_capability = WHvGetCapability(WHV_CAPABILITY_CODE, *mut c_void, u32, *mut u32);
    create_partition = WHvCreatePartition(*mut Handle);
    set_property = WHvSetPartitionProperty(Handle, WHV_PARTITION_PROPERTY_CODE, *const c_void, u32);
    setup_partition = WHvSetupPartition(Handle);
    delete_partition = WHvDeletePartition(Handle);
    map_gpa = WHvMapGpaRange(Handle, *const c_void, u64, u64, WHV_MAP_GPA_RANGE_FLAGS);
    create_vcpu = WHvCreateVirtualProcessor(Handle, u32, u32);
    run_vcpu = WHvRunVirtualProcessor(Handle, u32, *mut c_void, u32);
    cancel_run = WHvCancelRunVirtualProcessor(Handle, u32, u32);
    set_registers = WHvSetVirtualProcessorRegisters(
        Handle, u32, *const WHV_REGISTER_NAME, u32, *const WHV_REGISTER_VALUE);
}

fn check(what: &str, hr: HRESULT) -> Result<(), String> {
    if hr >= 0 {
        Ok(())
    } else {
        Err(format!("{what} failed (HRESULT {:#010x})", hr as u32))
    }
}

struct Partition {
    api: Api,
    handle: Handle,
    /// Must outlive the partition that maps it.
    _regions: Vec<Arc<Region>>,
}

impl Drop for Partition {
    fn drop(&mut self) {
        // SAFETY: the handle is valid, and the last user is gone. Deleting the
        // partition also deletes its virtual processor.
        unsafe { (self.api.delete_partition)(self.handle) };
    }
}

pub struct WhpxVcpu {
    partition: Arc<Partition>,
    exit: WHV_RUN_VP_EXIT_CONTEXT,
}

pub fn create(regions: Vec<Arc<Region>>, entry: &Entry) -> Result<(Box<dyn Vcpu>, Kick), String> {
    let api = Api::load()?;
    // SAFETY: every call below passes valid pointers with matching sizes.
    unsafe {
        let mut present = 0i32;
        let hr = (api.get_capability)(
            WHvCapabilityCodeHypervisorPresent,
            (&raw mut present).cast(),
            size_of::<i32>() as u32,
            std::ptr::null_mut(),
        );
        if hr < 0 || present == 0 {
            return Err(NOT_ENABLED.into());
        }

        let mut handle = 0;
        check("WHvCreatePartition", (api.create_partition)(&mut handle))?;
        let partition = Arc::new(Partition { api, handle, _regions: regions.clone() });

        let mut property: WHV_PARTITION_PROPERTY = std::mem::zeroed();
        property.ProcessorCount = 1;
        check(
            "WHvSetPartitionProperty",
            (api.set_property)(
                handle,
                WHvPartitionPropertyCodeProcessorCount,
                (&raw const property).cast(),
                size_of::<WHV_PARTITION_PROPERTY>() as u32,
            ),
        )?;
        check("WHvSetupPartition", (api.setup_partition)(handle))?;
        let rwx = WHvMapGpaRangeFlagRead | WHvMapGpaRangeFlagWrite | WHvMapGpaRangeFlagExecute;
        for r in &regions {
            let hr = (api.map_gpa)(handle, r.host_ptr().cast(), r.base, r.len() as u64, rwx);
            check("WHvMapGpaRange", hr)?;
        }
        check("WHvCreateVirtualProcessor", (api.create_vcpu)(handle, 0, 0))?;

        let vcpu = WhpxVcpu { partition: partition.clone(), exit: std::mem::zeroed() };
        vcpu.set(&initial_registers(entry))?;
        let kick: Kick = Arc::new(move || {
            // If the vCPU is not running, its next run returns immediately, so
            // a kick is never lost.
            (partition.api.cancel_run)(partition.handle, 0, 0);
        });
        Ok((Box::new(vcpu), kick))
    }
}

fn reg64(v: u64) -> WHV_REGISTER_VALUE {
    WHV_REGISTER_VALUE { Reg64: v }
}

fn segment(selector: u16, limit: u32, attributes: u16) -> WHV_REGISTER_VALUE {
    WHV_REGISTER_VALUE {
        Segment: WHV_X64_SEGMENT_REGISTER {
            Base: 0,
            Limit: limit,
            Selector: selector,
            Anonymous: WHV_X64_SEGMENT_REGISTER_0 { Attributes: attributes },
        },
    }
}

fn initial_registers(e: &Entry) -> Vec<(WHV_REGISTER_NAME, WHV_REGISTER_VALUE)> {
    // Attribute bits: type 0-3, S 4, DPL 5-6, P 7, L 13, D/B 14, G 15.
    let data = segment(DATA_SELECTOR, u32::MAX, 0xC093);
    vec![
        (WHvX64RegisterRip, reg64(e.rip)),
        (WHvX64RegisterRsp, reg64(e.rsp)),
        (WHvX64RegisterRdi, reg64(e.rdi)),
        (WHvX64RegisterRflags, reg64(RFLAGS)),
        (WHvX64RegisterCr0, reg64(CR0)),
        (WHvX64RegisterCr3, reg64(e.cr3)),
        (WHvX64RegisterCr4, reg64(CR4)),
        (WHvX64RegisterEfer, reg64(EFER)),
        (WHvX64RegisterCs, segment(CODE_SELECTOR, u32::MAX, 0xA09B)),
        (WHvX64RegisterSs, data),
        (WHvX64RegisterDs, data),
        (WHvX64RegisterEs, data),
        (WHvX64RegisterFs, data),
        (WHvX64RegisterGs, data),
        (WHvX64RegisterTr, segment(TASK_SELECTOR, 0x67, 0x008B)),
    ]
}

impl WhpxVcpu {
    fn set(&self, regs: &[(WHV_REGISTER_NAME, WHV_REGISTER_VALUE)]) -> Result<(), String> {
        let (names, values): (Vec<_>, Vec<_>) = regs.iter().copied().unzip();
        // SAFETY: both arrays hold `names.len()` elements.
        let hr = unsafe {
            (self.partition.api.set_registers)(
                self.partition.handle,
                0,
                names.as_ptr(),
                names.len() as u32,
                values.as_ptr(),
            )
        };
        check("WHvSetVirtualProcessorRegisters", hr)
    }

    /// RIP of the instruction after the one that caused this exit.
    fn next_rip(&self) -> u64 {
        // Low four bits of the bitfield are the instruction length.
        self.exit.VpContext.Rip + (self.exit.VpContext._bitfield & 0xF) as u64
    }
}

impl Vcpu for WhpxVcpu {
    #[allow(non_upper_case_globals)]
    fn run(&mut self) -> Result<Exit, String> {
        // SAFETY: the buffer is the size we claim. Each union field is read
        // only for the exit reason that defines it.
        unsafe {
            let hr = (self.partition.api.run_vcpu)(
                self.partition.handle,
                0,
                (&raw mut self.exit).cast(),
                size_of::<WHV_RUN_VP_EXIT_CONTEXT>() as u32,
            );
            check("WHvRunVirtualProcessor", hr)?;
            let rip = self.exit.VpContext.Rip;
            Ok(match self.exit.ExitReason {
                WHvRunVpExitReasonX64IoPortAccess => {
                    let io = self.exit.Anonymous.IoPortAccess;
                    let info = io.AccessInfo.AsUINT32;
                    let (port, size) = (io.PortNumber, (info >> 1 & 7) as u8);
                    if info & 0x10 != 0 {
                        return Ok(Exit::Fatal(format!(
                            "string I/O on port {port:#x} is not supported (rip {rip:#x})"
                        )));
                    }
                    if info & 1 == 0 {
                        Exit::IoRead { port, size }
                    } else {
                        self.set(&[(WHvX64RegisterRip, reg64(self.next_rip()))])?;
                        let mask = u32::MAX >> (32 - 8 * size as u32);
                        Exit::IoWrite { port, size, val: io.Rax as u32 & mask }
                    }
                }
                WHvRunVpExitReasonX64Halt => {
                    // After `sti; hlt` the STI shadow can still be reported,
                    // though HLT, the instruction it covered, is done. Left
                    // set, it would hold back the wake-up interrupt.
                    if self.exit.VpContext.ExecutionState.AsUINT16 & INTERRUPT_SHADOW != 0 {
                        self.set(&[(WHvRegisterInterruptState, reg64(0))])?;
                        self.exit.VpContext.ExecutionState.AsUINT16 &= !INTERRUPT_SHADOW;
                    }
                    Exit::Halt
                }
                WHvRunVpExitReasonX64InterruptWindow | WHvRunVpExitReasonCanceled => Exit::Resume,
                WHvRunVpExitReasonMemoryAccess => Exit::Fatal(format!(
                    "access to unmapped physical address {:#x} (rip {rip:#x})",
                    self.exit.Anonymous.MemoryAccess.Gpa
                )),
                WHvRunVpExitReasonUnrecoverableException => {
                    Exit::Fatal(format!("triple fault (rip {rip:#x})"))
                }
                other => Exit::Fatal(format!("unexpected WHPX exit {other:#x} (rip {rip:#x})")),
            })
        }
    }

    fn complete_read(&mut self, val: u32) -> Result<(), String> {
        // SAFETY: only called after an IoRead exit.
        let io = unsafe { self.exit.Anonymous.IoPortAccess };
        // SAFETY: plain integer view of the bitfield.
        let size = unsafe { io.AccessInfo.AsUINT32 } >> 1 & 7;
        // 32-bit results zero-extend; narrower ones keep the upper bits.
        let rax = match size {
            1 => io.Rax & !0xFF | val as u64,
            2 => io.Rax & !0xFFFF | val as u64,
            _ => val as u64,
        };
        self.set(&[
            (WHvX64RegisterRax, reg64(rax)),
            (WHvX64RegisterRip, reg64(self.next_rip())),
        ])
    }

    fn can_inject(&mut self) -> bool {
        // SAFETY: plain integer view of the bitfield.
        let state = unsafe { self.exit.VpContext.ExecutionState.AsUINT16 };
        self.interrupts_enabled() && state & (INTERRUPTION_PENDING | INTERRUPT_SHADOW) == 0
    }

    fn interrupts_enabled(&mut self) -> bool {
        self.exit.VpContext.Rflags & (1 << 9) != 0
    }

    fn inject(&mut self, vector: u8) -> Result<(), String> {
        // Pending | type 0 (external interrupt) | vector in bits 16-31.
        self.set(&[(WHvRegisterPendingInterruption, reg64(1 | (vector as u64) << 16))])
    }

    fn request_window(&mut self) -> Result<(), String> {
        // Bit 1 = notify when a normal interrupt is deliverable. One-shot.
        self.set(&[(WHvX64RegisterDeliverabilityNotifications, reg64(1 << 1))])
    }
}
