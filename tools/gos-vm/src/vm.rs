//! Ties guest memory, devices and the hypervisor together.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use crate::hv::{self, Exit, Kick, Vcpu};
use crate::machine::{self, Machine};
use crate::memory::Region;
use crate::video::{Mode, VRAM_BASE, VRAM_SIZE};

/// Why the guest no longer runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    PowerOff,
    Reboot,
    Failed(String),
}

impl From<String> for End {
    fn from(reason: String) -> Self {
        End::Failed(reason)
    }
}

/// Shared handle to a running machine.
pub struct Vm {
    machine: Mutex<Machine>,
    wake: Condvar,
    kick: OnceLock<Kick>,
    vram: Arc<Region>,
}

/// Boot `kernel` on its own thread. `on_stop` runs there once, with the reason
/// the guest ended.
pub fn start(
    kernel: &[u8],
    memory: usize,
    mut machine: Machine,
    on_stop: impl FnOnce(End) + Send + 'static,
) -> Result<Arc<Vm>, String> {
    let ram = Arc::new(Region::new(0, memory));
    let vram = Arc::new(Region::new(VRAM_BASE, VRAM_SIZE));
    let entry = crate::loader::load(kernel, &ram)?;
    machine.connect(ram.clone());
    let vm = Arc::new(Vm {
        machine: Mutex::new(machine),
        wake: Condvar::new(),
        kick: OnceLock::new(),
        vram: vram.clone(),
    });

    let (ready, started) = std::sync::mpsc::channel();
    let guest = vm.clone();
    std::thread::spawn(move || {
        let (mut vcpu, kick) = match hv::create(vec![ram, vram], &entry) {
            Ok(v) => v,
            Err(e) => return drop(ready.send(Err(e))),
        };
        let _ = guest.kick.set(kick);
        let _ = ready.send(Ok(()));
        let Err(reason) = guest.run(&mut *vcpu);
        on_stop(reason);
        // Other threads may still kick this vCPU; keep it, and this thread,
        // valid until the process exits.
        loop {
            std::thread::park();
        }
    });
    started.recv().map_err(|_| "vCPU thread died during setup")??;

    let ticker = vm.clone();
    std::thread::spawn(move || loop {
        let period = ticker.lock().timer_period();
        std::thread::sleep(period);
        ticker.notify();
    });
    Ok(vm)
}

impl Vm {
    fn lock(&self) -> MutexGuard<'_, Machine> {
        self.machine.lock().unwrap()
    }

    /// Make the vCPU re-check for interrupts, whether running or halted.
    fn notify(&self) {
        // Holding the lock orders this against the check-then-wait below.
        drop(self.lock());
        self.wake.notify_all();
        if let Some(kick) = self.kick.get() {
            kick();
        }
    }

    /// Deliver user input.
    pub fn input(&self, f: impl FnOnce(&mut Machine)) {
        f(&mut self.lock());
        self.notify();
    }

    pub fn mode(&self) -> Option<Mode> {
        self.lock().mode()
    }

    /// Copy the visible screen into `out` as 0x00RRGGBB pixels.
    pub fn screen(&self, out: &mut Vec<u32>) -> Option<Mode> {
        let mode = self.mode()?;
        out.resize(mode.width * mode.height, 0);
        for (y, row) in out.chunks_exact_mut(mode.width).enumerate() {
            // SAFETY: u32 has no padding or invalid values, so its storage can
            // be filled as bytes. Guest and host are both little-endian.
            let bytes = unsafe {
                std::slice::from_raw_parts_mut(row.as_mut_ptr().cast::<u8>(), row.len() * 4)
            };
            self.vram.read(VRAM_BASE + (y * mode.stride * 4) as u64, bytes);
        }
        Some(mode)
    }

    fn run(&self, vcpu: &mut dyn Vcpu) -> Result<std::convert::Infallible, End> {
        loop {
            {
                let mut m = self.lock();
                if m.interrupt_pending(Instant::now()) {
                    if vcpu.can_inject() {
                        if let Some(vector) = m.acknowledge() {
                            vcpu.inject(vector)?;
                        }
                    } else {
                        vcpu.request_window()?;
                    }
                }
            }
            match vcpu.run()? {
                Exit::IoRead { port, size } => {
                    let val = self.lock().io_read(port, size);
                    vcpu.complete_read(val)?;
                }
                Exit::IoWrite { port, size, val } => {
                    let mut m = self.lock();
                    m.io_write(port, size, val);
                    match m.exit() {
                        Some(machine::Exit::PowerOff) => return Err(End::PowerOff),
                        Some(machine::Exit::Reboot) => return Err(End::Reboot),
                        None => {}
                    }
                }
                Exit::Halt if !vcpu.interrupts_enabled() => {
                    // Nothing can ever wake it: this is how the kernel stops
                    // after a panic.
                    return Err(End::Failed("guest halted with interrupts disabled".into()));
                }
                Exit::Halt => {
                    let mut m = self.lock();
                    while !m.interrupt_pending(Instant::now()) {
                        m = self.wake.wait(m).unwrap();
                    }
                }
                Exit::Resume => {}
                Exit::Fatal(reason) => return Err(End::Failed(reason)),
            }
        }
    }
}
