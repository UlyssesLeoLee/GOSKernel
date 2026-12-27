//! The screen of the in-guest desktop: finds the framebuffer, and shows what
//! `k_desk` draws into cached memory.  Named after its first life as a
//! framebuffer test.
//!
//! `render_frame` never takes the runtime's lock; everything that needs the
//! graph happens in `k_desk::service`, between frames.

struct SyncUnsafe<T>(core::cell::UnsafeCell<T>);
unsafe impl<T> Sync for SyncUnsafe<T> {}
impl<T> SyncUnsafe<T> {
    const fn new(v: T) -> Self { Self(core::cell::UnsafeCell::new(v)) }
    /// Caller guarantees single-writer + no concurrent reads.
    unsafe fn get_mut(&self) -> &'static mut T {
        unsafe { &mut *self.0.get() }
    }
}

use core::fmt::{self, Write};

use gos_desk::{H, PIXELS, W};
use x86_64::instructions::port::Port;
use x86_64::structures::paging::{Page, PageTableFlags, PhysFrame, Size4KiB};
use x86_64::{PhysAddr, VirtAddr};

const FB_VIRT_BASE: u64 = 0xFFFF_E000_0000_0000;

static FRAME: SyncUnsafe<[u32; PIXELS]> = SyncUnsafe::new([0; PIXELS]);
/// What the framebuffer holds, so that only changes are sent to it.
static SHOWN: SyncUnsafe<[u32; PIXELS]> = SyncUnsafe::new([0; PIXELS]);
static DEPTH: SyncUnsafe<[f32; PIXELS]> = SyncUnsafe::new([0.0; PIXELS]);
static SCREEN: SyncUnsafe<Screen> = SyncUnsafe::new(Screen { lfb: None, frames: 0, drawn: 0 });

struct Screen {
    lfb: Option<usize>,
    frames: u64,
    drawn: u64,
}

fn pci_cfg_read(bus: u8, slot: u8, func: u8, off: u8) -> u32 {
    let addr = 0x8000_0000u32
        | (u32::from(bus) << 16)
        | (u32::from(slot) << 11)
        | (u32::from(func) << 8)
        | u32::from(off & 0xFC);
    let mut a = Port::<u32>::new(0xCF8);
    let mut d = Port::<u32>::new(0xCFC);
    unsafe {
        a.write(addr);
        d.read()
    }
}

fn find_vga_lfb() -> Option<u64> {
    for slot in 0..32u8 {
        let vendor = (pci_cfg_read(0, slot, 0, 0x00) & 0xFFFF) as u16;
        if vendor == 0xFFFF {
            continue;
        }
        let class = (pci_cfg_read(0, slot, 0, 0x08) >> 24) & 0xFF;
        if class == 0x03 {
            let bar0 = pci_cfg_read(0, slot, 0, 0x10);
            let base = if (bar0 >> 1) & 0x3 == 0x2 {
                let hi = pci_cfg_read(0, slot, 0, 0x14);
                ((hi as u64) << 32) | (bar0 as u64 & 0xFFFF_FFF0)
            } else {
                bar0 as u64 & 0xFFFF_FFF0
            };
            crate::raw_serial_println(format_args!("fb: vga 00:{:02x}.0 vendor={:#06x} bar0={:#x}", slot, vendor, base));
            if base != 0 {
                return Some(base);
            }
        }
    }
    None
}

fn dispi_write(index: u16, val: u16) {
    let mut idx = Port::<u16>::new(0x01CE);
    let mut dat = Port::<u16>::new(0x01CF);
    unsafe {
        idx.write(index);
        dat.write(val);
    }
}

fn setup_framebuffer() -> Option<*mut u32> {
    let lfb_phys = find_vga_lfb()?;
    dispi_write(0x4, 0x0000);
    dispi_write(0x1, W as u16);
    dispi_write(0x2, H as u16);
    dispi_write(0x3, 32);
    dispi_write(0x6, W as u16);
    dispi_write(0x4, 0x0041);
    let bytes = (PIXELS * 4) as u64;
    let pages = bytes.div_ceil(0x1000);
    let flags =
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE | k_vmm::enable_write_combining();
    let mut i = 0u64;
    while i < pages {
        let page = Page::<Size4KiB>::containing_address(VirtAddr::new(FB_VIRT_BASE + i * 0x1000));
        let frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(lfb_phys + i * 0x1000));
        if unsafe { k_vmm::map_page(page, frame, flags) }.is_err() {
            crate::raw_serial_println(format_args!("fb: map_page failed at page {}", i));
            return None;
        }
        i += 1;
    }
    crate::raw_serial_println(format_args!("fb: vbe {}x{}x32 lfb={:#x} mapped {} pages", W, H, lfb_phys, pages));
    Some(FB_VIRT_BASE as *mut u32)
}

struct Log;

impl Write for Log {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        crate::raw_serial_print(format_args!("{s}"));
        Ok(())
    }
}

/// Set the video mode and build the desktop from the booted graph.
pub fn init() {
    // SAFETY: called once, from the main loop's thread, before `render_frame`.
    let screen = unsafe { SCREEN.get_mut() };
    screen.lfb = setup_framebuffer().map(|p| p as usize);
    crate::raw_serial_println(format_args!("desktop: init {}x{} lfb={}", W, H, screen.lfb.is_some()));
    k_desk::start(&mut Log);
}

/// Copy the parts of `frame` that differ from `shown` to the framebuffer, one
/// 64-byte line at a time, and return the number of bytes sent.
///
/// Writing the framebuffer is by far the most expensive step of a frame (41 of
/// 43 ms measured under KVM), while comparing cached memory is cheap and most
/// of the screen is background that never changes.  A whole line is always
/// written so the CPU can send it as a single write-combined burst.
///
/// # Safety
/// `lfb` must be 16-byte aligned and valid for `PIXELS` writes.
unsafe fn present(
    frame: &[u32; PIXELS],
    shown: &mut [u32; PIXELS],
    lfb: *mut u32,
    everything: bool,
) -> usize {
    use core::arch::x86_64::{
        __m128i, _mm_and_si128, _mm_cmpeq_epi32, _mm_loadu_si128, _mm_movemask_epi8, _mm_sfence,
        _mm_storeu_si128, _mm_stream_si128,
    };
    const LINE: usize = 16; // pixels
    const { assert!(PIXELS % LINE == 0) };
    let mut sent = 0;
    for start in (0..PIXELS).step_by(LINE) {
        // SAFETY: `start + LINE <= PIXELS`, the length of all three buffers.
        unsafe {
            let new = frame.as_ptr().add(start) as *const __m128i;
            let old = shown.as_mut_ptr().add(start) as *mut __m128i;
            let line = [0, 1, 2, 3].map(|i| _mm_loadu_si128(new.add(i)));
            let same = |i: usize| _mm_cmpeq_epi32(line[i], _mm_loadu_si128(old.add(i)));
            let all = _mm_and_si128(
                _mm_and_si128(same(0), same(1)),
                _mm_and_si128(same(2), same(3)),
            );
            if _mm_movemask_epi8(all) == 0xFFFF && !everything {
                continue;
            }
            let out = lfb.add(start) as *mut __m128i;
            for (i, &pixels) in line.iter().enumerate() {
                _mm_storeu_si128(old.add(i), pixels);
                _mm_stream_si128(out.add(i), pixels);
            }
        }
        sent += LINE * 4;
    }
    // SAFETY: SSE is always available on x86_64.
    unsafe { _mm_sfence() }; // make the frame visible before the next one starts
    sent
}

/// Take this frame's input, draw if anything changed, and show the changes.
pub fn render_frame() {
    // SAFETY: only the main loop calls this, and never recursively.
    let (screen, frame, shown, depth) =
        unsafe { (SCREEN.get_mut(), FRAME.get_mut(), SHOWN.get_mut(), DEPTH.get_mut()) };
    let start = crate::clock::cycles();
    let drew = k_desk::frame(frame, depth);
    let drawn = crate::clock::cycles();
    let mut sent = 0;
    if let Some(lfb) = screen.lfb.filter(|_| drew) {
        // SAFETY: `setup_framebuffer` mapped PIXELS pixels at `lfb`, page aligned.
        sent = unsafe { present(frame, shown, lfb as *mut u32, screen.drawn == 0) };
    }
    let end = crate::clock::cycles();
    screen.drawn += u64::from(drew);
    screen.frames += 1;
    if screen.frames % 60 == 0 {
        crate::raw_serial_println(format_args!(
            "FBF {} drawn={} draw={}us sent={}KB blit={}us",
            screen.frames,
            screen.drawn,
            crate::clock::micros(drawn.wrapping_sub(start)),
            sent / 1024,
            crate::clock::micros(end.wrapping_sub(drawn)),
        ));
    }
}
