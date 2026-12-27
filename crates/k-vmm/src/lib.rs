#![no_std]

mod pre;
mod proc;
mod post;

// ============================================================
// GOS KERNEL TOPOLOGY — k-vmm
// This Cypher script documents the plugin's place in the kernel graph.
//
// MERGE (p:Plugin {id: "K_VMM", name: "k-vmm"})
// SET p.executor = "k_vmm::EXECUTOR_ID", p.node_type = "Service", p.state_schema = "0x200B"
//
// -- Dependencies
// MERGE (dep_K_PMM:Plugin {id: "K_PMM"})
// MERGE (p)-[:DEPENDS_ON]->(dep_K_PMM)
//
// -- Exported Capabilities (APIs)
// MERGE (cap_memory_map_page:Capability {namespace: "memory", name: "map_page"})
// MERGE (p)-[:EXPORTS]->(cap_memory_map_page)
// ============================================================


use core::ptr;
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::page_table::PageTableEntry;
use x86_64::structures::paging::{
    FrameAllocator, Mapper, OffsetPageTable, Page, PageSize, PageTable,
    PageTableFlags, PhysFrame, Size4KiB,
};
use x86_64::{PhysAddr, VirtAddr};
use gos_hal::{meta, vaddr};
use gos_loader::elf::LoadSegment;
use gos_protocol::*;

pub const NODE_VEC: VectorAddress = VectorAddress::new(2, 2, 0, 0);

pub const EXECUTOR_ID: ExecutorId = ExecutorId::from_ascii("native.vmm");
pub const EXECUTOR_VTABLE: NodeExecutorVTable = NodeExecutorVTable {
    executor_id: EXECUTOR_ID,
    on_init: Some(vmm_on_init),
    on_event: Some(vmm_on_event),
    on_suspend: Some(vmm_on_suspend),
    on_resume: None,
    on_teardown: None,
    on_telemetry: None,
};

static mut BOOT_INFO_PTR: u64 = 0;

pub fn node_ptr() -> *mut u8 { vaddr::resolve_hal_node(NODE_VEC) }

#[repr(C)]
pub struct VmmState {
    pub phys_offset: u64,
}

/// # Safety
/// K_VMM node must have been initialised via `vmm_on_init` before calling.
pub unsafe fn state() -> &'static VmmState {
    let p = node_ptr();
    if p.is_null() { panic!("K_VMM not initialized"); }
    &*(p.add(1024) as *const VmmState)
}

/// # Safety
/// K_VMM must be initialised and `phys_offset` must match the identity
/// offset established at boot; CR3 must contain the kernel's PML4.
pub unsafe fn mapper() -> OffsetPageTable<'static> {
    let phys_offset = VirtAddr::new(state().phys_offset);
    let (level_4_frame, _) = Cr3::read();
    let phys = level_4_frame.start_address();
    let virt = phys_offset + phys.as_u64();
    let page_table_ptr: *mut PageTable = virt.as_mut_ptr();
    OffsetPageTable::new(&mut *page_table_ptr, phys_offset)
}

pub fn register_hook(ctx: &mut BootContext) {
    unsafe { BOOT_INFO_PTR = ctx.payload; }
}

unsafe extern "C" fn vmm_on_init(_ctx: *mut ExecutorContext) -> ExecStatus {
    let p = node_ptr();
    meta::burn_node_metadata(p, "MEM", "VMM");
    
    let boot_info_payload = BOOT_INFO_PTR;
    if boot_info_payload != 0 {
        let boot_info_ptr = boot_info_payload as *const bootloader_api::BootInfo;
        let offset: Option<u64> = (*boot_info_ptr).physical_memory_offset.into_option();
        if let Some(o) = offset {
            let state_ptr = p.add(1024) as *mut VmmState;
            core::ptr::write(state_ptr, VmmState { phys_offset: o });
        }
    }
    
    ExecStatus::Done
}

unsafe extern "C" fn vmm_on_event(_ctx: *mut ExecutorContext, event: *const NodeEvent) -> ExecStatus {
    let Some(input) = pre::prepare(event) else { return ExecStatus::Done; };
    let Some(output) = proc::process(input) else { return ExecStatus::Done; };
    post::emit(output)
}

unsafe extern "C" fn vmm_on_suspend(_ctx: *mut ExecutorContext) -> ExecStatus {
    ExecStatus::Done
}

struct PmmFrameAllocatorEdge;

unsafe impl FrameAllocator<Size4KiB> for PmmFrameAllocatorEdge {
    fn allocate_frame(&mut self) -> Option<PhysFrame<Size4KiB>> {
        k_pmm::allocator().lock().allocate_frame()
    }
}

unsafe fn mapper_for_root(root_table_phys: u64) -> OffsetPageTable<'static> {
    let phys_offset = VirtAddr::new(state().phys_offset);
    let virt = phys_offset + root_table_phys;
    let page_table_ptr: *mut PageTable = virt.as_mut_ptr();
    OffsetPageTable::new(&mut *page_table_ptr, phys_offset)
}

unsafe fn page_table_for_phys(root_table_phys: u64) -> &'static mut PageTable {
    let phys_offset = VirtAddr::new(state().phys_offset);
    let virt = phys_offset + root_table_phys;
    &mut *(virt.as_mut_ptr::<PageTable>())
}

unsafe fn frame_to_ptr(frame: PhysFrame<Size4KiB>) -> *mut u8 {
    let phys_offset = VirtAddr::new(state().phys_offset);
    let virt = phys_offset + frame.start_address().as_u64();
    virt.as_mut_ptr()
}

unsafe fn allocate_zeroed_frame() -> Result<PhysFrame<Size4KiB>, &'static str> {
    let frame = k_pmm::allocator()
        .lock()
        .allocate_frame()
        .ok_or("out of physical frames")?;
    ptr::write_bytes(frame_to_ptr(frame), 0, Size4KiB::SIZE as usize);
    Ok(frame)
}

/// # Safety
/// All base/len pairs must be page-aligned; the PMM must have free frames;
/// the caller must eventually call `destroy_isolated_address_space` to
/// free the returned root frame.
#[allow(clippy::too_many_arguments)]
pub unsafe fn create_isolated_address_space(
    image_base: u64,
    image_len: u64,
    stack_base: u64,
    stack_len: u64,
    ipc_base: u64,
    ipc_len: u64,
) -> Result<u64, &'static str> {
    let frame = allocate_zeroed_frame()?;
    let new_root = page_table_for_phys(frame.start_address().as_u64());

    let active_root = {
        let (active_frame, _) = Cr3::read();
        page_table_for_phys(active_frame.start_address().as_u64())
    };

    // Clone the ENTIRE active PML4 into the new domain root, not just the
    // 256..512 "kernel high half" range this used to assume. ADR-019
    // §五-1 found (empirically, via a boot-time PML4-index dump) that
    // bootloader_api's dynamic mappings -- the kernel's own stack,
    // phys_offset window, and BootInfo -- land at whatever low PML4 index
    // the bootloader's first-fit allocator picks (observed: stack=2,
    // phys_offset=4, boot_info=6), not inside 256..512. A domain root
    // that only carried the high half would fault on the very next stack
    // access after a real CR3 switch. Cloning everything is safe: the
    // domain's own private image/stack/ipc window (a distinct PML4 slot
    // chosen by gos-supervisor's DOMAIN_BASE specifically to avoid the
    // kernel's own live mappings) is explicitly zeroed right below, so
    // nothing about domain isolation weakens.
    for idx in 0..512 {
        new_root[idx] = active_root[idx].clone();
    }

    // The domain-private window must start genuinely empty rather than
    // inherit whatever (nothing, today) the active root has at that PML4
    // slot -- without this, a future change to the active root could leak
    // parent mappings into a supposedly isolated domain.
    for base in [image_base, stack_base, ipc_base] {
        let idx = ((base >> 39) & 0x1FF) as usize;
        new_root[idx] = PageTableEntry::new();
    }

    // USER_ACCESSIBLE on all three windows -- ADR-019 §五-4 found none of
    // them had it, meaning ring3 code could never touch a domain's own
    // reserved windows regardless of any other permission bit (the ring3
    // syscall trampoline probe, §五-3, only worked because it mapped its
    // own separate USER_ACCESSIBLE page; the §五-4 loader-in-domain probe
    // did the same rather than fight this). Purely additive for every
    // existing caller: today's 23 boot-time builtin modules run at CPL0
    // and share the kernel's own CR3 (the CR3 switch is a documented
    // no-op for them, see trampoline_enter's own comment) -- USER_ACCESSIBLE
    // only ever *expands* which privilege levels may touch a page, it
    // never restricts CPL0's existing access, so this changes nothing
    // observable for any caller that never runs ring3 code against these
    // pages. The image window's blanket-NO_EXECUTE-regardless-of-segment
    // shape is a separate, still-open question (ADR-019 §五 item 5) --
    // real module installs will need per-segment permissions here the
    // way `map_module_segments` already provides, not this blanket flag
    // set; this fix only closes the "unreachable from ring3 at all" gap.
    map_anonymous_window(
        frame.start_address().as_u64(),
        image_base,
        image_len,
        PageTableFlags::PRESENT
            | PageTableFlags::WRITABLE
            | PageTableFlags::USER_ACCESSIBLE
            | PageTableFlags::NO_EXECUTE,
    )?;
    map_anonymous_window(
        frame.start_address().as_u64(),
        stack_base,
        stack_len,
        PageTableFlags::PRESENT
            | PageTableFlags::WRITABLE
            | PageTableFlags::USER_ACCESSIBLE
            | PageTableFlags::NO_EXECUTE,
    )?;
    map_anonymous_window(
        frame.start_address().as_u64(),
        ipc_base,
        ipc_len,
        PageTableFlags::PRESENT
            | PageTableFlags::WRITABLE
            | PageTableFlags::USER_ACCESSIBLE
            | PageTableFlags::NO_EXECUTE,
    )?;

    Ok(frame.start_address().as_u64())
}

/// # Safety
/// `root_table_phys` must point to a valid 4 KiB-aligned page table frame;
/// `virt_base` and `byte_len` must be page-aligned.
pub unsafe fn map_anonymous_window(
    root_table_phys: u64,
    virt_base: u64,
    byte_len: u64,
    flags: PageTableFlags,
) -> Result<(), &'static str> {
    if byte_len == 0 {
        return Ok(());
    }

    let mut mapper = mapper_for_root(root_table_phys);
    let mut allocator = PmmFrameAllocatorEdge;
    let page_count = byte_len.div_ceil(Size4KiB::SIZE) as usize;

    for page_idx in 0..page_count {
        let page = Page::containing_address(VirtAddr::new(
            virt_base + (page_idx as u64 * Size4KiB::SIZE),
        ));
        let frame = allocate_zeroed_frame()?;
        mapper
            .map_to(page, frame, flags, &mut allocator)
            .map_err(|_| "map_to failed")?
            .ignore();
    }

    Ok(())
}

/// ADR-019 §五 item 4 -- map a loaded module's PT_LOAD segments into an
/// isolated domain's image window with correct per-segment page
/// protection, instead of the blanket-NO_EXECUTE window
/// `create_isolated_address_space` reserves by default (call this
/// *instead of* relying on that window's own mapping for the image
/// region -- `create_isolated_address_space` still owns allocating the
/// domain root and reserving the stack/ipc windows).
///
/// `image_bytes` is the fully laid-out image buffer `gos_loader::gosmod::
/// load_etdyn` produces (segment bytes already copied to their
/// `virt_addr` offsets, relocations already applied against `image_base`)
/// -- this function's job is purely mapping pages with the right
/// permissions and copying the corresponding bytes in, not ELF parsing.
///
/// Every mapped page gets `USER_ACCESSIBLE` set, which none of
/// `create_isolated_address_space`'s windows do today -- without it,
/// ring3 code faults touching the page regardless of any other
/// permission bit (the ring3 syscall trampoline probe, ADR-019 §五-3,
/// worked only because it mapped its own separate USER_ACCESSIBLE page,
/// not through this path).
///
/// Known limitation, not handled here: if two adjacent PT_LOAD segments
/// share a page (only possible with a non-page-aligned linker layout,
/// not the default for any toolchain GOS targets), the second segment's
/// `map_to` call for that shared page fails cleanly (`Err("map_to
/// failed")`, the page is already mapped) rather than silently
/// mis-permissioning it -- a real fix would need to detect the overlap
/// and union the permissions, not implemented yet.
///
/// # Safety
/// `root_table_phys` must be a frame returned by (and not yet destroyed
/// by) `create_isolated_address_space`. Every segment's `image_base +
/// virt_addr .. +mem_len` range must fall within that call's own
/// `image_base`/`image_len` reservation. `image_bytes` must be at least
/// as large as the highest segment's `virt_addr + file_len`.
pub unsafe fn map_module_segments(
    root_table_phys: u64,
    image_base: u64,
    image_bytes: &[u8],
    segments: &[LoadSegment],
) -> Result<(), &'static str> {
    let mut mapper = mapper_for_root(root_table_phys);
    let mut allocator = PmmFrameAllocatorEdge;

    for seg in segments {
        let (_readable, writable, executable) = seg.perms();
        let mut flags = PageTableFlags::PRESENT | PageTableFlags::USER_ACCESSIBLE;
        if writable {
            flags |= PageTableFlags::WRITABLE;
        }
        if !executable {
            flags |= PageTableFlags::NO_EXECUTE;
        }

        let seg_va_start = image_base + seg.virt_addr;
        let seg_va_end = seg_va_start + seg.mem_len;
        let page_va_start = seg_va_start & !(Size4KiB::SIZE - 1);
        let page_va_end = (seg_va_end + Size4KiB::SIZE - 1) & !(Size4KiB::SIZE - 1);

        let seg_file_end = seg_va_start + seg.file_len;
        let mut va = page_va_start;
        while va < page_va_end {
            let page = Page::<Size4KiB>::containing_address(VirtAddr::new(va));
            let frame = allocate_zeroed_frame()?;

            // Intersect this page's VA range [va, va+4096) with the
            // segment's file-backed range [seg_va_start, seg_file_end) --
            // file_len may be shorter than mem_len (the remainder is
            // .bss, left zeroed by allocate_zeroed_frame). Destination
            // offset within the page and source offset within the
            // segment's file bytes are NOT the same value whenever a
            // segment doesn't start exactly on a page boundary (the
            // first page of such a segment needs bytes written partway
            // in, not at page offset 0).
            let page_end = va + Size4KiB::SIZE;
            let copy_va_start = va.max(seg_va_start);
            let copy_va_end = page_end.min(seg_file_end);
            if copy_va_start < copy_va_end {
                let copy_len = (copy_va_end - copy_va_start) as usize;
                let dst_off = (copy_va_start - va) as usize;
                let src_start = (seg.virt_addr + (copy_va_start - seg_va_start)) as usize;
                let src_end = src_start + copy_len;
                if src_end <= image_bytes.len() {
                    let dst = frame_to_ptr(frame).add(dst_off);
                    ptr::copy_nonoverlapping(
                        image_bytes[src_start..src_end].as_ptr(),
                        dst,
                        copy_len,
                    );
                }
            }

            mapper
                .map_to(page, frame, flags, &mut allocator)
                .map_err(|_| "map_to failed")?
                .ignore();
            va += Size4KiB::SIZE;
        }
    }

    Ok(())
}

/// Counterpart to `create_isolated_address_space`: unmaps every page in
/// the image/stack/ipc/heap windows (freeing their physical frames back
/// to the PMM) and then frees the domain's root page-table frame itself.
///
/// Used by the supervisor to roll an isolated domain back to nothing when
/// a module's bring-up pipeline fails partway through, so a faulting
/// plugin never leaks physical memory.  `heap_len` should be the number
/// of bytes actually mapped via `map_anonymous_window` (the heap window
/// is demand-mapped, unlike the other three), not the full reserved
/// window — pages never mapped are silently skipped either way.
///
/// # Safety
/// `root_table_phys` must be the frame returned by `create_isolated_address_space`.
/// All base/len arguments must match what was originally mapped.  The domain
/// must not be the active CR3 when this is called.
#[allow(clippy::too_many_arguments)]
pub unsafe fn destroy_isolated_address_space(
    root_table_phys: u64,
    image_base: u64,
    image_len: u64,
    stack_base: u64,
    stack_len: u64,
    ipc_base: u64,
    ipc_len: u64,
    heap_base: u64,
    heap_len: u64,
) -> Result<(), &'static str> {
    unmap_window(root_table_phys, image_base, image_len)?;
    unmap_window(root_table_phys, stack_base, stack_len)?;
    unmap_window(root_table_phys, ipc_base, ipc_len)?;
    unmap_window(root_table_phys, heap_base, heap_len)?;
    let root_frame = PhysFrame::from_start_address(PhysAddr::new(root_table_phys))
        .map_err(|_| "root table phys not frame-aligned")?;
    deallocate_frame(root_frame);
    Ok(())
}

/// Unmaps every page in `[virt_base, virt_base + byte_len)` within the
/// page table rooted at `root_table_phys`, returning each backing frame
/// to the PMM.  Pages that were never mapped (e.g. the unused tail of a
/// demand-mapped heap window) are skipped rather than treated as errors.
///
/// # Safety
/// `root_table_phys` must be a valid, frame-aligned page table root.
unsafe fn unmap_window(root_table_phys: u64, virt_base: u64, byte_len: u64) -> Result<(), &'static str> {
    if byte_len == 0 {
        return Ok(());
    }

    let mut mapper = mapper_for_root(root_table_phys);
    let page_count = byte_len.div_ceil(Size4KiB::SIZE) as usize;

    for page_idx in 0..page_count {
        let page = Page::containing_address(VirtAddr::new(
            virt_base + (page_idx as u64 * Size4KiB::SIZE),
        ));
        if let Ok((frame, flush)) = mapper.unmap(page) {
            flush.ignore();
            k_pmm::allocator().lock().dealloc_frame(frame);
        }
    }

    Ok(())
}

/// Page flag that maps memory write-combining: consecutive writes leave the CPU
/// as whole 64-byte bursts instead of one bus transaction each.  For
/// framebuffers, which are written in bulk and never read.
///
/// The PAT has no write-combining entry at reset.  Entry 1 (selected by the PWT
/// bit alone, write-through by default) is redefined for it; nothing else in the
/// kernel maps with that bit, so no existing mapping changes type.
pub fn enable_write_combining() -> PageTableFlags {
    use x86_64::registers::model_specific::Msr;
    const IA32_PAT: u32 = 0x277;
    const WRITE_COMBINING: u64 = 0x01;
    let mut pat = Msr::new(IA32_PAT);
    // SAFETY: every x86_64 CPU has the PAT, and only the unused entry changes.
    unsafe {
        let value = (pat.read() & !0xFF00) | WRITE_COMBINING << 8;
        pat.write(value);
    }
    PageTableFlags::WRITE_THROUGH
}

/// # Safety
/// `page` must not already be mapped; `frame` must be a freshly allocated
/// physical frame not aliased elsewhere.
pub unsafe fn map_page(
    page: Page<Size4KiB>,
    frame: PhysFrame<Size4KiB>,
    flags: PageTableFlags,
) -> Result<(), &'static str> {
    let mut mapper = mapper();
    let mut pmm_allocator = PmmFrameAllocatorEdge;
    mapper
        .map_to(page, frame, flags, &mut pmm_allocator)
        .map_err(|_| "map_to failed")?
        .flush();
    Ok(())
}

/// # Safety
/// `page` must be currently mapped in the active address space; after
/// unmapping the page is no longer accessible via the virtual address.
pub unsafe fn unmap_page(page: Page<Size4KiB>) -> Result<(), &'static str> {
    let mut mapper = mapper();
    let (frame, flush) = mapper.unmap(page).map_err(|_| "unmap failed")?;
    flush.flush();
    // Return the physical frame to the bitmap allocator.
    k_pmm::allocator().lock().dealloc_frame(frame);
    Ok(())
}

/// Return a physical frame to the PMM without unmapping.
/// Useful when the caller manages its own page table entries.
///
/// # Safety
/// `frame` must not be referenced by any live page table entry after this
/// call; double-freeing the same frame causes allocator corruption.
pub unsafe fn deallocate_frame(frame: PhysFrame<Size4KiB>) {
    k_pmm::allocator().lock().dealloc_frame(frame);
}

// ── ADR-019 §二 (fork-a) — x86 hardware copy-on-write ───────────────────────
//
// fork-a keeps memory outside the graph: capability edges are cloned at the
// graph layer (gos_supervisor::fork_process), while the actual page content
// is shared read-only between parent and child until either side writes, at
// which point exactly one physical frame gets copied.
//
// `COW_MARKER` (`PageTableFlags::BIT_9`, one of the three bits the x86-64
// spec reserves as "available to OS", never interpreted by hardware)
// distinguishes "this page is read-only forever" from "this page is
// read-only *because* a CoW share is pending" -- a genuinely read-only
// page (e.g. .rodata) must never be silently promoted to writable just
// because it took a write fault.
//
// This module is deliberately not wired into `fork_process` yet: that
// requires bridging gos-supervisor's module/domain system with the
// graph-only child node `fork_process` mints today, a separate
// integration decision. What's here is the mechanism itself, proven via
// an isolated boot-time probe (see gos-kernel/src/cow_probe.rs), mirroring
// how ADR-019 §五-4 proved the loader-to-ring3 mechanism before §五-5
// attempted (and got stuck on) wiring it into a real install path.

use x86_64::structures::paging::mapper::{MappedFrame, TranslateResult};
use x86_64::structures::paging::Translate;

const COW_MARKER: PageTableFlags = PageTableFlags::BIT_9;

/// Real limit, not a placeholder: this tracks only pages actually shared
/// via `fork_cow_range`, not all of physical memory (unlike k-pmm's own
/// frame bitmap, which is sized to the whole RAM ceiling) -- 64 concurrent
/// CoW-shared pages is generous for proving the mechanism and for early
/// real use; a production-scale wiring would need this sized to actual
/// process/page-count demand instead of a fixed array.
const MAX_COW_FRAMES: usize = 64;

#[derive(Clone, Copy)]
struct CowFrameEntry {
    frame: u64,
    /// Number of PTEs across all domains currently pointing at this frame
    /// with `COW_MARKER` set.
    refcount: u32,
}

static COW_FRAMES: spin::Mutex<[Option<CowFrameEntry>; MAX_COW_FRAMES]> =
    spin::Mutex::new([None; MAX_COW_FRAMES]);

/// Register one more PTE now sharing `frame` via CoW. The first share of a
/// given frame starts its refcount at 2 (the pre-existing owner whose PTE
/// is being converted to CoW, plus the new sharer this call represents);
/// later shares of an already-shared frame (a grandchild fork) just add 1.
fn cow_frame_share(frame: u64) -> Result<(), &'static str> {
    let mut table = COW_FRAMES.lock();
    for slot in table.iter_mut() {
        if let Some(entry) = slot {
            if entry.frame == frame {
                entry.refcount += 1;
                return Ok(());
            }
        }
    }
    for slot in table.iter_mut() {
        if slot.is_none() {
            *slot = Some(CowFrameEntry { frame, refcount: 2 });
            return Ok(());
        }
    }
    Err("cow frame table full")
}

/// One PTE is about to stop sharing `frame` (its own fault is being
/// resolved, either by in-place promotion or by copying away). Returns
/// the refcount remaining *after* this release; `0` means this was the
/// last sharer besides the caller -- the caller should promote in place
/// rather than copy, and the tracking entry is removed here.
fn cow_frame_release(frame: u64) -> Result<u32, &'static str> {
    let mut table = COW_FRAMES.lock();
    for slot in table.iter_mut() {
        if let Some(entry) = slot {
            if entry.frame == frame {
                entry.refcount -= 1;
                let remaining = entry.refcount;
                if remaining == 0 {
                    *slot = None;
                }
                return Ok(remaining);
            }
        }
    }
    Err("cow frame not tracked")
}

/// Mirror `[virt_base, virt_base+byte_len)` from `parent_root_phys` into
/// `child_root_phys`: read-only pages are aliased directly (safe forever,
/// no tracking needed -- neither side can ever write them); writable
/// pages become copy-on-write, shared read-only between both domains
/// until either side actually writes (`resolve_cow_write_fault`).
///
/// Only leaf 4 KiB mappings are handled -- unmapped holes in the range
/// are silently skipped (matches `unmap_window`'s existing "never-mapped
/// tail" handling), and a 2 MiB/1 GiB mapping in the range is also
/// skipped rather than mis-handled (not produced by anything in this
/// codebase today).
///
/// # Safety
/// Both `*_root_phys` must be valid, distinct, frame-aligned page-table
/// roots. `virt_base`/`byte_len` must be page-aligned, and the range must
/// already be reserved (but not yet populated) in the child -- this
/// function only calls `map_to`, never pre-clears a PML4 slot the way
/// `create_isolated_address_space` does.
pub unsafe fn fork_cow_range(
    parent_root_phys: u64,
    child_root_phys: u64,
    virt_base: u64,
    byte_len: u64,
) -> Result<(), &'static str> {
    if byte_len == 0 {
        return Ok(());
    }
    let mut parent_mapper = mapper_for_root(parent_root_phys);
    let mut child_mapper = mapper_for_root(child_root_phys);
    let mut child_allocator = PmmFrameAllocatorEdge;
    let page_count = byte_len.div_ceil(Size4KiB::SIZE) as usize;

    for page_idx in 0..page_count {
        let va = virt_base + (page_idx as u64 * Size4KiB::SIZE);
        let page = Page::<Size4KiB>::containing_address(VirtAddr::new(va));

        let (frame, mut flags) = match parent_mapper.translate(VirtAddr::new(va)) {
            TranslateResult::Mapped { frame: MappedFrame::Size4KiB(frame), flags, .. } => (frame, flags),
            _ => continue,
        };

        if flags.contains(PageTableFlags::WRITABLE) {
            flags.remove(PageTableFlags::WRITABLE);
            flags.insert(COW_MARKER);
            parent_mapper
                .update_flags(page, flags)
                .map_err(|_| "update_flags failed on parent")?
                .ignore();
            cow_frame_share(frame.start_address().as_u64())?;
        } else if flags.contains(COW_MARKER) {
            cow_frame_share(frame.start_address().as_u64())?;
        }
        // else: genuinely read-only and never was CoW -- share as-is.

        child_mapper
            .map_to(page, frame, flags, &mut child_allocator)
            .map_err(|_| "map_to failed on child")?
            .ignore();
    }

    Ok(())
}

/// Resolve a write fault that may be against a CoW-shared page.
///
/// Returns `Ok(true)` when this *was* a CoW fault and has been fully
/// resolved -- the caller should resume the faulting instruction (e.g.
/// via `iretq`) with no further action. Returns `Ok(false)` when the
/// fault has nothing to do with CoW -- the common case for every real
/// fault today, since nothing sets `COW_MARKER` until `fork_cow_range`
/// is used -- and the caller should fall through to normal fault
/// handling unchanged.
///
/// # Safety
/// `root_phys` must be the page-table root that was actually active
/// (`CR3`) when the `#PF` fired.
pub unsafe fn resolve_cow_write_fault(root_phys: u64, fault_va: u64) -> Result<bool, &'static str> {
    let page = Page::<Size4KiB>::containing_address(VirtAddr::new(fault_va));
    let mut mapper = mapper_for_root(root_phys);

    let (frame, flags) = match mapper.translate(VirtAddr::new(fault_va)) {
        TranslateResult::Mapped { frame: MappedFrame::Size4KiB(frame), flags, .. } => (frame, flags),
        _ => return Ok(false),
    };
    if !flags.contains(COW_MARKER) {
        return Ok(false);
    }

    let remaining = cow_frame_release(frame.start_address().as_u64())?;
    let mut new_flags = flags;
    new_flags.remove(COW_MARKER);
    new_flags.insert(PageTableFlags::WRITABLE);

    if remaining == 0 {
        // No other PTE still points at this frame via CoW -- it's ours
        // alone now, promote in place instead of copying.
        mapper
            .update_flags(page, new_flags)
            .map_err(|_| "update_flags failed resolving cow")?
            .ignore();
        return Ok(true);
    }

    // Still shared elsewhere -- this side gets a private copy.
    let new_frame = allocate_zeroed_frame()?;
    ptr::copy_nonoverlapping(
        frame_to_ptr(frame),
        frame_to_ptr(new_frame),
        Size4KiB::SIZE as usize,
    );
    let (_old_frame, flush) = mapper.unmap(page).map_err(|_| "unmap failed resolving cow")?;
    flush.ignore();
    let mut allocator = PmmFrameAllocatorEdge;
    mapper
        .map_to(page, new_frame, new_flags, &mut allocator)
        .map_err(|_| "map_to failed resolving cow")?
        .ignore();
    Ok(true)
}

// ── Plugin Descriptor ────────────────────────────────────────────────────────

const VMM_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::PhysMap, arg0: u64::MAX, arg1: u64::MAX },
    PermissionSpec { kind: PermissionKind::GraphWrite, arg0: 0, arg1: 0 },
];
const VMM_EXPORTS: &[CapabilitySpec] = &[
    CapabilitySpec { namespace: "memory", name: "map_page", version: 1 },
];

pub const PLUGIN_DESCRIPTOR: BuiltinPluginDescriptor = BuiltinPluginDescriptor {
    manifest: PluginManifest {
        abi_version: GOS_ABI_VERSION,
        plugin_id: PluginId::from_ascii("K_VMM"),
        name: "K_VMM",
        version: 1,
        depends_on: &[PluginId::from_ascii("K_PMM")],
        permissions: VMM_PERMS,
        exports: VMM_EXPORTS,
        imports: &[],
        nodes: &[NodeSpec {
            node_id: derive_node_id(PluginId::from_ascii("K_VMM"), "vmm.entry"),
            local_node_key: "vmm.entry",
            node_type: RuntimeNodeType::Service,
            entry_policy: EntryPolicy::Bootstrap,
            executor_id: EXECUTOR_ID,
            state_schema_hash: 0x200B,
            permissions: VMM_PERMS,
            exports: VMM_EXPORTS,
            vector_ref: None,
        }],
        edges: &[],
        signature: None,
        policy_hash: [0; 16],
    },
    granted_permissions: VMM_PERMS,
    nodes: &[NativeNodeBinding {
        vector: NODE_VEC,
        local_node_key: "vmm.entry",
        executor: EXECUTOR_VTABLE,
    }],
    register_hook: Some(register_hook),
};
