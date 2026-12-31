#![no_std]
#![no_main]

extern crate alloc;

mod builtin_bundle;
mod clock;
mod compat_probe;
mod cow_probe;
mod fbtest;
mod loader_probe;
mod real_cow_fault_probe;
mod real_process_probe;
mod ring3;
mod ring3_indirect_probe;
mod ring3_multidomain_probe;
mod ring3_probe;

use bootloader_api::{entry_point, BootInfo};
use bootloader_api::config::{BootloaderConfig, Mapping};
use core::fmt::{self, Write};
use gos_log::{LogLevel, log};

// ADR-018: bootloader 0.9's `map_physical_memory` Cargo feature always
// mapped all physical memory; bootloader_api 0.11 defaults to NOT
// mapping it (`Mappings::physical_memory: Option<Mapping> = None`) and
// requires opting in via config -- k_fb's Bochs-VBE and DMA address
// translation (gos_hal::phys) both need the offset this provides.
const BOOTLOADER_CONFIG: BootloaderConfig = {
    let mut config = BootloaderConfig::new_default();
    config.mappings.physical_memory = Some(Mapping::Dynamic);
    // Default is 80 KiB with a guard page (bootloader_api docs). GOS's
    // boot call depth (supervisor bootstrap, builtin graph construction)
    // page-faults into that guard page under the default -- bootloader
    // 0.9 had no such guard, so this was never visible as a fault
    // before, presumably silently corrupting adjacent memory instead.
    // 1 MiB is a generous first cut, not a measured minimum -- revisit
    // if boot time/image size ever matters.
    config.kernel_stack_size = 16 * 1024 * 1024;
    config
};

// A crate that depends on gos-runtime without `default-features = false` would
// silently pull the graph metrics back in.
const _: () = assert!(gos_runtime::HAS_ANALYTICS == cfg!(feature = "analytics"));

entry_point!(kernel_main, config = &BOOTLOADER_CONFIG);

/// `extern "C"` serial write backend for gos-log — writes the message
/// bytes directly to COM1 followed by a newline.
unsafe extern "C" fn log_serial_write(
    _level: u8,
    _source: *const u8,
    msg: *const u8,
    len: u32,
) {
    let mut port = x86_64::instructions::port::Port::<u8>::new(0x3F8);
    let msg_bytes = unsafe { core::slice::from_raw_parts(msg, len as usize) };
    for &b in msg_bytes {
        unsafe { port.write(b); }
    }
    unsafe { port.write(b'\n'); }
}

fn kernel_main(boot_info: &'static mut BootInfo) -> ! {
    // Install gos-log serial backend so log!() calls populate both the
    // COM1 serial stream and the in-kernel ring buffer (for the shell's
    // `log` command).
    gos_log::install_serial_backend(gos_log::SerialBackend {
        write: log_serial_write,
    });
    gos_log::set_min_level(gos_log::LogLevel::Info);

    log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0", "kernel_main entered");

    unsafe {
        use x86_64::registers::control::{Cr0, Cr0Flags, Cr4, Cr4Flags};

        let mut cr0 = Cr0::read();
        cr0.remove(Cr0Flags::EMULATE_COPROCESSOR);
        cr0.insert(Cr0Flags::MONITOR_COPROCESSOR);
        Cr0::write(cr0);

        let mut cr4 = Cr4::read();
        cr4.insert(Cr4Flags::OSFXSR | Cr4Flags::OSXMMEXCPT_ENABLE);
        Cr4::write(cr4);
    }
    log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0", "cpu features enabled (FPU/SSE)");

    // Minimal bootstrap only owns compatibility addressing and metadata schemas.
    gos_hal::vaddr::init();
    gos_hal::meta::init();
    // ADR-018: bootloader_api 0.11 only maps physical memory when asked
    // (BOOTLOADER_CONFIG above sets Mapping::Dynamic) -- the offset
    // itself is carried as Optional<u64>, unwrapped once here.
    let phys_offset = boot_info
        .physical_memory_offset
        .into_option()
        .expect("bootloader did not map physical memory (check BOOTLOADER_CONFIG)");
    // Store the physical memory offset for DMA address translation in k-net and other drivers.
    gos_hal::phys::set_phys_offset(phys_offset);
    log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0", "vaddr/meta/phys initialized");

    // Bring up the framebuffer. Three tiers, in priority order: (1)
    // k_fb self-drives Bochs VBE/DispI via port I/O when present --
    // independent of what the bootloader set up, see crates/k-fb's own
    // doc comment -- gives the sharpest QEMU dev-loop result; (2) ADR-
    // 013/018 GOP, the UEFI-firmware-provided linear framebuffer real
    // hardware (no Bochs DispI) actually needs, sourced from
    // BootInfo.framebuffer; (3) legacy VGA mode 13h. Clearing to
    // Background immediately gives any observer a "kernel is alive"
    // signal instead of a blank/garbage screen.
    let gop_fb = boot_info.framebuffer.as_mut().and_then(|fb| {
        let info = fb.info();
        Some(k_fb::GopFramebuffer {
            // Already the resolved kernel virtual address -- bootloader_api
            // maps the GOP framebuffer via its own independent Mapping
            // (Mappings::framebuffer), not through phys_offset, so this
            // is used as-is, not added to phys_offset (see GopFramebuffer's
            // own doc comment in crates/k-fb).
            virt_addr: fb.buffer_mut().as_mut_ptr() as u64,
            width: info.width,
            height: info.height,
            stride: info.stride,
            bytes_per_pixel: info.bytes_per_pixel,
            bgr: matches!(info.pixel_format, bootloader_api::info::PixelFormat::Bgr),
        })
    });
    unsafe {
        k_fb::init(phys_offset, gop_fb);
    }
    k_fb::clear(k_fb::Color::Background);
    // Header bar serves as the boot-progress indicator: dim teal
    // throughout init, becomes solid at "entering steady-state".
    k_fb::fill_rect(0, 0, k_fb::WIDTH, 18, k_fb::Color::HeaderBar);
    if k_fb::is_hd() {
        raw_serial_println(format_args!(
            "boot: framebuffer up ({} LFB {}x{} @ 32bpp, phys=0x{:x}, logical 320x200 @ {}x upscale)",
            if k_fb::is_gop() { "GOP" } else { "Bochs VBE" },
            k_fb::native_width(),
            k_fb::native_height(),
            k_fb::lfb_physical_address(),
            k_fb::scale(),
        ));
    } else {
        raw_serial_println(format_args!("boot: framebuffer up (mode 13h fallback, 320x200)"));
    }

    raw_serial_println(format_args!("boot: staging supervisor domains"));
    gos_supervisor::bootstrap(boot_info as *const _ as u64);
    for descriptor in builtin_bundle::builtin_supervisor_modules() {
        gos_supervisor::install_module(*descriptor)
            .expect("supervisor failed to install module descriptor");
    }
    log!(LogLevel::Info, *b"SUPERVISOR\0\0\0\0\0\0", "module descriptors registered");

    let report = builtin_bundle::boot_builtin_graph(boot_info as *const _ as u64)
        .expect("builtin graph boot failed");
    log!(LogLevel::Info, *b"RUNTIME\0\0\0\0\0\0\0\0\0", "builtin graph booted: plugins={} loaded={} stable={}",
        report.discovered_plugins, report.loaded_plugins, report.stable_after_load);

    let supervisor_report = gos_supervisor::realize_boot_modules()
        .expect("supervisor failed to realize isolated domains");
    log!(LogLevel::Info, *b"SUPERVISOR\0\0\0\0\0\0", "boot realized: modules={} running={} domains={} caps={} failed={}",
        supervisor_report.discovered_modules, supervisor_report.running_modules,
        supervisor_report.isolated_domains, supervisor_report.published_capabilities,
        supervisor_report.failed_modules);

    let snapshot = gos_runtime::snapshot();
    log!(LogLevel::Info, *b"RUNTIME\0\0\0\0\0\0\0\0\0", "graph ready: nodes={} edges={} ready={} signals={}",
        snapshot.node_count, snapshot.edge_count, snapshot.ready_queue_len, snapshot.signal_queue_len);

    // Phase G.1: synchronously initialize kernel-tier drivers (GDT,
    // IDT, PIC) before interrupts come up.  Builtin modules' on_init
    // never ran via runtime pump because their ModuleEntry was None;
    // hardware setup must happen on the direct path here.
    builtin_bundle::init_kernel_tier_drivers();
    log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0", "kernel-tier drivers ready (GDT/IDT/PIC)");

    // Phase E.2: program the syscall MSRs once the GDT is live.
    unsafe { ring3::init(); }
    log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0", "ring3 syscall surface armed (STAR/LSTAR)");

    // ADR-019 §五-5: hand gos-supervisor a pointer to the kernel's proven
    // ring3-entry mechanism instead of it ever needing its own copy of
    // the asm -- see gos_supervisor::register_ring3_entry's own doc
    // comment for why (a prior duplicated-asm attempt hung, root cause
    // never pinned down; this sidesteps that failure mode entirely).
    {
        let selectors = &k_gdt::gdt_state().selectors;
        gos_supervisor::register_ring3_entry(
            ring3_probe::enter_ring3,
            selectors.user_code_selector.0 as u64,
            selectors.user_data_selector.0 as u64,
        );
    }
    log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0", "ring3 entry mechanism registered with gos-supervisor");

    // Boot-time self-test (ADR-019 §五-3): actually drop to CPL3 and
    // issue a real `syscall`, proving the trampoline programmed above
    // catches it -- the MSRs being programmed doesn't by itself prove
    // `syscall_entry`/`rust_syscall_handler` are reachable or correct;
    // nothing had ever executed `syscall` from ring3 before this.
    let ring3_ok = unsafe { ring3_probe::run() };
    log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0",
        "ring3 syscall trampoline probe: {}", if ring3_ok { "PASS" } else { "FAIL" });

    // Boot-time self-test (ADR-019 §五-4): a module loaded through the
    // real gos_loader pipeline + k_vmm::map_module_segments -- not
    // hand-poked shellcode -- actually executes in ring3 inside a fresh
    // isolated domain's own page table, not the kernel's.
    match unsafe { loader_probe::run() } {
        Ok(fired) => log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0",
            "isolated-domain loader probe: {}", if fired { "PASS" } else { "FAIL (no syscall)" }),
        Err(reason) => log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0",
            "isolated-domain loader probe: FAIL ({})", reason),
    }

    // Boot-time self-test (ADR-019 §二, fork-a): k_vmm's x86 hardware
    // copy-on-write mechanism -- two isolated domains sharing one
    // physical frame read-only, a write from either side resolved into
    // isolation without corrupting the other's view. Not yet wired into
    // a real #PF path (see cow_probe's own module doc comment); this
    // proves the page-table mechanics in isolation first.
    match unsafe { cow_probe::run() } {
        Ok(true) => log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0",
            "fork-a copy-on-write probe: PASS"),
        Ok(false) => log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0",
            "fork-a copy-on-write probe: FAIL (wrong content)"),
        Err(reason) => log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0",
            "fork-a copy-on-write probe: FAIL ({})", reason),
    }

    // Boot-time self-test (ADR-019 §五 Phase 1 step G): the same CoW
    // mechanism cow_probe just proved in isolation, this time resolved
    // through a REAL hardware #PF hitting k-idt's live trap gate instead
    // of a direct resolve_cow_write_fault call -- the actual wiring a
    // forked process's first write to inherited memory will go through.
    match unsafe { real_cow_fault_probe::run() } {
        Ok(true) => log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0",
            "fork-a real #PF copy-on-write probe: PASS"),
        Ok(false) => log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0",
            "fork-a real #PF copy-on-write probe: FAIL (parent view corrupted)"),
        Err(reason) => log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0",
            "fork-a real #PF copy-on-write probe: FAIL ({})", reason),
    }

    // Diagnostic follow-up (ADR-019 §五-5's reverted attempt): isolate
    // whether "not the first domain created this boot" alone breaks the
    // unmodified ring3 trampoline, separate from that attempt's *other*
    // change (a duplicated asm copy in a different crate). This is
    // domain #4 by this point (loader_probe's + cow_probe's two).
    match unsafe { ring3_multidomain_probe::run() } {
        Ok(fired) => log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0",
            "ring3 multi-domain probe: {}", if fired { "PASS" } else { "FAIL (no syscall)" }),
        Err(reason) => log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0",
            "ring3 multi-domain probe: FAIL ({})", reason),
    }

    // Boot-time self-test (ADR-019 §五-5): the production entry
    // mechanism -- gos_supervisor::ring3_enter_domain calling through
    // the registered function pointer, real ModuleReturn syscall
    // completing the round trip -- not the boot probes' own sentinel.
    match unsafe { ring3_indirect_probe::run() } {
        Ok(fired) => log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0",
            "ring3 indirect-entry (ModuleReturn) probe: {}", if fired { "PASS" } else { "FAIL (no syscall)" }),
        Err(reason) => log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0",
            "ring3 indirect-entry (ModuleReturn) probe: FAIL ({})", reason),
    }

    // Boot-time self-test (ADR-019 §五 Phase 1 verification): the whole
    // point of this phase -- a synthetic module installed through the
    // *real*, public install_loaded_module + bring_up_module lifecycle
    // (Privilege::User gate, map_module's Loaded branch, registered
    // ring3 dispatch, all reached the way a real caller would reach
    // them) actually ends up Running, not just that the pieces work in
    // isolation.
    match unsafe { real_process_probe::run() } {
        Ok(true) => log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0",
            "real process install-and-run probe: PASS"),
        Ok(false) => log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0",
            "real process install-and-run probe: FAIL (not Running)"),
        Err(reason) => log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0",
            "real process install-and-run probe: FAIL ({})", reason),
    }

    // ADR-022: a Linux and a Windows program, each in an address space of its
    // own, say hello through the system calls they know.
    log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0",
        "compat probe: {}", compat_probe::run().map_or_else(|why| why, |()| "PASS"));

    // Boot-time sanity check (ADR-019 §五-1): every bracketed native
    // dispatch should have produced a real Cr3::write_raw -- if these two
    // counts ever diverge, the CR3 trampoline is silently short-circuiting
    // again (e.g. a future domain root missing a PML4 clone) and isolated
    // domains are back to implicitly sharing the caller's CR3.
    log!(LogLevel::Info, *b"SUPERVISOR\0\0\0\0\0\0",
        "cr3 trampoline: domain_switch_count={} real_cr3_switch_count={}",
        gos_runtime::domain_switch_count(), gos_supervisor::real_cr3_switch_count());

    log!(LogLevel::Info, *b"BOOT\0\0\0\0\0\0\0\0\0\0\0\0", "interrupts enabled — steady-state loop");
    x86_64::instructions::interrupts::enable();
    clock::start();

    // Interrupts stay enabled while the supervisor runs: the IRQ path
    // (k-idt -> top half -> post_irq_signal) takes no lock, so it cannot
    // deadlock against the code it interrupts, and ticks and input keep
    // arriving during long dispatches.
    //
    // One-shot supervisor drain: clears the post-boot ready queue before the
    // render loop starts. service_system_cycle loops until dispatched==0 &&
    // !restarted (hard cap: 2048 iterations). Running it outside the loop keeps
    // the first frame latency bounded regardless of startup cascade depth.
    fbtest::init();
    gos_supervisor::service_system_cycle();
    // Steady-state loop: per-frame supervisor cycle (delegates input + signals +
    // ready-work to gos_supervisor::service_system_cycle) then one render frame
    // then hlt. In steady state the supervisor queue is empty so the cycle exits
    // on the first iteration (dispatched==0).
    // RDTSC loop-level timing (svc=service_system_cycle, rf=render_frame) is
    // logged on the first few iterations and then every 60 — a permanent,
    // lightweight FPS/latency trace (see also fbtest's PERF/FBF logs).
    let mut loop_iter: u64 = 0;
    // Two 120 Hz ticks per frame caps drawing at 60 FPS; a display shows no more,
    // and the rest of the CPU time goes back to the host.
    const FRAME_TICKS: u64 = 2;
    let mut last_frame_tick = 0u64;
    // Host-bridged GPU surface (Phase B): in addition to the in-guest software
    // desktop, emit the live graph as an `@gos.vk` display-list frame to COM3
    // (TCP:14445) so `gos-vk-viewer --live` can render it on the host GPU
    // (smooth, high-res, host-VRAM). Throttled on the 120 Hz PIT and gated on
    // graph_epoch inside vk_auto_refresh, so an idle graph costs ~one epoch
    // read. Runs OUTSIDE without_interrupts (the slow UART emit must not stall
    // IRQs). fbtest stays during the transition; once the viewer is solid the
    // in-guest renderer can be retired.
    const VK_REFRESH_TICKS: u64 = 30; // ~0.25s: emit promptly when the graph changes
    const VK_KEEPALIVE_TICKS: u64 = 120; // ~1s: full frame so a late viewer still gets the scene
    let mut vk_last_tick = k_pit::get_ticks() as u64;
    let mut vk_keepalive_tick = vk_last_tick;
    loop {
        let lt0 = unsafe { core::arch::x86_64::_rdtsc() };
        k_compat::time::set_rate(clock::cycles_per_us());
        let began = k_compat::time::now();
        let mut report = gos_supervisor::service_system_cycle();
        // A key that the input method composes takes a signal there and back.
        // Several can have been typed since the last frame; do them now.
        for _ in 0..32 {
            if !k_desk::service() {
                break;
            }
            report = gos_supervisor::service_system_cycle();
        }
        if !report.quiesced {
            // ADR-002 §4: a non-quiescent cycle is reported, not silently
            // truncated — see gos_supervisor::CYCLE_DEPTH_CAP.
            raw_serial_println(format_args!(
                "service_system_cycle: causal-depth guard tripped at depth={} (steps={})",
                report.max_causal_depth, report.steps
            ));
        }
        let lt1 = unsafe { core::arch::x86_64::_rdtsc() };
        let tick = gos_runtime::pit_tick_count();
        if tick.wrapping_sub(last_frame_tick) < FRAME_TICKS {
            rest(0);
            continue;
        }
        last_frame_tick = tick;
        fbtest::render_frame();
        let lt2 = unsafe { core::arch::x86_64::_rdtsc() };
        let now = k_pit::get_ticks() as u64;
        if now.wrapping_sub(vk_last_tick) >= VK_REFRESH_TICKS {
            vk_last_tick = now;
            k_vk_host::vk_auto_refresh();
        }
        if now.wrapping_sub(vk_keepalive_tick) >= VK_KEEPALIVE_TICKS {
            vk_keepalive_tick = now;
            k_vk_host::vk_force_refresh();
        }
        // B3b: drain viewer→kernel input (COM3 RX) and feed it to the shell.
        // Echo each byte to the boot serial (COM1) so the round-trip is
        // observable in terminal A. k_ps2::inject_byte mirrors the real PS/2
        // IRQ path (route to k-shell), so
        // viewer keystrokes drive the same graph CLI (theme switches, cypher
        // commands, ...) that a physical keyboard does.
        while let Some(b) = k_vk_host::vk_drain_input() {
            raw_serial_println(format_args!("vk-input: {:#04x}", b));
            k_ps2::inject_byte(b);
        }
        loop_iter = loop_iter.wrapping_add(1);
        // Print timing on iteration 1, 2, 3, then every 60 iterations.
        if loop_iter <= 3 || loop_iter % 60 == 0 {
            raw_serial_println(format_args!("LOOP #{} svc={}us rf={}us",
                loop_iter,
                clock::micros(lt1.wrapping_sub(lt0)),
                clock::micros(lt2.wrapping_sub(lt1)),
            ));
            if loop_iter % 60 == 0 {
                raw_serial_println(format_args!(
                    "CLOCK uptime={}ms tsc={}MHz ticks={}/{} frames={} kbd={} mouse={} dropped={}",
                    gos_runtime::pit_tick_count() * 1000 / 120,
                    clock::cycles_per_us(),
                    k_pit::get_ticks(),
                    gos_runtime::pit_tick_count(),
                    loop_iter,
                    gos_hal::i8042::KEYBOARD.consumed(),
                    gos_hal::i8042::MOUSE.consumed(),
                    gos_hal::i8042::KEYBOARD.dropped() + gos_hal::i8042::MOUSE.dropped(),
                ));
            }
        }
        rest(k_compat::time::now() - began);
    }
}

/// Give the CPU to programs, or sleep if they have nothing to do.  After a
/// frame that took `ns`, they get as much, however slow drawing is.
fn rest(ns: u64) {
    let start = k_compat::time::now();
    loop {
        if !k_desk::run_programs() {
            wait_for_interrupt();
            break;
        }
        if k_compat::time::now() - start >= ns {
            break;
        }
    }
    let output = k_desk::take_output();
    if !output.is_empty() {
        raw_serial_print(format_args!("{}", alloc::string::String::from_utf8_lossy(&output)));
    }
}

/// Sleep until the next interrupt, unless one is already waiting for the
/// supervisor.  The check runs with interrupts off and `sti; hlt` is atomic, so
/// an interrupt cannot slip in between and be slept through.
fn wait_for_interrupt() {
    use x86_64::instructions::interrupts;
    interrupts::disable();
    if gos_runtime::irq_pending() {
        interrupts::enable();
    } else {
        interrupts::enable_and_hlt();
    }
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    raw_serial_println(format_args!("KERNEL PANIC"));
    if let Some(location) = info.location() {
        raw_serial_println(format_args!(
            "panic at {}:{}:{}",
            location.file(),
            location.line(),
            location.column()
        ));
    }
    raw_serial_println(format_args!("{}", info));
    // Visual cue if the framebuffer is up: solid crimson with a tiny
    // amber band so a passer-by in QEMU can tell the kernel halted
    // even without serial visibility.
    //
    // Disable interrupts first, then bypass `k-fb`'s mutex via the
    // `force_*` no-lock variants: a panic mid-`paint_3d_view` would
    // otherwise spin-deadlock on the held `LOCK` and the crimson
    // screen would never paint.  See `k_fb::force_clear` safety
    // comment for the contract — the only caller that satisfies it
    // is this panic_handler.
    if k_fb::ready() {
        unsafe {
            x86_64::instructions::interrupts::disable();
            k_fb::force_clear(k_fb::Color::Error);
            k_fb::force_fill_rect(0, 0, k_fb::WIDTH, 8, k_fb::Color::Highlight);
        }
    }
    loop {
        x86_64::instructions::hlt();
    }
}

struct RawSerial;

impl Write for RawSerial {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let mut port = x86_64::instructions::port::Port::<u8>::new(0x3F8);
        for byte in s.bytes() {
            unsafe {
                port.write(byte);
            }
        }
        Ok(())
    }
}

pub(crate) fn raw_serial_print(args: fmt::Arguments) {
    let _ = RawSerial.write_fmt(args);
}

pub(crate) fn raw_serial_println(args: fmt::Arguments) {
    raw_serial_print(format_args!("{}\n", args));
}
