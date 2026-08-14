#![cfg_attr(not(any(test, feature = "host-testing")), no_std)]

use core::sync::atomic::{AtomicPtr, AtomicU64, Ordering};
#[cfg(test)]
use core::sync::atomic::AtomicUsize;
#[cfg(test)]
use gos_protocol::ModuleEntry;

use gos_protocol::{
    abi_compatible, fixed_bytes_16, CapabilitySpec, CapabilityToken, ClaimId, ClaimPolicy,
    ControlPlaneMessageKind, DomainId, EndpointId, ExecutionLaneClass, GraphEdgeDirection,
    GraphEdgeSummary, GraphSnapshot,
    HeapQuota, ImportSpec, LeaseEpoch, ModuleAbiV1, ModuleCallStatus, ModuleDescriptor,
    ModuleEntryPoint, ModuleFaultPolicy, ModuleHandle, ModuleId, ModuleImageFormat,
    ModuleImageSegment, ModuleLifecycle, ModuleSegmentKind,
    ModuleMessage, NodeId, NodeInstanceId, NodeInstanceLifecycle, NodeTemplateId,
    MODULE_FLAG_USER,
    PermissionSpec, PluginId, PreemptPolicy, ResourceId, ResourceLease, RuntimeEdgeType, SpawnPolicy,
    RESOURCE_BLOCK_DEVICE, RESOURCE_DISPLAY_CONSOLE, RESOURCE_FILE_HANDLE,
    RESOURCE_FRAME_ALLOC, RESOURCE_GPU_ACCEL, RESOURCE_GPU_MEMORY,
    RESOURCE_HEAP_SOURCE, RESOURCE_PAGE_MAPPER, RESOURCE_SOCKET, MODULE_ABI_VERSION,
};
use gos_cypher_mut::ReceptiveEdgeKind;
use gos_rewrite::{GraphView, RewriteAction, RewriteEngine, RewriteRule, RewriteError, MAX_REWRITE_RULES};
use spin::Mutex;

pub const MAX_MODULES: usize = 32;
pub const MAX_TEMPLATES: usize = 64;
pub const MAX_INSTANCES: usize = 128;
pub const MAX_RESOURCES: usize = 32;
pub const MAX_CLAIMS: usize = 128;
pub const MAX_REVOKES: usize = 128;
pub const MAX_HEAP_GRANTS: usize = 256;
/// Maximum number of consecutive restarts before a Restart/RestartAlways
/// module is forcibly demoted to degraded mode.  Prevents tight fault
/// loops from dominating system-cycle work when a plugin is consistently
/// faulting on init.
pub const MAX_RESTARTS_BEFORE_DEGRADE: u32 = 5;
pub const MAX_CAPABILITIES: usize = 128;
pub const MAX_ENDPOINTS: usize = 128;
pub const MAX_SUBSCRIPTIONS: usize = 128;
pub const MAX_QUEUED_MESSAGES: usize = 256;

const DOMAIN_BASE: u64 = 0xFFFF_9000_0000_0000;
const DOMAIN_STRIDE: u64 = 0x0000_0000_0200_0000;
const DEFAULT_IMAGE_WINDOW: u64 = 0x0000_0000_0010_0000;
const DEFAULT_STACK_WINDOW: u64 = 0x0000_0000_0002_0000;
const DEFAULT_IPC_WINDOW: u64 = 0x0000_0000_0002_0000;
const DEFAULT_HEAP_WINDOW: u64 = 0x0000_0000_0100_0000;
const PAGE_BYTES: u64 = 4096;
const DEFAULT_HEAP_QUOTA: HeapQuota = HeapQuota {
    class: gos_protocol::HeapClass::Runtime,
    reserved_pages: 0,
    max_pages: 32,
    _reserved: 0,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupervisorError {
    NotBootstrapped,
    ModuleTableFull,
    TemplateTableFull,
    InstanceTableFull,
    ResourceTableFull,
    ClaimTableFull,
    RevokeTableFull,
    HeapGrantTableFull,
    CapabilityTableFull,
    EndpointTableFull,
    SubscriptionTableFull,
    QueueFull,
    ModuleNotFound,
    TemplateNotFound,
    InstanceNotFound,
    ResourceNotFound,
    ClaimNotFound,
    HeapGrantNotFound,
    EndpointNotFound,
    CapabilityNotFound,
    ResourceBusy,
    HeapQuotaExceeded,
    NoActiveInstance,
    InvalidState,
    ModuleRejected,
    DomainCreateFailed,
    DomainTeardownFailed,
    AbiVersionMismatch,
    /// ADR-019 §五 Phase 1 step D — `map_loaded_segments`'s re-run of
    /// `gos_loader::gosmod::load_etdyn` against the domain's real
    /// `image_base` failed (distinct from `DomainCreateFailed`, which is
    /// specifically `k_vmm::create_isolated_address_space` itself).
    LoadedModuleLayoutFailed,
    /// ADR-019 §五 Phase 1 step D — `k_vmm::map_module_segments` failed
    /// after a successful layout.
    LoadedModuleMapFailed,
    /// ADR-019 §五 Phase 1 step F — `k_vmm::fork_cow_range` failed while
    /// cloning a parent module's domain for a forked child (distinct from
    /// `DomainCreateFailed`, which is the child's fresh root allocation).
    ForkCowShareFailed,
}

/// One row in the `module_page` / `ps` listing.
#[derive(Clone, Copy)]
pub struct ModuleInfo {
    pub handle: ModuleHandle,
    pub name: &'static str,
    pub state: ModuleLifecycle,
    pub isolated: bool,
    pub restart_generation: u32,
    pub queued_restart: bool,
}

/// One row in the `capability_page` / `caps` listing.
#[derive(Clone, Copy)]
pub struct CapabilityInfo {
    pub token: CapabilityToken,
    pub provider: ModuleHandle,
    pub namespace: &'static str,
    pub name: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupervisorSnapshot {
    pub installed_modules: usize,
    pub registered_templates: usize,
    pub live_instances: usize,
    pub ready_instances: usize,
    pub waiting_instances: usize,
    pub suspended_instances: usize,
    pub registered_resources: usize,
    pub active_claims: usize,
    pub pending_revocations: usize,
    pub queued_restarts: usize,
    pub running_modules: usize,
    pub isolated_domains: usize,
    pub heap_grants: usize,
    pub heap_pages_used: usize,
    pub published_capabilities: usize,
    pub endpoints: usize,
    pub queued_messages: usize,
    pub ready_control: usize,
    pub ready_io: usize,
    pub ready_compute: usize,
    pub ready_background: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupervisorBootReport {
    pub discovered_modules: usize,
    pub running_modules: usize,
    pub isolated_domains: usize,
    pub published_capabilities: usize,
    /// Modules whose bring-up pipeline (validate/map/instantiate/start)
    /// failed partway through and were atomically rolled back to a clean
    /// `Faulted` state (no leaked instance/domain/capabilities).  A
    /// non-zero count means the boot is degraded but did *not* abort:
    /// every other module still came up normally, and a faulted module
    /// can be retried later via `restart_module`.
    pub failed_modules: usize,
}

/// At-a-glance health for a single installed module: lifecycle state,
/// configured fault policy, and how many times it has been restarted.
/// `degraded` mirrors the condition `process_next_restart` uses to stop
/// retrying (Faulted + restart_generation at the cap) so callers don't
/// have to re-derive the threshold themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleStatusSummary {
    pub handle: ModuleHandle,
    pub module_id: ModuleId,
    pub state: ModuleLifecycle,
    pub fault_policy: ModuleFaultPolicy,
    pub restart_generation: u32,
    pub degraded: bool,
}

/// At-a-glance resource accounting for a single live node instance:
/// heap pages and GPU bytes currently charged against the quotas it was
/// spawned with. Mirrors `ModuleStatusSummary`'s "no enumeration API
/// existed before this" gap, but for resource usage instead of module
/// lifecycle — `instance_heap_usage`/`instance_gpu_usage` already
/// existed but both require the caller to already know a
/// `NodeInstanceId`, so there was no global view (the supervisor
/// equivalent of `free`/Task Manager's performance tab).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstanceResourceSummary {
    pub instance_id: NodeInstanceId,
    pub module: ModuleHandle,
    pub lifecycle: NodeInstanceLifecycle,
    pub heap_pages_used: u32,
    pub heap_pages_max: u32,
    pub gpu_bytes_used: u64,
    pub gpu_bytes_max: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleDomain {
    pub id: DomainId,
    pub root_table_phys: u64,
    pub image_base: u64,
    pub image_len: u64,
    pub stack_base: u64,
    pub stack_len: u64,
    pub ipc_base: u64,
    pub ipc_len: u64,
    pub heap_base: u64,
    pub heap_len: u64,
    pub isolated: bool,
}

impl ModuleDomain {
    pub const EMPTY: Self = Self {
        id: DomainId::ZERO,
        root_table_phys: 0,
        image_base: 0,
        image_len: 0,
        stack_base: 0,
        stack_len: 0,
        ipc_base: 0,
        ipc_len: 0,
        heap_base: 0,
        heap_len: 0,
        isolated: false,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeTemplateSummary {
    pub template_id: NodeTemplateId,
    pub module: ModuleHandle,
    pub spawn_policy: SpawnPolicy,
    pub lane: ExecutionLaneClass,
    pub heap_quota: HeapQuota,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeInstanceSummary {
    pub instance_id: NodeInstanceId,
    pub template_id: NodeTemplateId,
    pub module: ModuleHandle,
    pub lane: ExecutionLaneClass,
    pub lifecycle: NodeInstanceLifecycle,
    pub ready_queued: bool,
    pub heap_quota: HeapQuota,
    pub heap_pages_used: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaimSummary {
    pub claim_id: ClaimId,
    pub resource_id: ResourceId,
    pub instance_id: NodeInstanceId,
    pub module: ModuleHandle,
    pub claim_policy: ClaimPolicy,
    pub preempt_policy: PreemptPolicy,
    pub epoch: LeaseEpoch,
    pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeapGrantSummary {
    pub module: ModuleHandle,
    pub instance_id: NodeInstanceId,
    pub base: u64,
    pub page_count: usize,
    pub writable: bool,
}

#[derive(Clone, Copy)]
enum ModuleSource {
    Empty,
    Descriptor(ModuleDescriptor),
}

impl ModuleSource {
    fn module_id(&self) -> ModuleId {
        match *self {
            Self::Descriptor(descriptor) => descriptor.module_id,
            Self::Empty => ModuleId::ZERO,
        }
    }

    fn fault_policy(&self) -> ModuleFaultPolicy {
        match *self {
            Self::Descriptor(descriptor) => descriptor.fault_policy,
            Self::Empty => ModuleFaultPolicy::Manual,
        }
    }

    /// Phase E.3 — what privilege ring the module's instances should
    /// dispatch at.  Empty/Kernel is the safe default; today no
    /// builtin sets `MODULE_FLAG_USER` and no ELF loader produces
    /// User-level images yet (B.4.6.x deferred).
    fn privilege(&self) -> gos_protocol::Privilege {
        match *self {
            Self::Descriptor(descriptor) => descriptor.privilege(),
            Self::Empty => gos_protocol::Privilege::Kernel,
        }
    }

    fn permissions(&self) -> &'static [PermissionSpec] {
        match *self {
            Self::Descriptor(descriptor) => descriptor.permissions,
            Self::Empty => &[],
        }
    }

    fn exports(&self) -> &'static [CapabilitySpec] {
        match *self {
            Self::Descriptor(descriptor) => descriptor.exports,
            Self::Empty => &[],
        }
    }

    fn imports(&self) -> &'static [ImportSpec] {
        match *self {
            Self::Descriptor(descriptor) => descriptor.imports,
            Self::Empty => &[],
        }
    }

    fn entry_point(&self) -> ModuleEntryPoint {
        match *self {
            Self::Descriptor(descriptor) => descriptor.entry,
            Self::Empty => ModuleEntryPoint::NONE,
        }
    }

    fn image_len(&self) -> u64 {
        match *self {
            Self::Descriptor(descriptor) => {
                let mut max_len = 0u64;
                let mut idx = 0usize;
                while idx < descriptor.segments.len() {
                    let segment = descriptor.segments[idx];
                    let end = segment.virt_addr.saturating_add(segment.mem_len);
                    if end > max_len {
                        max_len = end;
                    }
                    idx += 1;
                }
                if max_len == 0 {
                    DEFAULT_IMAGE_WINDOW
                } else {
                    max_len
                }
            }
            Self::Empty => DEFAULT_IMAGE_WINDOW,
        }
    }

    /// ADR-019 §五 Phase 1 step D — the raw ELF bytes `install_loaded_module`
    /// leased into `IMAGE_BYTES_POOL`, empty for every `Builtin` descriptor.
    fn image_bytes(&self) -> &'static [u8] {
        match *self {
            Self::Descriptor(descriptor) => descriptor.image_bytes,
            Self::Empty => &[],
        }
    }
}

#[cfg(all(feature = "kernel-vmm", not(any(test, feature = "host-testing"))))]
fn create_domain_root(
    image_base: u64,
    image_len: u64,
    stack_base: u64,
    stack_len: u64,
    ipc_base: u64,
    ipc_len: u64,
) -> Result<u64, SupervisorError> {
    unsafe {
        k_vmm::create_isolated_address_space(
            image_base,
            image_len,
            stack_base,
            stack_len,
            ipc_base,
            ipc_len,
        )
        .map_err(|_| SupervisorError::DomainCreateFailed)
    }
}

#[cfg(all(feature = "kernel-vmm", not(any(test, feature = "host-testing"))))]
fn destroy_domain_root(domain: ModuleDomain, heap_bytes_used: u64) -> Result<(), SupervisorError> {
    unsafe {
        k_vmm::destroy_isolated_address_space(
            domain.root_table_phys,
            domain.image_base,
            domain.image_len,
            domain.stack_base,
            domain.stack_len,
            domain.ipc_base,
            domain.ipc_len,
            domain.heap_base,
            heap_bytes_used,
        )
        .map_err(|_| SupervisorError::DomainTeardownFailed)
    }
}

#[cfg(any(test, feature = "host-testing"))]
fn destroy_domain_root(_domain: ModuleDomain, _heap_bytes_used: u64) -> Result<(), SupervisorError> {
    Ok(())
}

#[cfg(any(test, feature = "host-testing"))]
fn create_domain_root(
    _image_base: u64,
    _image_len: u64,
    _stack_base: u64,
    _stack_len: u64,
    _ipc_base: u64,
    _ipc_len: u64,
) -> Result<u64, SupervisorError> {
    static NEXT_ROOT: AtomicU64 = AtomicU64::new(0x1000);
    Ok(NEXT_ROOT.fetch_add(0x1000, Ordering::SeqCst))
}

#[cfg(not(any(feature = "kernel-vmm", test, feature = "host-testing")))]
fn create_domain_root(
    _image_base: u64,
    _image_len: u64,
    _stack_base: u64,
    _stack_len: u64,
    _ipc_base: u64,
    _ipc_len: u64,
) -> Result<u64, SupervisorError> {
    Err(SupervisorError::DomainCreateFailed)
}

/// ADR-019 §五 Phase 1 step D — max size of the *laid-out* image
/// (post `.bss` expansion, which can be larger than the raw ELF file
/// `MAX_LOADED_IMAGE_BYTES` bounds). Reused across calls -- `map_module`
/// runs strictly sequentially in this single-threaded kernel, so one
/// static scratch buffer is sound and avoids a second per-module pool
/// for data that's only needed transiently during this one mapping step
/// (unlike `image_bytes`/`segments`, which must outlive it).
#[cfg(all(feature = "kernel-vmm", not(any(test, feature = "host-testing"))))]
const MAX_LOADED_LAYOUT_BYTES: usize = 32 * 1024;

#[cfg(all(feature = "kernel-vmm", not(any(test, feature = "host-testing"))))]
static LAYOUT_SCRATCH: Mutex<[u8; MAX_LOADED_LAYOUT_BYTES]> = Mutex::new([0u8; MAX_LOADED_LAYOUT_BYTES]);

/// Lay out (relocating against the domain's real `image_base`, only now
/// known) and map a `Loaded`-format module's segments into its domain's
/// image window with correct per-segment R/W/X permissions, overriding
/// `create_domain_root`'s blanket mapping. No-op for `Builtin` sources
/// (`image_bytes` is empty) or if there is nothing to load.
#[cfg(all(feature = "kernel-vmm", not(any(test, feature = "host-testing"))))]
fn map_loaded_segments(domain: &ModuleDomain, image_bytes: &[u8]) -> Result<(), SupervisorError> {
    if image_bytes.is_empty() {
        return Ok(());
    }
    let mut scratch = LAYOUT_SCRATCH.lock();
    let loaded = gos_loader::gosmod::load_etdyn(image_bytes, &mut scratch[..], domain.image_base)
        .map_err(|_| SupervisorError::LoadedModuleLayoutFailed)?;
    unsafe {
        k_vmm::map_module_segments(
            domain.root_table_phys,
            domain.image_base,
            &scratch[..loaded.image_size as usize],
            loaded.segments(),
        )
        .map_err(|_| SupervisorError::LoadedModuleMapFailed)
    }
}

#[cfg(any(test, feature = "host-testing"))]
fn map_loaded_segments(_domain: &ModuleDomain, _image_bytes: &[u8]) -> Result<(), SupervisorError> {
    Ok(())
}

#[cfg(not(any(feature = "kernel-vmm", test, feature = "host-testing")))]
fn map_loaded_segments(_domain: &ModuleDomain, image_bytes: &[u8]) -> Result<(), SupervisorError> {
    if image_bytes.is_empty() {
        Ok(())
    } else {
        Err(SupervisorError::DomainCreateFailed)
    }
}

/// ADR-019 §五 Phase 1 step F — CoW-share `parent`'s image and stack
/// windows into `child` (both already point at the same virtual
/// addresses -- `fork_domain` built `child` that way on purpose, since
/// `k_vmm::fork_cow_range` keys its parent/child page lookups off one
/// shared `virt_base`). IPC and heap are deliberately not shared here:
/// IPC endpoints and heap grants are per-instance kernel objects the
/// child doesn't have yet (it has no instance at all -- see
/// `fork_module_domain`'s doc comment), not memory content that would
/// mean anything to copy.
#[cfg(all(feature = "kernel-vmm", not(any(test, feature = "host-testing"))))]
fn fork_cow_windows(parent: &ModuleDomain, child: &ModuleDomain) -> Result<(), SupervisorError> {
    unsafe {
        k_vmm::fork_cow_range(parent.root_table_phys, child.root_table_phys, parent.image_base, parent.image_len)
            .map_err(|_| SupervisorError::ForkCowShareFailed)?;
        k_vmm::fork_cow_range(parent.root_table_phys, child.root_table_phys, parent.stack_base, parent.stack_len)
            .map_err(|_| SupervisorError::ForkCowShareFailed)?;
    }
    Ok(())
}

#[cfg(any(test, feature = "host-testing"))]
fn fork_cow_windows(_parent: &ModuleDomain, _child: &ModuleDomain) -> Result<(), SupervisorError> {
    Ok(())
}

#[cfg(not(any(feature = "kernel-vmm", test, feature = "host-testing")))]
fn fork_cow_windows(_parent: &ModuleDomain, _child: &ModuleDomain) -> Result<(), SupervisorError> {
    Err(SupervisorError::ForkCowShareFailed)
}

#[cfg(all(feature = "kernel-vmm", not(any(test, feature = "host-testing"))))]
fn map_domain_heap_pages(
    root_table_phys: u64,
    base: u64,
    page_count: usize,
    writable: bool,
) -> Result<(), SupervisorError> {
    let mut flags = x86_64::structures::paging::PageTableFlags::PRESENT;
    if writable {
        flags |= x86_64::structures::paging::PageTableFlags::WRITABLE;
    }
    flags |= x86_64::structures::paging::PageTableFlags::NO_EXECUTE;
    unsafe {
        k_vmm::map_anonymous_window(root_table_phys, base, page_count as u64 * PAGE_BYTES, flags)
            .map_err(|_| SupervisorError::DomainCreateFailed)
    }
}

#[cfg(any(test, feature = "host-testing"))]
fn map_domain_heap_pages(
    _root_table_phys: u64,
    _base: u64,
    _page_count: usize,
    _writable: bool,
) -> Result<(), SupervisorError> {
    Ok(())
}

#[cfg(not(any(feature = "kernel-vmm", test, feature = "host-testing")))]
fn map_domain_heap_pages(
    _root_table_phys: u64,
    _base: u64,
    _page_count: usize,
    _writable: bool,
) -> Result<(), SupervisorError> {
    Ok(())
}

#[derive(Clone, Copy)]
struct ModuleRecord {
    occupied: bool,
    handle: ModuleHandle,
    source: ModuleSource,
    state: ModuleLifecycle,
    domain: ModuleDomain,
    queued_restart: bool,
    restart_generation: u32,
}

impl ModuleRecord {
    const EMPTY: Self = Self {
        occupied: false,
        handle: ModuleHandle::ZERO,
        source: ModuleSource::Empty,
        state: ModuleLifecycle::Stopped,
        domain: ModuleDomain::EMPTY,
        queued_restart: false,
        restart_generation: 0,
    };
}

#[derive(Clone, Copy)]
struct TemplateRecord {
    occupied: bool,
    id: NodeTemplateId,
    module: ModuleHandle,
    spawn_policy: SpawnPolicy,
    lane: ExecutionLaneClass,
    heap_quota: HeapQuota,
}

impl TemplateRecord {
    const EMPTY: Self = Self {
        occupied: false,
        id: NodeTemplateId::ZERO,
        module: ModuleHandle::ZERO,
        spawn_policy: SpawnPolicy::OnContention,
        lane: ExecutionLaneClass::Background,
        heap_quota: HeapQuota::EMPTY,
    };
}

#[derive(Clone, Copy)]
struct InstanceRecord {
    occupied: bool,
    id: NodeInstanceId,
    template_id: NodeTemplateId,
    module: ModuleHandle,
    lane: ExecutionLaneClass,
    lifecycle: NodeInstanceLifecycle,
    ready_queued: bool,
    heap_quota: HeapQuota,
    heap_pages_used: u32,
    heap_cursor_pages: u32,
    /// Phase E.1 — remaining ticks before this instance is asked to
    /// yield.  Decremented by `on_tick` while this instance is the
    /// currently-dispatching one; reset to `TIME_SLICE_DEFAULT_TICKS`
    /// when the runtime acknowledges a preempt (clear_preempt).
    time_slice_remaining: u32,
    /// Phase E.1 — set by on_tick when the budget hits zero, consumed
    /// by the runtime's post-dispatch check, cleared on acknowledge.
    preempt_requested: bool,
    /// Phase G.4 — bytes of GPU device memory currently charged to
    /// this instance.  Parallels `heap_pages_used` but in bytes
    /// because GPU buffer sizes are usually rounded to texel boundaries
    /// rather than 4 KiB pages.
    gpu_bytes_used: u64,
    /// Phase G.4 — quota cap; 0 means "no GPU access permitted".
    /// `template.gpu_bytes_quota` seeds this on instantiation.
    gpu_bytes_quota: u64,
}

/// Default time slice budget in PIT ticks (PIT runs at 120 Hz, so 12
/// ticks = ~100 ms).  A plugin that produces many short events can
/// still hold the CPU for ~100 ms before the supervisor asks it to
/// yield — comfortable for interactive shell, intolerable for runaway
/// loops.
pub const TIME_SLICE_DEFAULT_TICKS: u32 = 12;

impl InstanceRecord {
    const EMPTY: Self = Self {
        occupied: false,
        id: NodeInstanceId::ZERO,
        template_id: NodeTemplateId::ZERO,
        module: ModuleHandle::ZERO,
        lane: ExecutionLaneClass::Background,
        lifecycle: NodeInstanceLifecycle::Stopped,
        ready_queued: false,
        heap_quota: HeapQuota::EMPTY,
        heap_pages_used: 0,
        heap_cursor_pages: 0,
        time_slice_remaining: TIME_SLICE_DEFAULT_TICKS,
        preempt_requested: false,
        gpu_bytes_used: 0,
        gpu_bytes_quota: 0,
    };
}

#[derive(Clone, Copy)]
struct ResourceRecord {
    occupied: bool,
    id: ResourceId,
    current_epoch: LeaseEpoch,
}

impl ResourceRecord {
    const EMPTY: Self = Self {
        occupied: false,
        id: ResourceId::ZERO,
        current_epoch: LeaseEpoch::ZERO,
    };
}

#[derive(Clone, Copy)]
struct ClaimRecord {
    occupied: bool,
    id: ClaimId,
    resource: ResourceId,
    instance: NodeInstanceId,
    module: ModuleHandle,
    claim_policy: ClaimPolicy,
    preempt_policy: PreemptPolicy,
    epoch: LeaseEpoch,
    active: bool,
}

impl ClaimRecord {
    const EMPTY: Self = Self {
        occupied: false,
        id: ClaimId::ZERO,
        resource: ResourceId::ZERO,
        instance: NodeInstanceId::ZERO,
        module: ModuleHandle::ZERO,
        claim_policy: ClaimPolicy::Exclusive,
        preempt_policy: PreemptPolicy::Never,
        epoch: LeaseEpoch::ZERO,
        active: false,
    };
}

#[derive(Clone, Copy)]
struct RevocationRecord {
    occupied: bool,
    instance: NodeInstanceId,
    lease: ResourceLease,
}

impl RevocationRecord {
    const EMPTY: Self = Self {
        occupied: false,
        instance: NodeInstanceId::ZERO,
        lease: ResourceLease::EMPTY,
    };
}

#[derive(Clone, Copy)]
struct HeapGrantRecord {
    occupied: bool,
    module: ModuleHandle,
    instance: NodeInstanceId,
    base: u64,
    page_count: usize,
    writable: bool,
}

impl HeapGrantRecord {
    const EMPTY: Self = Self {
        occupied: false,
        module: ModuleHandle::ZERO,
        instance: NodeInstanceId::ZERO,
        base: 0,
        page_count: 0,
        writable: false,
    };
}

#[derive(Clone, Copy)]
struct CapabilityRecord {
    occupied: bool,
    token: CapabilityToken,
    provider: ModuleHandle,
    endpoint: EndpointId,
    spec: CapabilitySpec,
}

impl CapabilityRecord {
    const EMPTY: Self = Self {
        occupied: false,
        token: CapabilityToken::ZERO,
        provider: ModuleHandle::ZERO,
        endpoint: EndpointId::ZERO,
        spec: CapabilitySpec {
            namespace: "",
            name: "",
            version: 0,
        },
    };
}

#[derive(Clone, Copy)]
struct EndpointRecord {
    occupied: bool,
    id: EndpointId,
    owner: ModuleHandle,
    capability: CapabilityToken,
}

impl EndpointRecord {
    const EMPTY: Self = Self {
        occupied: false,
        id: EndpointId::ZERO,
        owner: ModuleHandle::ZERO,
        capability: CapabilityToken::ZERO,
    };
}

#[derive(Clone, Copy)]
struct SubscriptionRecord {
    occupied: bool,
    consumer_endpoint: EndpointId,
    provider_endpoint: EndpointId,
}

impl SubscriptionRecord {
    const EMPTY: Self = Self {
        occupied: false,
        consumer_endpoint: EndpointId::ZERO,
        provider_endpoint: EndpointId::ZERO,
    };
}

#[derive(Clone, Copy)]
struct QueuedMessage {
    occupied: bool,
    recipient: ModuleHandle,
    endpoint: EndpointId,
    message: ModuleMessage,
}

impl QueuedMessage {
    const EMPTY: Self = Self {
        occupied: false,
        recipient: ModuleHandle::ZERO,
        endpoint: EndpointId::ZERO,
        message: ModuleMessage::EMPTY,
    };
}

#[derive(Clone, Copy)]
struct InstanceQueue<const N: usize> {
    entries: [NodeInstanceId; N],
    head: usize,
    tail: usize,
    len: usize,
}

impl<const N: usize> InstanceQueue<N> {
    const fn new() -> Self {
        Self {
            entries: [NodeInstanceId::ZERO; N],
            head: 0,
            tail: 0,
            len: 0,
        }
    }

    fn push(&mut self, instance_id: NodeInstanceId) -> Result<(), SupervisorError> {
        if self.len == N {
            return Err(SupervisorError::QueueFull);
        }
        self.entries[self.head] = instance_id;
        self.head = (self.head + 1) % N;
        self.len += 1;
        Ok(())
    }

    fn pop(&mut self) -> Option<NodeInstanceId> {
        if self.len == 0 {
            return None;
        }
        let instance_id = self.entries[self.tail];
        self.entries[self.tail] = NodeInstanceId::ZERO;
        self.tail = (self.tail + 1) % N;
        self.len -= 1;
        Some(instance_id)
    }

    const fn len(&self) -> usize {
        self.len
    }
}

#[derive(Clone, Copy)]
struct ModuleQueue<const N: usize> {
    entries: [ModuleHandle; N],
    head: usize,
    tail: usize,
    len: usize,
}

impl<const N: usize> ModuleQueue<N> {
    const fn new() -> Self {
        Self {
            entries: [ModuleHandle::ZERO; N],
            head: 0,
            tail: 0,
            len: 0,
        }
    }

    fn push(&mut self, handle: ModuleHandle) -> Result<(), SupervisorError> {
        if self.len == N {
            return Err(SupervisorError::QueueFull);
        }
        self.entries[self.head] = handle;
        self.head = (self.head + 1) % N;
        self.len += 1;
        Ok(())
    }

    fn pop(&mut self) -> Option<ModuleHandle> {
        if self.len == 0 {
            return None;
        }
        let handle = self.entries[self.tail];
        self.entries[self.tail] = ModuleHandle::ZERO;
        self.tail = (self.tail + 1) % N;
        self.len -= 1;
        Some(handle)
    }

    const fn len(&self) -> usize {
        self.len
    }
}

struct Supervisor {
    boot_payload: u64,
    bootstrapped: bool,
    next_handle: u64,
    next_instance: u64,
    next_claim: u64,
    next_domain: u64,
    next_endpoint: u64,
    next_capability: u64,
    modules: [ModuleRecord; MAX_MODULES],
    templates: [TemplateRecord; MAX_TEMPLATES],
    instances: [InstanceRecord; MAX_INSTANCES],
    resources: [ResourceRecord; MAX_RESOURCES],
    claims: [ClaimRecord; MAX_CLAIMS],
    revocations: [RevocationRecord; MAX_REVOKES],
    heap_grants: [HeapGrantRecord; MAX_HEAP_GRANTS],
    capabilities: [CapabilityRecord; MAX_CAPABILITIES],
    endpoints: [EndpointRecord; MAX_ENDPOINTS],
    subscriptions: [SubscriptionRecord; MAX_SUBSCRIPTIONS],
    messages: [QueuedMessage; MAX_QUEUED_MESSAGES],
    ready_control: InstanceQueue<MAX_INSTANCES>,
    ready_io: InstanceQueue<MAX_INSTANCES>,
    ready_compute: InstanceQueue<MAX_INSTANCES>,
    ready_background: InstanceQueue<MAX_INSTANCES>,
    restart_queue: ModuleQueue<MAX_MODULES>,
    active_module: ModuleHandle,
    active_instance: NodeInstanceId,
}

impl Supervisor {
    const fn new() -> Self {
        Self {
            boot_payload: 0,
            bootstrapped: false,
            next_handle: 1,
            next_instance: 1,
            next_claim: 1,
            next_domain: 1,
            next_endpoint: 1,
            next_capability: 1,
            modules: [ModuleRecord::EMPTY; MAX_MODULES],
            templates: [TemplateRecord::EMPTY; MAX_TEMPLATES],
            instances: [InstanceRecord::EMPTY; MAX_INSTANCES],
            resources: [ResourceRecord::EMPTY; MAX_RESOURCES],
            claims: [ClaimRecord::EMPTY; MAX_CLAIMS],
            revocations: [RevocationRecord::EMPTY; MAX_REVOKES],
            heap_grants: [HeapGrantRecord::EMPTY; MAX_HEAP_GRANTS],
            capabilities: [CapabilityRecord::EMPTY; MAX_CAPABILITIES],
            endpoints: [EndpointRecord::EMPTY; MAX_ENDPOINTS],
            subscriptions: [SubscriptionRecord::EMPTY; MAX_SUBSCRIPTIONS],
            messages: [QueuedMessage::EMPTY; MAX_QUEUED_MESSAGES],
            ready_control: InstanceQueue::new(),
            ready_io: InstanceQueue::new(),
            ready_compute: InstanceQueue::new(),
            ready_background: InstanceQueue::new(),
            restart_queue: ModuleQueue::new(),
            active_module: ModuleHandle::ZERO,
            active_instance: NodeInstanceId::ZERO,
        }
    }

    fn reset(&mut self, boot_payload: u64) {
        *self = Self::new();
        self.boot_payload = boot_payload;
        self.bootstrapped = true;
        self.register_default_resources();
    }

    fn ensure_bootstrapped(&self) -> Result<(), SupervisorError> {
        if self.bootstrapped {
            Ok(())
        } else {
            Err(SupervisorError::NotBootstrapped)
        }
    }

    fn allocate_module_slot(&mut self) -> Result<usize, SupervisorError> {
        self.ensure_bootstrapped()?;
        self.modules
            .iter()
            .position(|record| !record.occupied)
            .ok_or(SupervisorError::ModuleTableFull)
    }

    fn find_module_slot(&self, handle: ModuleHandle) -> Result<usize, SupervisorError> {
        self.modules
            .iter()
            .position(|record| record.occupied && record.handle == handle)
            .ok_or(SupervisorError::ModuleNotFound)
    }

    fn contains_module_id(&self, module_id: ModuleId, exclude: ModuleHandle) -> bool {
        self.modules.iter().any(|record| {
            record.occupied
                && record.handle != exclude
                && record.source.module_id() == module_id
        })
    }

    fn find_module_by_module_id(&self, module_id: ModuleId) -> Option<ModuleHandle> {
        self.modules.iter().find_map(|record| {
            (record.occupied && record.source.module_id() == module_id).then_some(record.handle)
        })
    }

    fn register_default_resources(&mut self) {
        let _ = self.register_resource(RESOURCE_FRAME_ALLOC);
        let _ = self.register_resource(RESOURCE_PAGE_MAPPER);
        let _ = self.register_resource(RESOURCE_DISPLAY_CONSOLE);
        let _ = self.register_resource(RESOURCE_HEAP_SOURCE);
        let _ = self.register_resource(RESOURCE_GPU_ACCEL);
        // Phase F: persistence resources.  Claims succeed only after a
        // real BlockDevice / FileSystem provider is registered (F.1.x
        // / F.3.x); the supervisor simply tracks the claim slot today.
        let _ = self.register_resource(RESOURCE_BLOCK_DEVICE);
        let _ = self.register_resource(RESOURCE_FILE_HANDLE);
        // Phase G.3 / G.4: networking + GPU memory.  Same pattern —
        // capability slot exists today; real backend (smoltcp wrapper,
        // CUDA host bridge with GPU mem accounting) registers a
        // device vtable later.
        let _ = self.register_resource(RESOURCE_SOCKET);
        let _ = self.register_resource(RESOURCE_GPU_MEMORY);
    }

    fn register_resource(&mut self, resource_id: ResourceId) -> Result<(), SupervisorError> {
        if self
            .resources
            .iter()
            .any(|record| record.occupied && record.id == resource_id)
        {
            return Ok(());
        }
        let slot = self
            .resources
            .iter()
            .position(|record| !record.occupied)
            .ok_or(SupervisorError::ResourceTableFull)?;
        self.resources[slot] = ResourceRecord {
            occupied: true,
            id: resource_id,
            current_epoch: LeaseEpoch::ZERO,
        };
        Ok(())
    }

    fn find_template_slot(&self, template_id: NodeTemplateId) -> Result<usize, SupervisorError> {
        self.templates
            .iter()
            .position(|record| record.occupied && record.id == template_id)
            .ok_or(SupervisorError::TemplateNotFound)
    }

    fn find_instance_slot(&self, instance_id: NodeInstanceId) -> Result<usize, SupervisorError> {
        self.instances
            .iter()
            .position(|record| record.occupied && record.id == instance_id)
            .ok_or(SupervisorError::InstanceNotFound)
    }

    fn find_resource_slot(&self, resource_id: ResourceId) -> Result<usize, SupervisorError> {
        self.resources
            .iter()
            .position(|record| record.occupied && record.id == resource_id)
            .ok_or(SupervisorError::ResourceNotFound)
    }

    fn find_claim_slot(&self, claim_id: ClaimId) -> Result<usize, SupervisorError> {
        self.claims
            .iter()
            .position(|record| record.occupied && record.id == claim_id)
            .ok_or(SupervisorError::ClaimNotFound)
    }

    fn default_template_id_for_source(source: ModuleSource) -> NodeTemplateId {
        NodeTemplateId::new(source.module_id().0)
    }

    fn default_lane_for_source(source: ModuleSource) -> ExecutionLaneClass {
        let module_id = source.module_id();
        if module_id == ModuleId::from_ascii("K_SHELL")
            || module_id == ModuleId::from_ascii("K_CYPHER")
        {
            ExecutionLaneClass::Control
        } else if module_id == ModuleId::from_ascii("K_AI")
            || module_id == ModuleId::from_ascii("K_CUDA")
        {
            ExecutionLaneClass::Compute
        } else if module_id == ModuleId::from_ascii("K_VGA")
            || module_id == ModuleId::from_ascii("K_SERIAL")
            || module_id == ModuleId::from_ascii("K_IME")
            || module_id == ModuleId::from_ascii("K_NET")
            || module_id == ModuleId::from_ascii("K_MOUSE")
            || module_id == ModuleId::from_ascii("K_PS2")
            || module_id == ModuleId::from_ascii("K_PIC")
            || module_id == ModuleId::from_ascii("K_PIT")
        {
            ExecutionLaneClass::Io
        } else {
            ExecutionLaneClass::Background
        }
    }

    fn ready_queue_mut(&mut self, lane: ExecutionLaneClass) -> &mut InstanceQueue<MAX_INSTANCES> {
        match lane {
            ExecutionLaneClass::Control => &mut self.ready_control,
            ExecutionLaneClass::Io => &mut self.ready_io,
            ExecutionLaneClass::Compute => &mut self.ready_compute,
            ExecutionLaneClass::Background => &mut self.ready_background,
        }
    }

    fn pop_ready_queue(&mut self, lane: ExecutionLaneClass) -> Option<NodeInstanceId> {
        self.ready_queue_mut(lane).pop()
    }

    fn enqueue_ready_instance(&mut self, instance_id: NodeInstanceId) -> Result<(), SupervisorError> {
        let instance_slot = self.find_instance_slot(instance_id)?;
        if self.instances[instance_slot].ready_queued {
            return Ok(());
        }
        if matches!(
            self.instances[instance_slot].lifecycle,
            NodeInstanceLifecycle::Stopped | NodeInstanceLifecycle::Faulted | NodeInstanceLifecycle::Suspended
        ) {
            return Err(SupervisorError::InvalidState);
        }
        self.instances[instance_slot].lifecycle = NodeInstanceLifecycle::Ready;
        self.instances[instance_slot].ready_queued = true;
        let lane = self.instances[instance_slot].lane;
        self.ready_queue_mut(lane).push(instance_id)
    }

    fn dequeue_ready_instance(
        &mut self,
        preferred_lane: Option<ExecutionLaneClass>,
    ) -> Result<Option<NodeInstanceId>, SupervisorError> {
        self.ensure_bootstrapped()?;
        if let Some(lane) = preferred_lane {
            return Ok(self.dequeue_ready_from_lane(lane));
        }

        for lane in [
            ExecutionLaneClass::Control,
            ExecutionLaneClass::Io,
            ExecutionLaneClass::Compute,
            ExecutionLaneClass::Background,
        ] {
            if let Some(instance_id) = self.dequeue_ready_from_lane(lane) {
                return Ok(Some(instance_id));
            }
        }
        Ok(None)
    }

    fn dequeue_ready_from_lane(
        &mut self,
        lane: ExecutionLaneClass,
    ) -> Option<NodeInstanceId> {
        while let Some(instance_id) = self.pop_ready_queue(lane) {
            let Ok(instance_slot) = self.find_instance_slot(instance_id) else {
                continue;
            };
            if !self.instances[instance_slot].occupied
                || !self.instances[instance_slot].ready_queued
                || self.instances[instance_slot].lifecycle != NodeInstanceLifecycle::Ready
            {
                continue;
            }
            self.instances[instance_slot].ready_queued = false;
            self.instances[instance_slot].lifecycle = NodeInstanceLifecycle::Running;
            return Some(instance_id);
        }
        None
    }

    fn enqueue_restart_module(&mut self, handle: ModuleHandle) -> Result<(), SupervisorError> {
        let slot = self.find_module_slot(handle)?;
        if self.modules[slot].queued_restart {
            return Ok(());
        }
        self.modules[slot].queued_restart = true;
        self.restart_queue.push(handle)
    }

    /// Drain ready instances (in lane priority order) into the runtime
    /// ready queue, returning the number of instances dispatched.
    /// Each dispatched instance enqueues every node of its module so the
    /// next `gos_runtime::pump()` activates them.
    fn drain_ready_to_runtime(&mut self) -> usize {
        let mut dispatched = 0usize;
        while let Ok(Some(instance_id)) = self.dequeue_ready_instance(None) {
            let Ok(instance_slot) = self.find_instance_slot(instance_id) else {
                continue;
            };
            let module = self.instances[instance_slot].module;
            let Ok(module_slot) = self.find_module_slot(module) else {
                continue;
            };
            let plugin_id = PluginId(self.modules[module_slot].source.module_id().0);
            let _ = gos_runtime::enqueue_ready_for_plugin(plugin_id);
            dispatched += 1;
        }
        dispatched
    }

    fn process_next_restart(&mut self) -> Result<Option<ModuleHandle>, SupervisorError> {
        while let Some(handle) = self.restart_queue.pop() {
            let slot = self.find_module_slot(handle)?;
            self.modules[slot].queued_restart = false;
            match self.modules[slot].state {
                ModuleLifecycle::Running
                | ModuleLifecycle::Instantiated
                | ModuleLifecycle::Mapped => {
                    let _ = self.stop_module(handle);
                }
                ModuleLifecycle::Faulted => {
                    self.revoke_capabilities(handle);
                    self.drain_messages(handle);
                    self.teardown_module_instances(handle);
                    self.modules[slot].state = ModuleLifecycle::Stopped;
                }
                ModuleLifecycle::Stopped | ModuleLifecycle::Installed => {}
                _ => continue,
            }
            self.modules[slot].restart_generation =
                self.modules[slot].restart_generation.wrapping_add(1);
            // bring_up_module rolls the module atomically back to a
            // clean Faulted state on failure (no leaked instance/
            // domain/capabilities) and already emitted the Fault
            // control-plane event; apply_fault_policy decides what
            // happens next — another restart, degrade, or wait for an
            // operator — exactly as it would for a runtime fault.
            if let Err(err) = self.bring_up_module(handle) {
                let _ = self.apply_fault_policy(handle);
                return Err(err);
            }
            return Ok(Some(handle));
        }
        Ok(None)
    }

    fn register_default_template(
        &mut self,
        handle: ModuleHandle,
        source: ModuleSource,
    ) -> Result<NodeTemplateId, SupervisorError> {
        let template_id = Self::default_template_id_for_source(source);
        if self
            .templates
            .iter()
            .any(|record| record.occupied && record.id == template_id)
        {
            return Ok(template_id);
        }
        let slot = self
            .templates
            .iter()
            .position(|record| !record.occupied)
            .ok_or(SupervisorError::TemplateTableFull)?;
        self.templates[slot] = TemplateRecord {
            occupied: true,
            id: template_id,
            module: handle,
            spawn_policy: SpawnPolicy::OnContention,
            lane: Self::default_lane_for_source(source),
            heap_quota: DEFAULT_HEAP_QUOTA,
        };
        Ok(template_id)
    }

    fn template_for_module(&self, handle: ModuleHandle) -> Result<NodeTemplateId, SupervisorError> {
        self.templates
            .iter()
            .find(|record| record.occupied && record.module == handle)
            .map(|record| record.id)
            .ok_or(SupervisorError::TemplateNotFound)
    }

    fn primary_instance_for_module(&self, handle: ModuleHandle) -> Option<NodeInstanceId> {
        self.instances
            .iter()
            .find(|record| record.occupied && record.module == handle)
            .map(|record| record.id)
    }

    fn active_instance_for_module(&self, handle: ModuleHandle) -> Option<NodeInstanceId> {
        if self.active_module == handle && self.active_instance != NodeInstanceId::ZERO {
            return Some(self.active_instance);
        }
        self.primary_instance_for_module(handle)
    }

    fn allocate_endpoint(&mut self, owner: ModuleHandle, capability: CapabilityToken, label: [u8; 16]) -> Result<EndpointId, SupervisorError> {
        let slot = self
            .endpoints
            .iter()
            .position(|record| !record.occupied)
            .ok_or(SupervisorError::EndpointTableFull)?;
        let _ = label;
        let endpoint = EndpointId::new(self.next_endpoint);
        self.next_endpoint += 1;
        self.endpoints[slot] = EndpointRecord {
            occupied: true,
            id: endpoint,
            owner,
            capability,
        };
        Ok(endpoint)
    }

    fn allocate_capability(&mut self, owner: ModuleHandle, spec: CapabilitySpec, endpoint: EndpointId) -> Result<CapabilityToken, SupervisorError> {
        let slot = self
            .capabilities
            .iter()
            .position(|record| !record.occupied)
            .ok_or(SupervisorError::CapabilityTableFull)?;
        let token = CapabilityToken::new(self.next_capability);
        self.next_capability += 1;
        self.capabilities[slot] = CapabilityRecord {
            occupied: true,
            token,
            provider: owner,
            endpoint,
            spec,
        };
        Ok(token)
    }

    fn build_domain(&mut self, source: ModuleSource) -> Result<ModuleDomain, SupervisorError> {
        let domain_id = DomainId::new(self.next_domain);
        self.next_domain += 1;
        let base = DOMAIN_BASE + ((domain_id.0 - 1) * DOMAIN_STRIDE);
        let image_len = source.image_len();
        let image_base = base;
        // ADR-019 §五 Phase 1 -- round up to a page boundary before using
        // this to place the *next* window. Every pre-Phase-1 caller's
        // image_len came from DEFAULT_IMAGE_WINDOW (already page-sized),
        // so this rounding was always a no-op and the bug this closes
        // was never reachable: a Loaded module's image_len is a real
        // segment's raw byte size (e.g. 9), and map_anonymous_window's
        // Page::containing_address rounds the *mapped* window down to a
        // page boundary regardless -- leaving stack_base (and stack_top,
        // which enter_ring3 uses as the ring3 RSP) pointing a few bytes
        // past the actual mapped stack window's end, into unmapped
        // memory. Real symptom: a silent hang after a successful iretq
        // (confirmed via an inline pre-iretq serial marker -- ring3 was
        // genuinely entered, then presumably faulted immediately on
        // first stack touch with no valid TSS.RSP0 to handle it).
        const PAGE_SIZE: u64 = 0x1000;
        let image_len = (image_len + PAGE_SIZE - 1) & !(PAGE_SIZE - 1);
        let stack_base = image_base + image_len + 0x10_000;
        let ipc_base = stack_base + DEFAULT_STACK_WINDOW + 0x10_000;
        let heap_base = ipc_base + DEFAULT_IPC_WINDOW + 0x10_000;
        // ADR-019 §五 Phase 1 step D — a Loaded-format module gets its
        // image window populated later, per-segment, by
        // map_loaded_segments (once this domain's real image_base
        // exists). Passing the real image_len here would make this call
        // blanket-map the same pages map_loaded_segments then tries to
        // map_to again -- map_to fails on an already-mapped page, so
        // this MUST stay 0 for Loaded sources. Offset math above still
        // uses the (page-rounded) image_len so the domain's other
        // windows don't overlap the image space regardless of which
        // path populates it.
        let mapped_image_len = if matches!(source.entry_point(), ModuleEntryPoint::Loaded { .. }) {
            0
        } else {
            image_len
        };
        let root_table_phys = create_domain_root(
            image_base,
            mapped_image_len,
            stack_base,
            DEFAULT_STACK_WINDOW,
            ipc_base,
            DEFAULT_IPC_WINDOW,
        )?;
        Ok(ModuleDomain {
            id: domain_id,
            root_table_phys,
            image_base,
            image_len,
            stack_base,
            stack_len: DEFAULT_STACK_WINDOW,
            ipc_base,
            ipc_len: DEFAULT_IPC_WINDOW,
            heap_base,
            heap_len: DEFAULT_HEAP_WINDOW,
            isolated: true,
        })
    }

    /// ADR-019 §五 Phase 1 step F — clone `parent`'s domain for a forked
    /// child: a fresh page-table root (genuinely distinct `root_table_phys`,
    /// same as `build_domain` guarantees for every domain) at the SAME
    /// image/stack virtual addresses as `parent`. Reusing `parent`'s
    /// addresses isn't a shortcut -- it's required: `fork_cow_range` looks
    /// up the same `virt_base` against both the parent and child page-table
    /// roots, exactly like two real Unix processes running the same binary
    /// at the same conventional VA range while never sharing page tables.
    /// IPC gets a fresh window (see `fork_cow_windows`'s doc comment);
    /// `heap_base`/`heap_len` are copied through unchanged but nothing maps
    /// them here -- same as every other domain, heap pages are mapped
    /// on-demand by `request_pages`.
    fn fork_domain(&mut self, parent: &ModuleDomain) -> Result<ModuleDomain, SupervisorError> {
        let domain_id = DomainId::new(self.next_domain);
        self.next_domain += 1;
        let root_table_phys = create_domain_root(
            parent.image_base,
            0, // deferred -- fork_cow_windows populates this from parent
            parent.stack_base,
            0, // deferred -- fork_cow_windows populates this from parent
            parent.ipc_base,
            parent.ipc_len,
        )?;
        let child = ModuleDomain {
            id: domain_id,
            root_table_phys,
            image_base: parent.image_base,
            image_len: parent.image_len,
            stack_base: parent.stack_base,
            stack_len: parent.stack_len,
            ipc_base: parent.ipc_base,
            ipc_len: parent.ipc_len,
            heap_base: parent.heap_base,
            heap_len: parent.heap_len,
            isolated: true,
        };
        fork_cow_windows(parent, &child)?;
        Ok(child)
    }

    fn install_source(&mut self, source: ModuleSource) -> Result<ModuleHandle, SupervisorError> {
        let slot = self.allocate_module_slot()?;
        let handle = ModuleHandle::new(self.next_handle);
        self.next_handle += 1;
        self.modules[slot] = ModuleRecord {
            occupied: true,
            handle,
            source,
            state: ModuleLifecycle::Installed,
            domain: ModuleDomain::EMPTY,
            queued_restart: false,
            restart_generation: 0,
        };
        self.register_default_template(handle, source)?;
        Ok(handle)
    }

    fn install_descriptor(&mut self, descriptor: ModuleDescriptor) -> Result<ModuleHandle, SupervisorError> {
        // Phase G.2: signature gate.  Refuse to install modules that
        // fail the active SecurityPolicy check.  Default is
        // Permissive — every existing builtin (signature: None) keeps
        // installing.  Once kernel boot opts into RequireSigned /
        // Strict, unsigned/bad-signed modules surface as
        // ModuleRejected — same shape as a missing dependency.
        if gos_sign::verify_module(&descriptor).is_err() {
            return Err(SupervisorError::ModuleRejected);
        }
        self.install_source(ModuleSource::Descriptor(descriptor))
    }

    fn validate_module(&mut self, handle: ModuleHandle) -> Result<(), SupervisorError> {
        let slot = self.find_module_slot(handle)?;
        let state = self.modules[slot].state;
        let source = self.modules[slot].source;
        if !matches!(state, ModuleLifecycle::Installed | ModuleLifecycle::Stopped) {
            return Err(SupervisorError::InvalidState);
        }
        if let ModuleSource::Descriptor(descriptor) = source {
            // Mirrors gos_loader::validate_manifest's GOS_ABI_VERSION gate
            // (ADR-015): the vtable a module's entry point receives
            // (`ModuleAbiV1`/`MODULE_ABI_VERSION`) is a second, independent
            // ABI axis from the plugin-manifest one and was never checked
            // here — a module built against a future-major or newer-minor
            // host would install and run with a vtable shape it doesn't
            // understand instead of failing fast at validate time.
            if !abi_compatible(descriptor.abi_version, MODULE_ABI_VERSION) {
                return Err(SupervisorError::AbiVersionMismatch);
            }
            let mut dep_idx = 0usize;
            while dep_idx < descriptor.dependencies.len() {
                let dependency = descriptor.dependencies[dep_idx];
                if dependency.required && !self.contains_module_id(dependency.module_id, handle) {
                    return Err(SupervisorError::ModuleRejected);
                }
                dep_idx += 1;
            }
        }
        let _ = source.permissions();
        let _ = source.imports();
        self.modules[slot].state = ModuleLifecycle::Validated;
        Ok(())
    }

    fn map_module(&mut self, handle: ModuleHandle) -> Result<(), SupervisorError> {
        let slot = self.find_module_slot(handle)?;
        let source = self.modules[slot].source;
        if !matches!(self.modules[slot].state, ModuleLifecycle::Validated | ModuleLifecycle::Stopped) {
            return Err(SupervisorError::InvalidState);
        }
        if self.modules[slot].domain.root_table_phys == 0 {
            self.modules[slot].domain = self.build_domain(source)?;
            // ADR-019 §五 Phase 1 step D — a Loaded-format module's real
            // image_base only exists from this point on (the domain
            // above just claimed it); lay out + relocate + map with
            // correct per-segment permissions now, overriding
            // build_domain's blanket window mapping. Builtins take the
            // early-return no-op path (image_bytes is empty for them).
            map_loaded_segments(&self.modules[slot].domain, source.image_bytes())?;
        }
        self.modules[slot].state = ModuleLifecycle::Mapped;
        Ok(())
    }

    fn call_entry(
        &mut self,
        handle: ModuleHandle,
        instance_id: NodeInstanceId,
        entry_fn: Option<unsafe extern "C" fn(abi: *const ModuleAbiV1, handle: ModuleHandle, domain: DomainId) -> ModuleCallStatus>,
    ) -> Result<(), SupervisorError> {
        let slot = self.find_module_slot(handle)?;
        let domain = self.modules[slot].domain.id;
        let Some(callback) = entry_fn else {
            return Ok(());
        };
        let prev_module = self.active_module;
        let prev_instance = self.active_instance;
        self.active_module = handle;
        self.active_instance = instance_id;
        if instance_id != NodeInstanceId::ZERO {
            let instance_slot = self.find_instance_slot(instance_id)?;
            self.instances[instance_slot].lifecycle = NodeInstanceLifecycle::Running;
            self.instances[instance_slot].ready_queued = false;
        }
        ACTIVE_SUPERVISOR.store(self as *mut Supervisor, Ordering::SeqCst);
        let status = unsafe { callback(&MODULE_ABI_V1, handle, domain) };
        ACTIVE_SUPERVISOR.store(core::ptr::null_mut(), Ordering::SeqCst);
        if instance_id != NodeInstanceId::ZERO {
            let instance_slot = self.find_instance_slot(instance_id)?;
            if self.instances[instance_slot].occupied
                && self.instances[instance_slot].lifecycle == NodeInstanceLifecycle::Running
            {
                self.instances[instance_slot].lifecycle = NodeInstanceLifecycle::Ready;
            }
        }
        self.active_module = prev_module;
        self.active_instance = prev_instance;
        if matches!(status, ModuleCallStatus::Ok | ModuleCallStatus::Retry) {
            Ok(())
        } else {
            Err(SupervisorError::ModuleRejected)
        }
    }

    /// ADR-019 §五 item 5 — ring3 entry into a loaded ELF module's image.
    ///
    /// A first attempt at this duplicated `enter_ring3`'s naked-asm shape
    /// into this crate and hung on real QEMU boot before `iretq`, root
    /// cause never pinned down -- see the ADR's own §五 item 5 text for
    /// that full diagnostic trail before assuming this implementation is
    /// equivalent to it. This version does not duplicate any asm: it
    /// calls through `ring3_enter_domain`, which calls the kernel's
    /// unmodified, already-proven `enter_ring3` via a registered function
    /// pointer (`register_ring3_entry`, set once at boot by gos-kernel).
    /// `entry_offset` is relative to the module's domain `image_base`
    /// (see `ModuleEntryPoint::Loaded`'s own doc comment).
    fn enter_loaded_module(
        &mut self,
        handle: ModuleHandle,
        _instance_id: NodeInstanceId,
        entry_offset: u64,
    ) -> Result<(), SupervisorError> {
        let slot = self.find_module_slot(handle)?;
        let domain = self.modules[slot].domain;
        let entry_va = domain.image_base + entry_offset;
        let stack_top = domain.stack_base + domain.stack_len;
        unsafe { ring3_enter_domain(domain.root_table_phys, entry_va, stack_top) }
            .map_err(|_| SupervisorError::ModuleRejected)
    }

    fn instantiate_module(&mut self, handle: ModuleHandle) -> Result<(), SupervisorError> {
        let slot = self.find_module_slot(handle)?;
        if self.modules[slot].state != ModuleLifecycle::Mapped {
            return Err(SupervisorError::InvalidState);
        }
        let instance_id = self.ensure_primary_instance(handle)?;
        match self.modules[slot].source.entry_point() {
            ModuleEntryPoint::Native(entry) => {
                self.call_entry(handle, instance_id, entry.module_init)?;
            }
            // ADR-019 §五 item 5: a loaded ELF process has one ring3
            // entry point (start_module below), not separate lifecycle
            // callbacks -- module_init is a no-op for it.
            ModuleEntryPoint::Loaded { .. } => {}
        }
        self.modules[slot].state = ModuleLifecycle::Instantiated;
        Ok(())
    }

    fn publish_exports(&mut self, handle: ModuleHandle) -> Result<(), SupervisorError> {
        self.revoke_capabilities(handle);
        let slot = self.find_module_slot(handle)?;
        let exports = self.modules[slot].source.exports();
        for spec in exports {
            let label = fixed_bytes_16(spec.name);
            let endpoint = self.allocate_endpoint(handle, CapabilityToken::ZERO, label)?;
            let token = self.allocate_capability(handle, *spec, endpoint)?;
            if let Some(endpoint_slot) = self
                .endpoints
                .iter()
                .position(|record| record.occupied && record.id == endpoint)
            {
                self.endpoints[endpoint_slot].capability = token;
            }
        }
        Ok(())
    }

    fn start_module(&mut self, handle: ModuleHandle) -> Result<(), SupervisorError> {
        let slot = self.find_module_slot(handle)?;
        if !matches!(self.modules[slot].state, ModuleLifecycle::Instantiated | ModuleLifecycle::Stopped) {
            return Err(SupervisorError::InvalidState);
        }
        // Phase E.3 / ADR-019 §五 Phase 1 step E: the only combination
        // that's never meaningful is Native + User -- a compiled-in
        // Ring0 function pointer baked into the kernel binary has no
        // way to run at CPL3, so that pairing is still refused, same
        // shape as a missing dependency. A Loaded module (an ELF image
        // mapped into its own domain) is exactly what Privilege::User
        // exists for, and now has a real dispatch path
        // (enter_loaded_module -> ring3_enter_domain, see ADR-019
        // §五-5) -- it used to be rejected unconditionally only because
        // that path didn't exist yet.
        if self.modules[slot].source.privilege() == gos_protocol::Privilege::User
            && matches!(self.modules[slot].source.entry_point(), ModuleEntryPoint::Native(_))
        {
            return Err(SupervisorError::ModuleRejected);
        }
        if self.modules[slot].state == ModuleLifecycle::Stopped {
            self.validate_module(handle)?;
            self.map_module(handle)?;
            self.instantiate_module(handle)?;
        }
        let instance_id = self.ensure_primary_instance(handle)?;
        match self.modules[slot].source.entry_point() {
            ModuleEntryPoint::Native(entry) => {
                self.call_entry(handle, instance_id, entry.module_start)?;
            }
            // Unreachable today: the Privilege::User check above already
            // rejects every module that could carry a Loaded entry point
            // (see ModuleEntryPoint's doc comment). Wired ahead of that
            // gate lifting so the real dispatch is a drop-in, not a
            // redesign -- see ADR-019 §五 item 5 before implementing it.
            ModuleEntryPoint::Loaded { entry_offset } => {
                self.enter_loaded_module(handle, instance_id, entry_offset)?;
            }
        }
        let _ = self.enqueue_ready_instance(instance_id);
        self.publish_exports(handle)?;
        // Propagate instance identity into the runtime so dispatched
        // ExecutorContexts carry the active NodeInstanceId.  Plugins that
        // run multiple instances will overwrite per spawn — for now every
        // module owns one primary instance.
        let plugin_id = PluginId(self.modules[slot].source.module_id().0);
        let _ = gos_runtime::bind_plugin_instance(plugin_id, instance_id);
        self.modules[slot].state = ModuleLifecycle::Running;
        Ok(())
    }

    /// Frees a module's isolated domain (page tables + backing frames)
    /// and resets its `ModuleDomain` to `EMPTY`.  No-op if the module
    /// never got as far as `map_module`.  `heap_bytes_used` must cover
    /// only the heap pages actually demand-mapped via `request_pages` —
    /// the rest of the reserved heap window was never touched.
    fn unmap_domain(&mut self, handle: ModuleHandle, heap_bytes_used: u64) -> Result<(), SupervisorError> {
        let slot = self.find_module_slot(handle)?;
        let domain = self.modules[slot].domain;
        if domain.root_table_phys == 0 {
            return Ok(());
        }
        destroy_domain_root(domain, heap_bytes_used)?;
        self.modules[slot].domain = ModuleDomain::EMPTY;
        Ok(())
    }

    /// Atomically unwinds every side effect a module's bring-up pipeline
    /// (validate -> map -> instantiate -> start) may have produced,
    /// regardless of which stage it reached, and leaves the module
    /// `Faulted` — the same end state a runtime fault produces — with
    /// *no* committed resources left behind (unlike `degrade_module`,
    /// which keeps the domain mapped for a cheap restart, a rolled-back
    /// module's domain may never have finished construction, so it is
    /// always freed).  Existing recovery paths apply unchanged:
    /// `restart_module` / `process_next_restart` already know how to
    /// re-drive a `Faulted` module, and `ModuleFaultPolicy` still governs
    /// whether that happens automatically or waits for an operator.
    ///
    /// Each cleanup step is independently idempotent (filtering by
    /// `handle`/`instance_id`, so "nothing of mine was ever created" is
    /// just a fast no-op), which is what makes calling all of them
    /// unconditionally — instead of tracking exactly which stage failed
    /// — safe.
    fn rollback_module(&mut self, handle: ModuleHandle) -> Result<(), SupervisorError> {
        let mut heap_bytes_used: u64 = 0;
        for record in self.instances.iter() {
            if record.occupied && record.module == handle {
                heap_bytes_used = heap_bytes_used.max(record.heap_cursor_pages as u64 * PAGE_BYTES);
            }
        }
        self.revoke_capabilities(handle);
        self.drain_messages(handle);
        self.teardown_module_instances(handle);
        self.unmap_domain(handle, heap_bytes_used)?;
        let slot = self.find_module_slot(handle)?;
        self.modules[slot].state = ModuleLifecycle::Faulted;
        self.modules[slot].queued_restart = false;
        self.emit_fault_event(handle)?;
        Ok(())
    }

    /// Drives a single module through its full bring-up pipeline as one
    /// atomic unit: either every stage succeeds and the module ends up
    /// `Running`, or the first failing stage triggers `rollback_module`
    /// and the original error is returned with the module cleanly
    /// `Faulted` — never half-mapped, half-instantiated, or leaking a
    /// domain/instance/capability.
    ///
    /// This is what lets `realize_boot_modules` treat each plugin as an
    /// independent unit: one module's failure can't corrupt another's
    /// state, and a caller can retry a rolled-back module later without
    /// first hand-untangling whatever it left behind.
    fn bring_up_module(&mut self, handle: ModuleHandle) -> Result<(), SupervisorError> {
        let outcome = (|| {
            self.validate_module(handle)?;
            self.map_module(handle)?;
            self.instantiate_module(handle)?;
            self.start_module(handle)
        })();
        if let Err(err) = outcome {
            // Best-effort: if rollback itself fails (e.g. the domain
            // teardown faults), surface that failure instead of masking
            // it as the original error — a stuck half-torn-down domain
            // is a more urgent problem than the bring-up failure that
            // triggered it.
            self.rollback_module(handle)?;
            return Err(err);
        }
        Ok(())
    }

    fn disconnect_endpoints(&mut self, handle: ModuleHandle) {
        for idx in 0..self.subscriptions.len() {
            if !self.subscriptions[idx].occupied {
                continue;
            }
            let consumer_owned = self
                .endpoint_owner(self.subscriptions[idx].consumer_endpoint)
                .map(|owner| owner == handle)
                .unwrap_or(false);
            let provider_owned = self
                .endpoint_owner(self.subscriptions[idx].provider_endpoint)
                .map(|owner| owner == handle)
                .unwrap_or(false);
            if consumer_owned || provider_owned {
                self.subscriptions[idx] = SubscriptionRecord::EMPTY;
            }
        }

        for idx in 0..self.endpoints.len() {
            if self.endpoints[idx].occupied && self.endpoints[idx].owner == handle {
                self.endpoints[idx] = EndpointRecord::EMPTY;
            }
        }
    }

    fn revoke_capabilities(&mut self, handle: ModuleHandle) {
        for idx in 0..self.capabilities.len() {
            if self.capabilities[idx].occupied && self.capabilities[idx].provider == handle {
                self.capabilities[idx] = CapabilityRecord::EMPTY;
            }
        }
        self.disconnect_endpoints(handle);
    }

    fn drain_messages(&mut self, handle: ModuleHandle) {
        for idx in 0..self.messages.len() {
            if self.messages[idx].occupied && self.messages[idx].recipient == handle {
                self.messages[idx] = QueuedMessage::EMPTY;
            }
        }
    }

    fn stop_module(&mut self, handle: ModuleHandle) -> Result<(), SupervisorError> {
        let slot = self.find_module_slot(handle)?;
        if !matches!(
            self.modules[slot].state,
            ModuleLifecycle::Running | ModuleLifecycle::Instantiated | ModuleLifecycle::Mapped
        ) {
            return Err(SupervisorError::InvalidState);
        }
        let instance_id = self.primary_instance_for_module(handle).unwrap_or(NodeInstanceId::ZERO);
        if let ModuleEntryPoint::Native(entry) = self.modules[slot].source.entry_point() {
            self.call_entry(handle, instance_id, entry.module_stop)?;
        }
        // ModuleEntryPoint::Loaded: no module_stop callback (ADR-019's
        // POSIX-process model) -- teardown below (revoke/drain/unmap)
        // handles it uniformly regardless of image_format.
        self.modules[slot].state = ModuleLifecycle::Quiescing;
        self.revoke_capabilities(handle);
        self.drain_messages(handle);
        self.teardown_module_instances(handle);
        self.modules[slot].state = ModuleLifecycle::Stopped;
        Ok(())
    }

    fn restart_module(&mut self, handle: ModuleHandle) -> Result<(), SupervisorError> {
        self.enqueue_restart_module(handle)?;
        let _ = self.process_next_restart()?;
        Ok(())
    }

    /// Emit a Fault control-plane envelope so shell/observer can show the
    /// most recent fault subject + policy + restart count.  Shared by
    /// `fault_module` (runtime faults) and `rollback_module` (bring-up
    /// failures) so both surfaces the same way to operators.
    fn emit_fault_event(&self, handle: ModuleHandle) -> Result<(), SupervisorError> {
        let slot = self.find_module_slot(handle)?;
        let policy = self.modules[slot].source.fault_policy();
        let restart_count = self.modules[slot].restart_generation;
        let module_id = self.modules[slot].source.module_id();
        gos_runtime::with_runtime(|rt| {
            rt.emit_control_plane(
                ControlPlaneMessageKind::Fault,
                module_id.0,
                policy as u64,
                restart_count as u64,
            );
        });
        Ok(())
    }

    fn fault_module(&mut self, handle: ModuleHandle) -> Result<(), SupervisorError> {
        let slot = self.find_module_slot(handle)?;
        self.modules[slot].state = ModuleLifecycle::Faulted;
        self.emit_fault_event(handle)?;
        self.apply_fault_policy(handle)
    }

    /// Decide what happens to an already-`Faulted` module: give the
    /// restart policy another try (bounded by
    /// `MAX_RESTARTS_BEFORE_DEGRADE`), degrade permanently, or leave it
    /// for an operator.  Split out of `fault_module` so
    /// `process_next_restart` can re-apply the same policy after a
    /// `bring_up_module` retry fails, without emitting a second
    /// duplicate Fault control-plane event.
    fn apply_fault_policy(&mut self, handle: ModuleHandle) -> Result<(), SupervisorError> {
        let slot = self.find_module_slot(handle)?;
        let policy = self.modules[slot].source.fault_policy();
        let restart_count = self.modules[slot].restart_generation;
        match policy {
            ModuleFaultPolicy::Restart | ModuleFaultPolicy::RestartAlways => {
                if restart_count >= MAX_RESTARTS_BEFORE_DEGRADE {
                    // Tight fault loop — give up restarting and degrade.
                    self.degrade_module(handle)
                } else {
                    self.restart_module(handle)
                }
            }
            ModuleFaultPolicy::FaultKernelDegraded => self.degrade_module(handle),
            ModuleFaultPolicy::Manual => Ok(()),
        }
    }

    /// Real Degraded-mode path: revoke capabilities, drain queued
    /// messages, tear down live instances (which clears the runtime
    /// instance binding), and leave the module in Faulted state so
    /// future claims are rejected by `is_module_faulted`.
    fn degrade_module(&mut self, handle: ModuleHandle) -> Result<(), SupervisorError> {
        let slot = self.find_module_slot(handle)?;
        self.revoke_capabilities(handle);
        self.drain_messages(handle);
        self.teardown_module_instances(handle);
        // Stay in Faulted — `Manual` re-arming or `uninstall_module` can
        // recover it; in steady state the module produces no more work.
        self.modules[slot].state = ModuleLifecycle::Faulted;
        Ok(())
    }

    fn is_module_faulted(&self, handle: ModuleHandle) -> bool {
        self.find_module_slot(handle)
            .map(|slot| self.modules[slot].state == ModuleLifecycle::Faulted)
            .unwrap_or(true)
    }

    /// Operator-acknowledged "the root cause is fixed" action: zero a
    /// module's lifetime `restart_generation` so `apply_fault_policy` and
    /// `module_status_summaries`'s `degraded` flag stop counting restarts
    /// from before this point. Mirrors `systemctl reset-failed` — it does
    /// not change `ModuleLifecycle` or attempt to bring a `Faulted` module
    /// back up; `restart_module` is still needed for that. Without this,
    /// `MAX_RESTARTS_BEFORE_DEGRADE` is a one-way, lifetime-cumulative
    /// counter: a module that crashed 5 times months apart and has been
    /// stable ever since would still be permanently degraded by its 6th
    /// fault, indistinguishable from a module stuck in a tight crash loop.
    fn clear_restart_history(&mut self, handle: ModuleHandle) -> Result<(), SupervisorError> {
        let slot = self.find_module_slot(handle)?;
        self.modules[slot].restart_generation = 0;
        Ok(())
    }

    fn module_lifecycle(&self, handle: ModuleHandle) -> Result<ModuleLifecycle, SupervisorError> {
        let slot = self.find_module_slot(handle)?;
        Ok(self.modules[slot].state)
    }

    /// Fill `out` with a status summary for every occupied module slot,
    /// in slot order, and return how many were written. Caller-supplied
    /// buffer keeps this no_std/no-alloc; if `out` is shorter than the
    /// number of installed modules, only the first `out.len()` are
    /// written (matches the bring-up slot scan order, not insertion
    /// order).
    fn module_status_summaries(&self, out: &mut [ModuleStatusSummary]) -> usize {
        let mut written = 0;
        for record in self.modules.iter() {
            if written >= out.len() {
                break;
            }
            if !record.occupied {
                continue;
            }
            let degraded = record.state == ModuleLifecycle::Faulted
                && record.restart_generation >= MAX_RESTARTS_BEFORE_DEGRADE;
            out[written] = ModuleStatusSummary {
                handle: record.handle,
                module_id: record.source.module_id(),
                state: record.state,
                fault_policy: record.source.fault_policy(),
                restart_generation: record.restart_generation,
                degraded,
            };
            written += 1;
        }
        written
    }

    /// Fill `out` with a resource-usage summary for every occupied
    /// instance slot, in slot order, and return how many were written.
    /// Same caller-supplied-buffer shape as `module_status_summaries`,
    /// for the same no_std/no-alloc reason.
    fn instance_resource_summaries(&self, out: &mut [InstanceResourceSummary]) -> usize {
        let mut written = 0;
        for record in self.instances.iter() {
            if written >= out.len() {
                break;
            }
            if !record.occupied {
                continue;
            }
            out[written] = InstanceResourceSummary {
                instance_id: record.id,
                module: record.module,
                lifecycle: record.lifecycle,
                heap_pages_used: record.heap_pages_used,
                heap_pages_max: record.heap_quota.max_pages,
                gpu_bytes_used: record.gpu_bytes_used,
                gpu_bytes_max: record.gpu_bytes_quota,
            };
            written += 1;
        }
        written
    }

    fn uninstall_module(&mut self, handle: ModuleHandle) -> Result<(), SupervisorError> {
        let slot = self.find_module_slot(handle)?;
        let _ = self.stop_module(handle);
        self.modules[slot] = ModuleRecord::EMPTY;
        Ok(())
    }

    fn resolve_capability(&self, namespace: &str, name: &str) -> Option<CapabilityToken> {
        self.capabilities
            .iter()
            .find(|record| {
                record.occupied
                    && record.spec.namespace == namespace
                    && record.spec.name == name
            })
            .map(|record| record.token)
    }

    fn endpoint_owner(&self, endpoint: EndpointId) -> Option<ModuleHandle> {
        self.endpoints
            .iter()
            .find(|record| record.occupied && record.id == endpoint)
            .map(|record| record.owner)
    }

    fn endpoint_for_token(&self, token: CapabilityToken) -> Option<EndpointId> {
        self.capabilities
            .iter()
            .find(|record| record.occupied && record.token == token)
            .map(|record| record.endpoint)
    }

    fn open_endpoint(&mut self, module: ModuleHandle, label: &str) -> Result<EndpointId, SupervisorError> {
        let _ = self.find_module_slot(module)?;
        self.allocate_endpoint(module, CapabilityToken::ZERO, fixed_bytes_16(label))
    }

    fn ensure_primary_instance(&mut self, handle: ModuleHandle) -> Result<NodeInstanceId, SupervisorError> {
        if let Some(instance_id) = self.primary_instance_for_module(handle) {
            return Ok(instance_id);
        }
        let template_id = self.template_for_module(handle)?;
        self.spawn_instance(template_id)
    }

    fn spawn_instance(&mut self, template_id: NodeTemplateId) -> Result<NodeInstanceId, SupervisorError> {
        let template_slot = self.find_template_slot(template_id)?;
        let template = self.templates[template_slot];
        let module_slot = self.find_module_slot(template.module)?;
        if !self.modules[module_slot].occupied {
            return Err(SupervisorError::ModuleNotFound);
        }
        let slot = self
            .instances
            .iter()
            .position(|record| !record.occupied)
            .ok_or(SupervisorError::InstanceTableFull)?;
        let instance_id = NodeInstanceId::new(self.next_instance);
        self.next_instance += 1;
        self.instances[slot] = InstanceRecord {
            occupied: true,
            id: instance_id,
            template_id,
            module: template.module,
            lane: template.lane,
            lifecycle: NodeInstanceLifecycle::Ready,
            ready_queued: false,
            heap_quota: template.heap_quota,
            heap_pages_used: 0,
            heap_cursor_pages: 0,
            time_slice_remaining: TIME_SLICE_DEFAULT_TICKS,
            preempt_requested: false,
            gpu_bytes_used: 0,
            // G.4 first slice: GPU quota stays 0 until the kernel boot
            // path opts an instance in via `set_gpu_quota`.  Plugins
            // that don't claim RESOURCE_GPU_MEMORY never notice.
            gpu_bytes_quota: 0,
        };
        Ok(instance_id)
    }

    fn queue_revocation(&mut self, lease: ResourceLease) -> Result<(), SupervisorError> {
        let slot = self
            .revocations
            .iter()
            .position(|record| !record.occupied)
            .ok_or(SupervisorError::RevokeTableFull)?;
        self.revocations[slot] = RevocationRecord {
            occupied: true,
            instance: lease.instance_id,
            lease,
        };
        Ok(())
    }

    fn free_claim_slot(&mut self, slot: usize) -> ClaimRecord {
        let claim = self.claims[slot];
        self.claims[slot] = ClaimRecord::EMPTY;
        claim
    }

    fn release_claim_internal(&mut self, claim_id: ClaimId) -> Result<(), SupervisorError> {
        let slot = self.find_claim_slot(claim_id)?;
        let _ = self.free_claim_slot(slot);
        Ok(())
    }

    fn teardown_instance(&mut self, instance_id: NodeInstanceId) {
        for idx in 0..self.claims.len() {
            if self.claims[idx].occupied && self.claims[idx].instance == instance_id {
                self.claims[idx] = ClaimRecord::EMPTY;
            }
        }
        for idx in 0..self.revocations.len() {
            if self.revocations[idx].occupied && self.revocations[idx].instance == instance_id {
                self.revocations[idx] = RevocationRecord::EMPTY;
            }
        }
        for idx in 0..self.heap_grants.len() {
            if self.heap_grants[idx].occupied && self.heap_grants[idx].instance == instance_id {
                self.heap_grants[idx] = HeapGrantRecord::EMPTY;
            }
        }
        if let Ok(slot) = self.find_instance_slot(instance_id) {
            self.instances[slot] = InstanceRecord::EMPTY;
        }
    }

    fn teardown_module_instances(&mut self, handle: ModuleHandle) {
        let mut victims = [NodeInstanceId::ZERO; MAX_INSTANCES];
        let mut count = 0usize;
        for record in self.instances {
            if record.occupied && record.module == handle {
                victims[count] = record.id;
                count += 1;
            }
        }
        let mut idx = 0usize;
        while idx < count {
            self.teardown_instance(victims[idx]);
            idx += 1;
        }
        // Clear the runtime-side instance binding for this module's nodes
        // so any pending dispatches stop accounting against a destroyed
        // instance.  start_module re-binds on restart.
        if let Ok(slot) = self.find_module_slot(handle) {
            let plugin_id = PluginId(self.modules[slot].source.module_id().0);
            let _ = gos_runtime::bind_plugin_instance(plugin_id, NodeInstanceId::ZERO);
        }
    }

    fn claim_resource(
        &mut self,
        instance_id: NodeInstanceId,
        resource_id: ResourceId,
        claim_policy: ClaimPolicy,
        preempt_policy: PreemptPolicy,
    ) -> Result<ResourceLease, SupervisorError> {
        let instance_slot = self.find_instance_slot(instance_id)?;
        let module = self.instances[instance_slot].module;
        // Degraded modules may not acquire fresh resource leases — the
        // existing claim machinery handles in-flight leases via revoke.
        if self.is_module_faulted(module) {
            return Err(SupervisorError::ModuleRejected);
        }
        let resource_slot = self.find_resource_slot(resource_id)?;

        for record in self.claims {
            if record.occupied
                && record.active
                && record.instance == instance_id
                && record.resource == resource_id
            {
                return Ok(ResourceLease {
                    claim_id: record.id,
                    resource_id,
                    instance_id,
                    epoch: record.epoch,
                    claim_policy: record.claim_policy,
                    preempt_policy: record.preempt_policy,
                });
            }
        }

        let mut active_slots = [0usize; MAX_CLAIMS];
        let mut active_count = 0usize;
        let mut has_exclusive = false;
        for (idx, record) in self.claims.iter().enumerate() {
            if record.occupied && record.active && record.resource == resource_id {
                active_slots[active_count] = idx;
                active_count += 1;
                has_exclusive |= record.claim_policy == ClaimPolicy::Exclusive;
            }
        }

        let wants_shared = claim_policy == ClaimPolicy::Shared;
        let can_share = active_count > 0 && !has_exclusive && wants_shared;
        let may_preempt = matches!(preempt_policy, PreemptPolicy::Try | PreemptPolicy::Force);

        if active_count > 0 && !can_share && !may_preempt {
            self.instances[instance_slot].lifecycle = NodeInstanceLifecycle::WaitingClaim;
            self.instances[instance_slot].ready_queued = false;
            return Err(SupervisorError::ResourceBusy);
        }

        if active_count > 0 && !can_share && may_preempt {
            let mut idx = 0usize;
            while idx < active_count {
                let claim_slot = active_slots[idx];
                let claim = self.free_claim_slot(claim_slot);
                let _ = self.queue_revocation(ResourceLease {
                    claim_id: claim.id,
                    resource_id: claim.resource,
                    instance_id: claim.instance,
                    epoch: claim.epoch,
                    claim_policy: claim.claim_policy,
                    preempt_policy: claim.preempt_policy,
                });
                if let Ok(victim_slot) = self.find_instance_slot(claim.instance) {
                    self.instances[victim_slot].lifecycle = NodeInstanceLifecycle::Suspended;
                    self.instances[victim_slot].ready_queued = false;
                }
                idx += 1;
            }
        }

        let claim_slot = self
            .claims
            .iter()
            .position(|record| !record.occupied)
            .ok_or(SupervisorError::ClaimTableFull)?;
        let epoch = if can_share && self.resources[resource_slot].current_epoch != LeaseEpoch::ZERO {
            self.resources[resource_slot].current_epoch
        } else {
            let next_epoch = LeaseEpoch::new(self.resources[resource_slot].current_epoch.0 + 1);
            self.resources[resource_slot].current_epoch = next_epoch;
            next_epoch
        };
        let claim_id = ClaimId::new(self.next_claim);
        self.next_claim += 1;
        self.claims[claim_slot] = ClaimRecord {
            occupied: true,
            id: claim_id,
            resource: resource_id,
            instance: instance_id,
            module,
            claim_policy,
            preempt_policy,
            epoch,
            active: true,
        };
        let _ = self.enqueue_ready_instance(instance_id);
        Ok(ResourceLease {
            claim_id,
            resource_id,
            instance_id,
            epoch,
            claim_policy,
            preempt_policy,
        })
    }

    /// Charge `page_count` pages against an instance's heap quota.
    /// Returns `HeapQuotaExceeded` if the instance would exceed its limit.
    /// This is the accounting half of `request_pages` — it does not touch
    /// page tables, leaving the actual mapping/allocation to the caller's
    /// chosen backend (kernel slab allocator or domain-mapped frames).
    fn charge_heap(
        &mut self,
        instance_id: NodeInstanceId,
        page_count: u32,
    ) -> Result<(), SupervisorError> {
        let slot = self.find_instance_slot(instance_id)?;
        let module = self.instances[slot].module;
        // Degraded modules cannot acquire new heap pages.
        if self.is_module_faulted(module) {
            return Err(SupervisorError::ModuleRejected);
        }
        let projected = self.instances[slot].heap_pages_used.saturating_add(page_count);
        if projected > self.instances[slot].heap_quota.max_pages {
            return Err(SupervisorError::HeapQuotaExceeded);
        }
        self.instances[slot].heap_pages_used = projected;
        Ok(())
    }

    /// Reverse of `charge_heap` — credits pages back to the instance.
    fn credit_heap(&mut self, instance_id: NodeInstanceId, page_count: u32) {
        if let Ok(slot) = self.find_instance_slot(instance_id) {
            self.instances[slot].heap_pages_used = self.instances[slot]
                .heap_pages_used
                .saturating_sub(page_count);
        }
    }

    /// Phase G.4 — opt an instance into GPU memory accounting.  Until
    /// this is called, `charge_gpu_bytes` rejects any non-zero
    /// allocation (gpu_bytes_quota == 0 means "no GPU permitted").
    fn set_gpu_quota(
        &mut self,
        instance_id: NodeInstanceId,
        bytes: u64,
    ) -> Result<(), SupervisorError> {
        let slot = self.find_instance_slot(instance_id)?;
        self.instances[slot].gpu_bytes_quota = bytes;
        Ok(())
    }

    /// Phase G.4 — charge `bytes` of GPU memory against an instance's
    /// quota.  Same shape as `charge_heap` but in bytes; degraded
    /// modules and unbound instances are refused.
    fn charge_gpu_bytes(
        &mut self,
        instance_id: NodeInstanceId,
        bytes: u64,
    ) -> Result<(), SupervisorError> {
        let slot = self.find_instance_slot(instance_id)?;
        let module = self.instances[slot].module;
        if self.is_module_faulted(module) {
            return Err(SupervisorError::ModuleRejected);
        }
        let projected = self.instances[slot].gpu_bytes_used.saturating_add(bytes);
        if projected > self.instances[slot].gpu_bytes_quota {
            return Err(SupervisorError::HeapQuotaExceeded);
        }
        self.instances[slot].gpu_bytes_used = projected;
        Ok(())
    }

    fn credit_gpu_bytes(&mut self, instance_id: NodeInstanceId, bytes: u64) {
        if let Ok(slot) = self.find_instance_slot(instance_id) {
            self.instances[slot].gpu_bytes_used =
                self.instances[slot].gpu_bytes_used.saturating_sub(bytes);
        }
    }

    fn instance_gpu_usage(&self, instance_id: NodeInstanceId) -> Option<(u64, u64)> {
        let slot = self.find_instance_slot(instance_id).ok()?;
        Some((
            self.instances[slot].gpu_bytes_used,
            self.instances[slot].gpu_bytes_quota,
        ))
    }

    /// Phase E.1: tick handler.  Decrements the active instance's
    /// time-slice budget; when it hits zero, set `preempt_requested`
    /// so the runtime re-enqueues the instance after its current
    /// callback returns.
    fn on_tick(&mut self) {
        let Some(instance_id) = gos_runtime::dispatching_instance() else {
            return;
        };
        if instance_id == NodeInstanceId::ZERO {
            return;
        }
        let Ok(slot) = self.find_instance_slot(instance_id) else {
            return;
        };
        if self.instances[slot].preempt_requested {
            // Already flagged; nothing to do until runtime acks.
            return;
        }
        let remaining = self.instances[slot].time_slice_remaining;
        if remaining <= 1 {
            self.instances[slot].time_slice_remaining = 0;
            self.instances[slot].preempt_requested = true;
        } else {
            self.instances[slot].time_slice_remaining = remaining - 1;
        }
    }

    fn should_preempt(&self, instance_id: NodeInstanceId) -> bool {
        self.find_instance_slot(instance_id)
            .map(|slot| self.instances[slot].preempt_requested)
            .unwrap_or(false)
    }

    fn clear_preempt(&mut self, instance_id: NodeInstanceId) {
        if let Ok(slot) = self.find_instance_slot(instance_id) {
            self.instances[slot].preempt_requested = false;
            self.instances[slot].time_slice_remaining = TIME_SLICE_DEFAULT_TICKS;
        }
    }

    fn drain_revocation(&mut self, instance_id: NodeInstanceId) -> Option<ResourceLease> {
        let slot = self
            .revocations
            .iter()
            .position(|record| record.occupied && record.instance == instance_id)?;
        let lease = self.revocations[slot].lease;
        self.revocations[slot] = RevocationRecord::EMPTY;
        Some(lease)
    }

    fn request_pages(
        &mut self,
        module: ModuleHandle,
        page_count: usize,
        writable: bool,
    ) -> Result<u64, SupervisorError> {
        let instance_id = self
            .active_instance_for_module(module)
            .ok_or(SupervisorError::NoActiveInstance)?;
        let module_slot = self.find_module_slot(module)?;
        let instance_slot = self.find_instance_slot(instance_id)?;
        let domain = self.modules[module_slot].domain;
        if domain.root_table_phys == 0 || page_count == 0 {
            return Err(SupervisorError::InvalidState);
        }
        let projected = self.instances[instance_slot]
            .heap_pages_used
            .saturating_add(page_count as u32);
        if projected > self.instances[instance_slot].heap_quota.max_pages {
            return Err(SupervisorError::HeapQuotaExceeded);
        }
        let base = domain.heap_base
            + (self.instances[instance_slot].heap_cursor_pages as u64 * PAGE_BYTES);
        let byte_len = page_count as u64 * PAGE_BYTES;
        if base + byte_len > domain.heap_base + domain.heap_len {
            return Err(SupervisorError::HeapQuotaExceeded);
        }
        map_domain_heap_pages(domain.root_table_phys, base, page_count, writable)?;
        let grant_slot = self
            .heap_grants
            .iter()
            .position(|record| !record.occupied)
            .ok_or(SupervisorError::HeapGrantTableFull)?;
        self.heap_grants[grant_slot] = HeapGrantRecord {
            occupied: true,
            module,
            instance: instance_id,
            base,
            page_count,
            writable,
        };
        self.instances[instance_slot].heap_pages_used = projected;
        self.instances[instance_slot].heap_cursor_pages = self.instances[instance_slot]
            .heap_cursor_pages
            .saturating_add(page_count as u32);
        Ok(base)
    }

    fn free_pages(
        &mut self,
        module: ModuleHandle,
        base: u64,
        page_count: usize,
    ) -> Result<(), SupervisorError> {
        let slot = self
            .heap_grants
            .iter()
            .position(|record| {
                record.occupied
                    && record.module == module
                    && record.base == base
                    && record.page_count == page_count
            })
            .ok_or(SupervisorError::HeapGrantNotFound)?;
        let instance_id = self.heap_grants[slot].instance;
        if let Ok(instance_slot) = self.find_instance_slot(instance_id) {
            self.instances[instance_slot].heap_pages_used = self.instances[instance_slot]
                .heap_pages_used
                .saturating_sub(page_count as u32);
        }
        self.heap_grants[slot] = HeapGrantRecord::EMPTY;
        Ok(())
    }

    fn subscribe(&mut self, consumer_endpoint: EndpointId, provider_endpoint: EndpointId) -> Result<(), SupervisorError> {
        let consumer_ok = self.endpoints.iter().any(|record| record.occupied && record.id == consumer_endpoint);
        let provider_ok = self.endpoints.iter().any(|record| record.occupied && record.id == provider_endpoint);
        if !consumer_ok || !provider_ok {
            return Err(SupervisorError::EndpointNotFound);
        }
        let slot = self
            .subscriptions
            .iter()
            .position(|record| !record.occupied)
            .ok_or(SupervisorError::SubscriptionTableFull)?;
        self.subscriptions[slot] = SubscriptionRecord {
            occupied: true,
            consumer_endpoint,
            provider_endpoint,
        };
        Ok(())
    }

    fn post_message(&mut self, endpoint: EndpointId, message: ModuleMessage) -> Result<(), SupervisorError> {
        let recipient = self.endpoint_owner(endpoint).ok_or(SupervisorError::EndpointNotFound)?;
        let slot = self
            .messages
            .iter()
            .position(|queued| !queued.occupied)
            .ok_or(SupervisorError::QueueFull)?;
        let mut routed = message;
        routed.header.to = endpoint;
        self.messages[slot] = QueuedMessage {
            occupied: true,
            recipient,
            endpoint,
            message: routed,
        };
        Ok(())
    }

    fn receive_message(&mut self, module: ModuleHandle, endpoint: EndpointId) -> Result<ModuleMessage, SupervisorError> {
        let _ = self.find_module_slot(module)?;
        let slot = self
            .messages
            .iter()
            .position(|queued| queued.occupied && queued.recipient == module && queued.endpoint == endpoint)
            .ok_or(SupervisorError::EndpointNotFound)?;
        let message = self.messages[slot].message;
        self.messages[slot] = QueuedMessage::EMPTY;
        Ok(message)
    }

    fn realize_boot_modules(&mut self) -> Result<SupervisorBootReport, SupervisorError> {
        self.ensure_bootstrapped()?;
        let mut failed_modules = 0usize;
        for idx in 0..self.modules.len() {
            if !self.modules[idx].occupied {
                continue;
            }
            let handle = self.modules[idx].handle;
            if self.modules[idx].state == ModuleLifecycle::Installed {
                // Each module is its own atomic unit: bring_up_module
                // either commits it to Running or rolls it all the way
                // back to a clean Faulted state. Either way we move on
                // to the next module instead of letting one bad plugin
                // (missing dependency, signature rejection, a faulting
                // module_init, ...) abort boot for every other module.
                if self.bring_up_module(handle).is_err() {
                    failed_modules += 1;
                }
            }
        }
        // Defense-in-depth: after every module has been started, sweep
        // through the module table and reaffirm the runtime instance
        // binding for everything that ended up Running.  This makes the
        // post-realize invariant explicit ("every running module's nodes
        // have a non-zero NodeInstanceId") rather than relying on the
        // per-module bind in start_module.
        self.rebind_all_running_modules();
        let snapshot = self.snapshot();
        Ok(SupervisorBootReport {
            discovered_modules: snapshot.installed_modules,
            running_modules: snapshot.running_modules,
            isolated_domains: snapshot.isolated_domains,
            published_capabilities: snapshot.published_capabilities,
            failed_modules,
        })
    }

    fn rebind_all_running_modules(&self) {
        for record in self.modules.iter() {
            if !record.occupied || record.state != ModuleLifecycle::Running {
                continue;
            }
            let Some(instance_id) = self.primary_instance_for_module(record.handle) else {
                continue;
            };
            let plugin_id = PluginId(record.source.module_id().0);
            let _ = gos_runtime::bind_plugin_instance(plugin_id, instance_id);
        }
    }

    fn snapshot(&self) -> SupervisorSnapshot {
        SupervisorSnapshot {
            installed_modules: self.modules.iter().filter(|record| record.occupied).count(),
            registered_templates: self.templates.iter().filter(|record| record.occupied).count(),
            live_instances: self.instances.iter().filter(|record| record.occupied).count(),
            ready_instances: self
                .instances
                .iter()
                .filter(|record| record.occupied && record.ready_queued)
                .count(),
            waiting_instances: self
                .instances
                .iter()
                .filter(|record| {
                    record.occupied && record.lifecycle == NodeInstanceLifecycle::WaitingClaim
                })
                .count(),
            suspended_instances: self
                .instances
                .iter()
                .filter(|record| {
                    record.occupied && record.lifecycle == NodeInstanceLifecycle::Suspended
                })
                .count(),
            registered_resources: self.resources.iter().filter(|record| record.occupied).count(),
            active_claims: self
                .claims
                .iter()
                .filter(|record| record.occupied && record.active)
                .count(),
            pending_revocations: self.revocations.iter().filter(|record| record.occupied).count(),
            queued_restarts: self.restart_queue.len(),
            running_modules: self
                .modules
                .iter()
                .filter(|record| record.occupied && record.state == ModuleLifecycle::Running)
                .count(),
            isolated_domains: self
                .modules
                .iter()
                .filter(|record| record.occupied && record.domain.id != DomainId::ZERO)
                .count(),
            heap_grants: self.heap_grants.iter().filter(|record| record.occupied).count(),
            heap_pages_used: self
                .instances
                .iter()
                .filter(|record| record.occupied)
                .map(|record| record.heap_pages_used as usize)
                .sum(),
            published_capabilities: self.capabilities.iter().filter(|record| record.occupied).count(),
            endpoints: self.endpoints.iter().filter(|record| record.occupied).count(),
            queued_messages: self.messages.iter().filter(|record| record.occupied).count(),
            ready_control: self.ready_control.len(),
            ready_io: self.ready_io.len(),
            ready_compute: self.ready_compute.len(),
            ready_background: self.ready_background.len(),
        }
    }

    fn module_page(&self, offset: usize, out: &mut [ModuleInfo]) -> usize {
        let mut written = 0usize;
        let mut seen = 0usize;
        for record in self.modules.iter() {
            if !record.occupied {
                continue;
            }
            if seen < offset {
                seen += 1;
                continue;
            }
            if written >= out.len() {
                break;
            }
            let name = match record.source {
                ModuleSource::Descriptor(d) => d.name,
                ModuleSource::Empty => "<empty>",
            };
            out[written] = ModuleInfo {
                handle: record.handle,
                name,
                state: record.state,
                isolated: record.domain.isolated,
                restart_generation: record.restart_generation,
                queued_restart: record.queued_restart,
            };
            written += 1;
            seen += 1;
        }
        written
    }

    fn capability_page(&self, offset: usize, out: &mut [CapabilityInfo]) -> usize {
        let mut written = 0usize;
        let mut seen = 0usize;
        for record in self.capabilities.iter() {
            if !record.occupied {
                continue;
            }
            if seen < offset {
                seen += 1;
                continue;
            }
            if written >= out.len() {
                break;
            }
            out[written] = CapabilityInfo {
                token: record.token,
                provider: record.provider,
                namespace: record.spec.namespace,
                name: record.spec.name,
            };
            written += 1;
            seen += 1;
        }
        written
    }

    fn instance_page(&self, offset: usize, out: &mut [NodeInstanceSummary]) -> usize {
        let mut written = 0usize;
        let mut seen = 0usize;
        for record in self.instances.iter() {
            if !record.occupied {
                continue;
            }
            if seen < offset {
                seen += 1;
                continue;
            }
            if written >= out.len() {
                break;
            }
            out[written] = NodeInstanceSummary {
                instance_id: record.id,
                template_id: record.template_id,
                module: record.module,
                lane: record.lane,
                lifecycle: record.lifecycle,
                ready_queued: record.ready_queued,
                heap_quota: record.heap_quota,
                heap_pages_used: record.heap_pages_used,
            };
            written += 1;
            seen += 1;
        }
        written
    }
}

static SUPERVISOR: Mutex<Supervisor> = Mutex::new(Supervisor::new());
static ACTIVE_SUPERVISOR: AtomicPtr<Supervisor> = AtomicPtr::new(core::ptr::null_mut());

// ── V2.2 Rewrite Engine ──────────────────────────────────────────────────────
//
// A global `RewriteEngine` holds the set of active rewrite rules.  At the end
// of each `service_system_cycle` the engine evaluates every rule against the
// current graph topology via `RuntimeGraphView`, then applies each firing
// rule's mutation through `gos_runtime::apply_cypher_mutation` and emits a
// `RuleApplied` control-plane telemetry event.
//
// The engine is intentionally separate from `SUPERVISOR` so the two locks
// can be acquired independently — no deadlock risk from concurrent reads.

static REWRITE_ENGINE: Mutex<RewriteEngine> = Mutex::new(RewriteEngine::new());

// V2.3 epoch-diff render skip: track the graph_epoch seen at end of each
// service_system_cycle.  When the epoch is stable across cycles, no render
// signal needs to be posted — this is the infrastructure for "idle = 0 frames"
// (V2.3 Demo #2 pre-req).  Initialised to u64::MAX so the first cycle always
// sees a change and does NOT skip.
static LAST_RENDER_EPOCH: AtomicU64 = AtomicU64::new(u64::MAX);
/// Count of service_system_cycle calls where graph_epoch was unchanged.
static IDLE_CYCLE_COUNT: AtomicU64 = AtomicU64::new(0);
/// Peak dispatch-loop iteration depth across all service_system_cycle calls.
/// Lets operators see how far the system is from the MAX_CYCLE_ITERATIONS cap
/// (2048) without waiting for a CausalOverflow event.
static CAUSAL_DEPTH_MAX: AtomicU64 = AtomicU64::new(0);

/// Thin view adapter: bridges the `gos-rewrite::GraphView` trait to the
/// module-level `gos_runtime::*` public API so the engine can evaluate
/// structural predicates (node presence, edge existence, epoch) without
/// holding the runtime lock across the full rule-sweep.
struct RuntimeGraphView;

impl GraphView for RuntimeGraphView {
    fn node_exists(&self, id: NodeId) -> bool {
        gos_runtime::node_exists_by_id(id)
    }

    fn edge_exists(&self, from: NodeId, to: NodeId, kind: ReceptiveEdgeKind) -> bool {
        gos_runtime::edge_exists_by_kind(from, to, kind)
    }

    fn epoch(&self) -> u64 {
        gos_runtime::graph_epoch()
    }

    fn snapshot(&self) -> GraphSnapshot {
        gos_runtime::snapshot()
    }
}

fn with_supervisor<R>(f: impl FnOnce(&Supervisor) -> R) -> R {
    let active = ACTIVE_SUPERVISOR.load(Ordering::SeqCst);
    if !active.is_null() {
        return unsafe { f(&*active) };
    }
    let guard = SUPERVISOR.lock();
    f(&guard)
}

fn with_supervisor_mut<R>(f: impl FnOnce(&mut Supervisor) -> R) -> R {
    let active = ACTIVE_SUPERVISOR.load(Ordering::SeqCst);
    if !active.is_null() {
        return unsafe { f(&mut *active) };
    }
    let mut guard = SUPERVISOR.lock();
    f(&mut guard)
}

unsafe extern "C" fn abi_log(_module: ModuleHandle, _level: u8, _bytes: *const u8, _len: usize) -> ModuleCallStatus {
    ModuleCallStatus::Ok
}

unsafe extern "C" fn abi_send_message(
    _module: ModuleHandle,
    endpoint: EndpointId,
    message: *const ModuleMessage,
) -> ModuleCallStatus {
    if message.is_null() {
        return ModuleCallStatus::Fault;
    }
    match with_supervisor_mut(|supervisor| supervisor.post_message(endpoint, unsafe { *message })) {
        Ok(()) => ModuleCallStatus::Ok,
        Err(SupervisorError::QueueFull) => ModuleCallStatus::Retry,
        Err(SupervisorError::EndpointNotFound) => ModuleCallStatus::Denied,
        Err(_) => ModuleCallStatus::Fault,
    }
}

unsafe extern "C" fn abi_receive_message(
    module: ModuleHandle,
    endpoint: EndpointId,
    out: *mut ModuleMessage,
) -> ModuleCallStatus {
    if out.is_null() {
        return ModuleCallStatus::Fault;
    }
    match with_supervisor_mut(|supervisor| supervisor.receive_message(module, endpoint)) {
        Ok(message) => {
            unsafe { *out = message; }
            ModuleCallStatus::Ok
        }
        Err(SupervisorError::EndpointNotFound) => ModuleCallStatus::Retry,
        Err(_) => ModuleCallStatus::Fault,
    }
}

unsafe extern "C" fn abi_resolve_capability(
    _module: ModuleHandle,
    namespace: *const u8,
    namespace_len: usize,
    name: *const u8,
    name_len: usize,
    out: *mut CapabilityToken,
) -> ModuleCallStatus {
    if namespace.is_null() || name.is_null() || out.is_null() {
        return ModuleCallStatus::Fault;
    }
    let namespace = unsafe { core::slice::from_raw_parts(namespace, namespace_len) };
    let name = unsafe { core::slice::from_raw_parts(name, name_len) };
    let Ok(namespace) = core::str::from_utf8(namespace) else {
        return ModuleCallStatus::Denied;
    };
    let Ok(name) = core::str::from_utf8(name) else {
        return ModuleCallStatus::Denied;
    };
    match with_supervisor(|supervisor| supervisor.resolve_capability(namespace, name)) {
        Some(token) => {
            unsafe { *out = token; }
            ModuleCallStatus::Ok
        }
        None => ModuleCallStatus::Retry,
    }
}

unsafe extern "C" fn abi_open_endpoint(
    module: ModuleHandle,
    label: *const u8,
    label_len: usize,
    out: *mut EndpointId,
) -> ModuleCallStatus {
    if label.is_null() || out.is_null() {
        return ModuleCallStatus::Fault;
    }
    let label = unsafe { core::slice::from_raw_parts(label, label_len) };
    let Ok(label) = core::str::from_utf8(label) else {
        return ModuleCallStatus::Denied;
    };
    match with_supervisor_mut(|supervisor| supervisor.open_endpoint(module, label)) {
        Ok(endpoint) => {
            unsafe { *out = endpoint; }
            ModuleCallStatus::Ok
        }
        Err(SupervisorError::ModuleNotFound) => ModuleCallStatus::Denied,
        Err(SupervisorError::EndpointTableFull) => ModuleCallStatus::Retry,
        Err(_) => ModuleCallStatus::Fault,
    }
}

unsafe extern "C" fn abi_request_pages(
    module: ModuleHandle,
    page_count: usize,
    writable: u8,
    out_base: *mut u64,
) -> ModuleCallStatus {
    if out_base.is_null() {
        return ModuleCallStatus::Fault;
    }
    match with_supervisor_mut(|supervisor| {
        supervisor.request_pages(module, page_count, writable != 0)
    }) {
        Ok(base) => {
            unsafe { *out_base = base; }
            ModuleCallStatus::Ok
        }
        Err(SupervisorError::HeapQuotaExceeded) => ModuleCallStatus::Denied,
        Err(SupervisorError::NoActiveInstance | SupervisorError::InvalidState) => {
            ModuleCallStatus::Denied
        }
        Err(_) => ModuleCallStatus::Fault,
    }
}

unsafe extern "C" fn abi_free_pages(
    module: ModuleHandle,
    base: u64,
    page_count: usize,
) -> ModuleCallStatus {
    match with_supervisor_mut(|supervisor| supervisor.free_pages(module, base, page_count)) {
        Ok(()) => ModuleCallStatus::Ok,
        Err(SupervisorError::HeapGrantNotFound) => ModuleCallStatus::Denied,
        Err(_) => ModuleCallStatus::Fault,
    }
}

unsafe extern "C" fn abi_current_instance(
    module: ModuleHandle,
    out: *mut NodeInstanceId,
) -> ModuleCallStatus {
    if out.is_null() {
        return ModuleCallStatus::Fault;
    }
    match with_supervisor(|supervisor| supervisor.active_instance_for_module(module)) {
        Some(instance_id) => {
            unsafe { *out = instance_id; }
            ModuleCallStatus::Ok
        }
        None => ModuleCallStatus::Denied,
    }
}

unsafe extern "C" fn abi_claim_resource(
    module: ModuleHandle,
    resource: ResourceId,
    claim_policy: ClaimPolicy,
    preempt_policy: PreemptPolicy,
    out_claim: *mut ClaimId,
    out_epoch: *mut LeaseEpoch,
) -> ModuleCallStatus {
    if out_claim.is_null() || out_epoch.is_null() {
        return ModuleCallStatus::Fault;
    }
    let Some(instance_id) = with_supervisor(|supervisor| supervisor.active_instance_for_module(module)) else {
        return ModuleCallStatus::Denied;
    };
    match with_supervisor_mut(|supervisor| {
        supervisor.claim_resource(instance_id, resource, claim_policy, preempt_policy)
    }) {
        Ok(lease) => {
            unsafe {
                *out_claim = lease.claim_id;
                *out_epoch = lease.epoch;
            }
            ModuleCallStatus::Ok
        }
        Err(SupervisorError::ResourceBusy) => ModuleCallStatus::Retry,
        Err(SupervisorError::ResourceNotFound | SupervisorError::InstanceNotFound) => {
            ModuleCallStatus::Denied
        }
        Err(_) => ModuleCallStatus::Fault,
    }
}

unsafe extern "C" fn abi_release_claim(
    _module: ModuleHandle,
    claim: ClaimId,
) -> ModuleCallStatus {
    match with_supervisor_mut(|supervisor| supervisor.release_claim_internal(claim)) {
        Ok(()) => ModuleCallStatus::Ok,
        Err(SupervisorError::ClaimNotFound) => ModuleCallStatus::Denied,
        Err(_) => ModuleCallStatus::Fault,
    }
}

unsafe extern "C" fn abi_subscribe_interrupt(
    _module: ModuleHandle,
    _irq: u8,
    _endpoint: EndpointId,
) -> ModuleCallStatus {
    ModuleCallStatus::Unsupported
}

unsafe extern "C" fn abi_register_lifecycle(
    _module: ModuleHandle,
    _endpoint: EndpointId,
) -> ModuleCallStatus {
    ModuleCallStatus::Ok
}

static MODULE_ABI_V1: ModuleAbiV1 = ModuleAbiV1 {
    abi_version: MODULE_ABI_VERSION,
    log: Some(abi_log),
    send_message: Some(abi_send_message),
    receive_message: Some(abi_receive_message),
    resolve_capability: Some(abi_resolve_capability),
    open_endpoint: Some(abi_open_endpoint),
    request_pages: Some(abi_request_pages),
    free_pages: Some(abi_free_pages),
    current_instance: Some(abi_current_instance),
    claim_resource: Some(abi_claim_resource),
    release_claim: Some(abi_release_claim),
    subscribe_interrupt: Some(abi_subscribe_interrupt),
    register_lifecycle: Some(abi_register_lifecycle),
};

pub fn abi() -> &'static ModuleAbiV1 {
    &MODULE_ABI_V1
}

pub fn bootstrap(boot_payload: u64) {
    SUPERVISOR.lock().reset(boot_payload);
    // Wire heap quota enforcement into the runtime ABI.  Once installed,
    // every plugin call to `ctx.abi.alloc_pages` is gated on the calling
    // instance's HeapQuota.
    gos_runtime::install_heap_accounting(gos_runtime::HeapAccounting {
        charge: heap_accounting_charge,
        credit: heap_accounting_credit,
    });
    // Phase B.4.3: install the CPU-fault dispatch hook so k-idt's trap
    // normalizer can attribute hardware exceptions (PF/GP/SS) to the
    // running instance and apply ModuleFaultPolicy.
    gos_runtime::install_fault_dispatch(gos_runtime::FaultDispatch {
        fault: fault_dispatch,
    });
    // Phase B.4.4: install the CR3 trampoline so every native dispatch
    // is bracketed by a domain switch.  Currently short-circuits when
    // the target root_table_phys equals the live CR3 (every builtin
    // until ELF loader ships); the API surface + counter are in place
    // so B.4.6 / external modules will start switching automatically.
    gos_runtime::install_domain_switch(gos_runtime::DomainSwitch {
        enter: trampoline_enter,
        leave: trampoline_leave,
    });
    // Phase E.1: install the preemption scheduler so the PIT tick path
    // can ask the supervisor "should this instance yield now?".
    gos_runtime::install_scheduler(gos_runtime::Scheduler {
        on_tick: scheduler_on_tick,
        should_preempt: scheduler_should_preempt,
        clear_preempt: scheduler_clear_preempt,
    });
}

unsafe extern "C" fn scheduler_on_tick() {
    SUPERVISOR.lock().on_tick();
}

unsafe extern "C" fn scheduler_should_preempt(instance_id: NodeInstanceId) -> bool {
    SUPERVISOR.lock().should_preempt(instance_id)
}

unsafe extern "C" fn scheduler_clear_preempt(instance_id: NodeInstanceId) {
    SUPERVISOR.lock().clear_preempt(instance_id);
}

unsafe extern "C" fn heap_accounting_charge(
    instance_id: NodeInstanceId,
    page_count: u32,
) -> i32 {
    match SUPERVISOR.lock().charge_heap(instance_id, page_count) {
        Ok(()) => 0,
        Err(_) => -1,
    }
}

unsafe extern "C" fn heap_accounting_credit(
    instance_id: NodeInstanceId,
    page_count: u32,
) {
    SUPERVISOR.lock().credit_heap(instance_id, page_count);
}

/// Hook invoked by the trap normalizer when a CPU exception fires
/// inside a native dispatch.  Resolves instance -> module and applies
/// the module's ModuleFaultPolicy via fault_module — same path as a
/// runtime-level ExecStatus::Fault.
unsafe extern "C" fn fault_dispatch(instance_id: NodeInstanceId) {
    if instance_id == NodeInstanceId::ZERO {
        return;
    }
    let handle = {
        let guard = SUPERVISOR.lock();
        let Ok(slot) = guard.find_instance_slot(instance_id) else {
            return;
        };
        guard.instances[slot].module
    };
    let _ = SUPERVISOR.lock().fault_module(handle);
}

/// Phase B.4.4: switch CR3 into the domain owning `instance_id`.
///
/// Returns the saved CR3 (encoded as u64) so a paired `trampoline_leave`
/// can restore it.  Short-circuits when the target's root_table_phys is
/// zero or already equals the live CR3 — every builtin module today
/// has a non-zero root (B.4.1) but shares the kernel CR3 because no
/// ELF loader has rebased their image, so the no-op branch dominates.
unsafe extern "C" fn trampoline_enter(instance_id: NodeInstanceId) -> u64 {
    if instance_id == NodeInstanceId::ZERO {
        return 0;
    }
    let target_root = {
        let guard = SUPERVISOR.lock();
        let Ok(inst_slot) = guard.find_instance_slot(instance_id) else {
            return 0;
        };
        let module = guard.instances[inst_slot].module;
        let Ok(mod_slot) = guard.find_module_slot(module) else {
            return 0;
        };
        guard.modules[mod_slot].domain.root_table_phys
    };
    cr3_switch_into(target_root)
}

unsafe extern "C" fn trampoline_leave(token: u64) {
    cr3_restore(token);
}

/// ADR-019 §五-1 verification counter (temporary): counts real
/// `Cr3::write_raw` calls inside `cr3_switch_into`, distinct from
/// `gos_runtime::domain_switch_count()` which counts every bracket
/// invocation regardless of whether the target/current CR3 short-circuit
/// checks skipped the actual hardware write. Lets a one-time boot log
/// confirm the switch genuinely fired rather than silently no-op'ing.
#[cfg(all(feature = "kernel-vmm", not(any(test, feature = "host-testing"))))]
static REAL_CR3_SWITCH_COUNT: AtomicU64 = AtomicU64::new(0);

#[cfg(all(feature = "kernel-vmm", not(any(test, feature = "host-testing"))))]
pub fn real_cr3_switch_count() -> u64 {
    REAL_CR3_SWITCH_COUNT.load(Ordering::Relaxed)
}

#[cfg(all(feature = "kernel-vmm", not(any(test, feature = "host-testing"))))]
unsafe fn cr3_switch_into(target_root: u64) -> u64 {
    // Phase B.4.4 trampoline — real CR3 switch as of ADR-019 §五-1.
    //
    //   Two preconditions had to land first: (1) the kernel image itself
    //   now links at the high half (0xffffffff80000000, see
    //   x86_64-gos-kernel.json's code-model=kernel + the --image-base
    //   link-arg), and (2) k_vmm::create_isolated_address_space clones
    //   the ENTIRE active PML4 into every domain root, not just
    //   256..512 — a boot-time diagnostic found the bootloader's own
    //   dynamic mappings (kernel stack, phys_offset window, BootInfo)
    //   land at low PML4 indices (observed: 2/4/6), which a
    //   high-half-only clone would have left unmapped, faulting on the
    //   very next stack access after this function's own `mov cr3`.
    //
    //   With both fixed, every domain root carries the same kernel
    //   .text/.stack/.phys-window mappings the live boot root has, plus
    //   its own private image/stack/ipc window at a PML4 slot
    //   (DOMAIN_BASE) chosen to never collide with the kernel's own
    //   live mappings — so the switch is safe for native (still
    //   kernel-code) dispatch today, and is the same mechanism ELF
    //   user-mode plugins (Phase G.1.x) will ride once they have real
    //   per-domain images to switch *into*.
    use x86_64::registers::control::Cr3;
    use x86_64::structures::paging::PhysFrame;
    use x86_64::PhysAddr;

    if target_root == 0 {
        return 0;
    }
    let (current_frame, current_flags) = Cr3::read_raw();
    let current_phys = current_frame.start_address().as_u64();
    if current_phys == target_root {
        return 0;
    }
    let Ok(new_frame) = PhysFrame::from_start_address(PhysAddr::new(target_root)) else {
        return 0;
    };
    let token = current_phys | (current_flags as u64);
    REAL_CR3_SWITCH_COUNT.fetch_add(1, Ordering::Relaxed);
    unsafe { Cr3::write_raw(new_frame, current_flags); }
    token
}

#[cfg(all(feature = "kernel-vmm", not(any(test, feature = "host-testing"))))]
unsafe fn cr3_restore(token: u64) {
    // Counterpart to cr3_switch_into. `token` is 0 exactly when enter()
    // short-circuited (no switch happened), so this stays a no-op then.
    use x86_64::registers::control::Cr3;
    use x86_64::structures::paging::PhysFrame;
    use x86_64::PhysAddr;

    if token == 0 {
        return;
    }
    let phys = token & 0x000F_FFFF_FFFF_F000;
    let flags = (token & 0xFFF) as u16;
    let Ok(frame) = PhysFrame::from_start_address(PhysAddr::new(phys)) else {
        return;
    };
    unsafe { Cr3::write_raw(frame, flags); }
}

#[cfg(any(test, feature = "host-testing"))]
unsafe fn cr3_switch_into(_target_root: u64) -> u64 {
    // Host harness: no MMU; record nothing, return a sentinel so the
    // round-trip-counter test can observe enter/leave balance.
    0
}

#[cfg(any(test, feature = "host-testing"))]
unsafe fn cr3_restore(_token: u64) {
    // Host harness counterpart to cr3_switch_into.  Intentional no-op.
}

#[cfg(not(any(feature = "kernel-vmm", test, feature = "host-testing")))]
unsafe fn cr3_switch_into(_target_root: u64) -> u64 {
    0
}

#[cfg(not(any(feature = "kernel-vmm", test, feature = "host-testing")))]
unsafe fn cr3_restore(_token: u64) {}

// ── ADR-019 §五-5 — ring3 entry via registered function pointer ────────────
//
// The reverted attempt at this (see the ADR's own §五 item 5 diagnostic
// trail) duplicated `ring3_probe::enter_ring3`'s naked-asm shape into this
// crate, since gos-supervisor cannot depend on gos-kernel. It hung before
// `iretq` for a reason never pinned down. A follow-up probe
// (`gos-kernel/src/ring3_multidomain_probe.rs`) isolated one candidate
// variable -- "not the first isolated domain created this boot" -- and
// ruled it out (PASS), narrowing suspicion specifically to the
// duplication itself.
//
// Rather than keep hunting for why the duplicate hung, this sidesteps
// duplication entirely: gos-kernel registers a pointer to its own
// unmodified, already-proven `enter_ring3` once at boot
// (`register_ring3_entry`), and this crate calls *through* that pointer
// (`ring3_enter_domain`) instead of ever owning a second copy of the asm.
// Dependency inversion via a stored function pointer, not a new pattern
// in this codebase -- `ModuleAbiV1`/`KernelAbi` already register kernel
// capabilities into modules the same way.

type Ring3EntryFn = unsafe extern "C" fn(u64, u64, u64, u64);

#[derive(Clone, Copy)]
struct Ring3EntryConfig {
    entry_fn: Ring3EntryFn,
    user_cs: u64,
    user_ss: u64,
}

static RING3_ENTRY: Mutex<Option<Ring3EntryConfig>> = Mutex::new(None);

/// Register the kernel's proven ring3-entry mechanism. Called once from
/// `gos-kernel`'s boot sequence after `ring3::init()` arms the syscall
/// MSRs and `k_gdt::boot_init_gdt()` has populated the user selectors --
/// `entry_fn` must be `ring3_probe::enter_ring3` (or another function
/// with the exact same calling convention: save callee-saved regs, drop
/// to CPL3 at `(rdi=user_rip, rsi=user_rsp)` using `(rdx=user_cs,
/// rcx=user_ss)`, return only once a syscall handler longjmps back).
/// Idempotent -- a second call simply overwrites the previous registration.
pub fn register_ring3_entry(entry_fn: unsafe extern "C" fn(u64, u64, u64, u64), user_cs: u64, user_ss: u64) {
    *RING3_ENTRY.lock() = Some(Ring3EntryConfig { entry_fn, user_cs, user_ss });
}

/// Switch into `domain_root`'s address space, drop to ring3 at
/// `entry_va` with a stack at `stack_top` via the registered entry
/// mechanism, and switch back once the excursion completes.
///
/// The registered function is synchronous -- it does not return to its
/// caller until a syscall handler back in the kernel explicitly resumes
/// it (see `ring3_probe::enter_ring3`'s own doc comment on how). So this
/// function returning at all, rather than hanging, *is* the proof the
/// excursion completed; there is no separate flag to check.
///
/// # Safety
/// `domain_root` must be a valid page-table root (typically a
/// `ModuleDomain::root_table_phys` from `create_domain_root`).
/// `entry_va` must point to `PRESENT | USER_ACCESSIBLE` executable bytes
/// and `stack_top` to a `PRESENT | USER_ACCESSIBLE | WRITABLE` stack,
/// both already mapped in that domain's own page table.
pub unsafe fn ring3_enter_domain(domain_root: u64, entry_va: u64, stack_top: u64) -> Result<(), &'static str> {
    let config: Option<Ring3EntryConfig> = *RING3_ENTRY.lock();
    let config = config.ok_or("ring3 entry mechanism not registered")?;
    let token = cr3_switch_into(domain_root);
    (config.entry_fn)(entry_va, stack_top, config.user_cs, config.user_ss);
    cr3_restore(token);
    Ok(())
}

// ── ADR-019 §五 Phase 1, steps B/C — install a runtime-parsed ELF module ───
//
// `install_module` takes a compile-time-const `ModuleDescriptor` -- the
// shape all 23 builtins use. A module loaded from bytes at runtime has no
// natural `'static` home for its `segments`/`image_bytes` fields, both of
// which `ModuleDescriptor` requires as `&'static`. These pools are small,
// fixed-size, append-only (same "definite upper bound, linear scan" style
// as `MAX_NODES` elsewhere in this codebase) -- real, documented limits,
// not placeholders: entries are never reclaimed even after a module
// unloads, so a production-scale version would need refcounted
// reclamation, not attempted here.

const MAX_LOADED_MODULES: usize = 8;
const MAX_LOADED_IMAGE_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy)]
struct SegmentPoolSlot {
    used: bool,
    count: usize,
    segments: [ModuleImageSegment; gos_loader::gosmod::MAX_LOAD_SEGMENTS],
}

impl SegmentPoolSlot {
    const EMPTY: Self = Self {
        used: false,
        count: 0,
        segments: [ModuleImageSegment::EMPTY; gos_loader::gosmod::MAX_LOAD_SEGMENTS],
    };
}

static SEGMENT_POOL: Mutex<[SegmentPoolSlot; MAX_LOADED_MODULES]> =
    Mutex::new([SegmentPoolSlot::EMPTY; MAX_LOADED_MODULES]);

#[derive(Clone, Copy)]
struct ImageBytesSlot {
    used: bool,
    len: usize,
    bytes: [u8; MAX_LOADED_IMAGE_BYTES],
}

impl ImageBytesSlot {
    const EMPTY: Self = Self {
        used: false,
        len: 0,
        bytes: [0u8; MAX_LOADED_IMAGE_BYTES],
    };
}

static IMAGE_BYTES_POOL: Mutex<[ImageBytesSlot; MAX_LOADED_MODULES]> =
    Mutex::new([ImageBytesSlot::EMPTY; MAX_LOADED_MODULES]);

/// Copy `segs` into an empty pool slot and return a `'static` view of it,
/// suitable for `ModuleDescriptor.segments`.
///
/// The returned reference's `'static` lifetime is sound because pool
/// slots are append-only: once a slot is claimed and written here, no
/// other code ever writes to it again (unload doesn't clear `used`), so
/// an unguarded shared reference to it afterward can't observe a torn
/// write or race with a mutation that will never happen.
fn lease_segment_slot(segs: &[ModuleImageSegment]) -> Result<&'static [ModuleImageSegment], &'static str> {
    if segs.len() > gos_loader::gosmod::MAX_LOAD_SEGMENTS {
        return Err("too many segments for the pool's per-slot capacity");
    }
    let mut pool = SEGMENT_POOL.lock();
    for slot in pool.iter_mut() {
        if !slot.used {
            slot.used = true;
            slot.count = segs.len();
            slot.segments[..segs.len()].copy_from_slice(segs);
            let ptr = slot.segments.as_ptr();
            let len = slot.count;
            // SAFETY: see this function's own doc comment -- `slot` is
            // never written again after this point.
            return Ok(unsafe { core::slice::from_raw_parts(ptr, len) });
        }
    }
    Err("segment pool full")
}

/// Copy `bytes` into an empty pool slot and return a `'static` view of
/// it, suitable for `ModuleDescriptor.image_bytes`. Same append-only
/// soundness argument as `lease_segment_slot`.
fn lease_image_bytes_slot(bytes: &[u8]) -> Result<&'static [u8], &'static str> {
    if bytes.len() > MAX_LOADED_IMAGE_BYTES {
        return Err("module image too large for the pool's per-slot capacity");
    }
    let mut pool = IMAGE_BYTES_POOL.lock();
    for slot in pool.iter_mut() {
        if !slot.used {
            slot.used = true;
            slot.len = bytes.len();
            slot.bytes[..bytes.len()].copy_from_slice(bytes);
            let ptr = slot.bytes.as_ptr();
            let len = slot.len;
            // SAFETY: see lease_segment_slot's doc comment -- identical
            // append-only argument.
            return Ok(unsafe { core::slice::from_raw_parts(ptr, len) });
        }
    }
    Err("image bytes pool full")
}

fn load_segment_to_image_segment(seg: &gos_loader::elf::LoadSegment) -> ModuleImageSegment {
    let (_readable, writable, executable) = seg.perms();
    // ModuleSegmentKind has no consumer today (verified: only the EMPTY
    // const and a test fixture reference it) -- this is a reasonable,
    // non-load-bearing inference from the real permission bits, not a
    // guess that matters for correctness. map_module_segments uses
    // seg.perms() directly for actual page protection, not this field.
    let kind = if executable {
        ModuleSegmentKind::Text
    } else if writable {
        ModuleSegmentKind::Data
    } else {
        ModuleSegmentKind::Rodata
    };
    ModuleImageSegment {
        kind,
        virt_addr: seg.virt_addr,
        mem_len: seg.mem_len,
        file_offset: seg.file_offset,
        file_len: seg.file_len,
        flags: seg.flags as u64,
    }
}

/// ADR-019 §五 Phase 1 — install a module from a raw ELF byte buffer
/// (an in-memory `.gosmod`, not yet read from a real filesystem -- F.5
/// is a separate, later phase). Parses and validates the ELF header +
/// program headers *only* -- deliberately does NOT lay out or apply
/// relocations here (`gos_loader::gosmod::load_etdyn`'s other job):
/// relocations are `image_base`-relative, and the real `image_base`
/// isn't known until `map_module` actually builds this module's domain
/// (`Supervisor::build_domain`'s `DOMAIN_BASE + (domain_id-1)*STRIDE`
/// addressing). Doing the full lay-out-and-relocate pass now, against a
/// placeholder base, would bake in the wrong addresses. `map_module`'s
/// `Loaded`-format branch (Phase 1 step D) is where `load_etdyn` actually
/// runs, once the domain -- and therefore the real `image_base` -- exists.
///
/// Returns the freshly installed module's handle on success. The raw
/// ELF bytes and parsed segment metadata are copied into the fixed-size
/// pools above; `image_bytes` may be dropped/reused by the caller once
/// this returns.
pub fn install_loaded_module(image_bytes: &[u8]) -> Result<ModuleHandle, SupervisorError> {
    let parsed = gos_loader::elf::parse(image_bytes).map_err(|_| SupervisorError::ModuleRejected)?;

    let mut raw_segments = [gos_loader::elf::LoadSegment {
        virt_addr: 0,
        mem_len: 0,
        file_offset: 0,
        file_len: 0,
        flags: 0,
    }; gos_loader::gosmod::MAX_LOAD_SEGMENTS];
    let mut count = 0usize;
    let mut overflow = false;
    parsed.for_each_load_segment(|seg| {
        if count >= gos_loader::gosmod::MAX_LOAD_SEGMENTS {
            overflow = true;
            return;
        }
        raw_segments[count] = seg;
        count += 1;
    });
    if overflow {
        return Err(SupervisorError::ModuleRejected);
    }

    let mut converted = [ModuleImageSegment::EMPTY; gos_loader::gosmod::MAX_LOAD_SEGMENTS];
    for i in 0..count {
        converted[i] = load_segment_to_image_segment(&raw_segments[i]);
    }
    let segments = lease_segment_slot(&converted[..count]).map_err(|_| SupervisorError::ModuleRejected)?;
    let leased_image_bytes = lease_image_bytes_slot(image_bytes).map_err(|_| SupervisorError::ModuleRejected)?;

    let descriptor = ModuleDescriptor {
        abi_version: MODULE_ABI_VERSION,
        module_id: ModuleId::from_ascii("MOD.LOADED"),
        name: "loaded",
        version: 1,
        image_format: ModuleImageFormat::ElfShared,
        fault_policy: ModuleFaultPolicy::Manual,
        dependencies: &[],
        permissions: &[],
        exports: &[],
        imports: &[],
        segments,
        entry: ModuleEntryPoint::Loaded { entry_offset: parsed.entry_offset },
        signature: None,
        flags: MODULE_FLAG_USER,
        image_bytes: leased_image_bytes,
    };
    SUPERVISOR.lock().install_descriptor(descriptor)
}

pub fn install_module(descriptor: ModuleDescriptor) -> Result<ModuleHandle, SupervisorError> {
    SUPERVISOR.lock().install_descriptor(descriptor)
}

/// ADR-019 §五 Phase 1 step F — the module-layer half of `fork_process`.
/// `parent_module` must be `Running` with an isolated domain; mints a
/// second `ModuleRecord` for the SAME `ModuleSource` (same image/segments
/// -- a forked child runs the same program as its parent, exactly like a
/// real Unix `fork()` before any `exec()`) and gives it a CoW-cloned
/// domain instead of a fresh ELF-populated one, via `fork_domain`.
///
/// This wires up the MEMORY side of fork() only. The returned handle ends
/// at `ModuleLifecycle::Mapped` (domain built, no instance), not
/// `Running` -- deliberately: nothing in this codebase yet saves or
/// restores a suspended instance's ring3 register context (the
/// RIP/RSP/general-registers snapshot a real fork() needs to know where
/// the child should resume), so there is no resume point for a scheduler
/// to dispatch this handle into yet. Making it schedulable is separate,
/// larger follow-on scope -- see docs/plans/2026-08-13-phase1-first-real-
/// process-spec.md section F.
///
/// Two installed `ModuleRecord`s now share one `module_id` after this
/// call. `find_module_by_module_id`-style lookups (e.g. `CycleRule`'s
/// fault routing) resolve to whichever one is found first -- a real,
/// pre-existing limitation of the 1-module_id-to-1-record assumption
/// elsewhere in this file, not something this function's scope covers.
pub fn fork_module_domain(parent_module: ModuleHandle) -> Result<ModuleHandle, SupervisorError> {
    let mut guard = SUPERVISOR.lock();
    let parent_slot = guard.find_module_slot(parent_module)?;
    if guard.modules[parent_slot].state != ModuleLifecycle::Running
        || !guard.modules[parent_slot].domain.isolated
    {
        return Err(SupervisorError::InvalidState);
    }
    let source = guard.modules[parent_slot].source;
    let parent_domain = guard.modules[parent_slot].domain;

    let child_handle = guard.install_source(source)?;
    // fork_domain can fail (domain-root allocation, k_vmm::fork_cow_range) --
    // roll the just-installed child ModuleRecord back out rather than leave
    // a stray Installed-with-no-domain module sitting in the table, matching
    // bring_up_module's own "no leaked instance/domain/capabilities on
    // failure" guarantee elsewhere in this file. Not independently
    // host-testable today: both create_domain_root's and fork_cow_windows's
    // host-testing stubs always succeed, so this branch only fires against
    // a real k_vmm allocation failure (genuine OOM) or a future stub change.
    match guard.fork_domain(&parent_domain) {
        Ok(child_domain) => {
            let child_slot = guard.find_module_slot(child_handle)?;
            guard.modules[child_slot].domain = child_domain;
            guard.modules[child_slot].state = ModuleLifecycle::Mapped;
            Ok(child_handle)
        }
        Err(err) => {
            let _ = guard.uninstall_module(child_handle);
            Err(err)
        }
    }
}

pub fn realize_boot_modules() -> Result<SupervisorBootReport, SupervisorError> {
    SUPERVISOR.lock().realize_boot_modules()
}

/// Atomically run a single `Installed`/`Stopped` module through
/// validate -> map -> instantiate -> start. On success the module ends
/// up `Running`; on failure it is rolled back to a clean `Faulted` state
/// (no leaked domain/instance/capabilities) and the triggering error is
/// returned. Lets a caller retry an individual module — e.g. one that
/// `realize_boot_modules` rolled back for a missing dependency that has
/// since been installed — without re-running the whole boot sequence.
pub fn bring_up_module(handle: ModuleHandle) -> Result<(), SupervisorError> {
    SUPERVISOR.lock().bring_up_module(handle)
}

pub fn module_lifecycle(handle: ModuleHandle) -> Result<ModuleLifecycle, SupervisorError> {
    SUPERVISOR.lock().module_lifecycle(handle)
}

/// Snapshot the lifecycle/fault-policy/restart state of every installed
/// module into `out`, returning how many were written. Lets callers
/// (e.g. the shell `modules` command) render a global health view
/// instead of having to know individual handles up front.
pub fn module_status_summaries(out: &mut [ModuleStatusSummary]) -> usize {
    SUPERVISOR.lock().module_status_summaries(out)
}

/// Snapshot heap/GPU usage against quota for every live node instance
/// into `out`, returning how many were written. Lets callers (e.g. the
/// shell `resources` command) render a global resource-pressure view
/// without already knowing which `NodeInstanceId`s exist.
pub fn instance_resource_summaries(out: &mut [InstanceResourceSummary]) -> usize {
    SUPERVISOR.lock().instance_resource_summaries(out)
}

pub fn snapshot() -> Result<SupervisorSnapshot, SupervisorError> {
    let guard = SUPERVISOR.lock();
    guard.ensure_bootstrapped()?;
    Ok(guard.snapshot())
}

/// Fill `out` with up to `out.len()` `ModuleInfo` records starting at
/// `offset` (zero-indexed across occupied slots).  Returns the number
/// of records written.  Returns 0 when `offset` is past the end.
pub fn module_page(offset: usize, out: &mut [ModuleInfo]) -> usize {
    SUPERVISOR.lock().module_page(offset, out)
}

/// Fill `out` with up to `out.len()` `CapabilityInfo` records starting
/// at `offset`.  Returns the number written; 0 means end of list.
pub fn capability_page(offset: usize, out: &mut [CapabilityInfo]) -> usize {
    SUPERVISOR.lock().capability_page(offset, out)
}

/// Fill `out` with up to `out.len()` `NodeInstanceSummary` records
/// starting at `offset`.  Returns the number written; 0 means end.
pub fn instance_page(offset: usize, out: &mut [NodeInstanceSummary]) -> usize {
    SUPERVISOR.lock().instance_page(offset, out)
}

pub fn fault_module(handle: ModuleHandle) -> Result<(), SupervisorError> {
    SUPERVISOR.lock().fault_module(handle)
}

pub fn restart_module(handle: ModuleHandle) -> Result<(), SupervisorError> {
    SUPERVISOR.lock().restart_module(handle)
}

pub fn clear_restart_history(handle: ModuleHandle) -> Result<(), SupervisorError> {
    SUPERVISOR.lock().clear_restart_history(handle)
}

/// Resolve a module's `ModuleHandle` from its `ModuleId`, so a caller that
/// only knows a module by name (e.g. the shell `restart <name>` command)
/// doesn't need to enumerate `module_status_summaries` itself to find the
/// handle `restart_module` requires.
pub fn module_handle_for_id(module_id: ModuleId) -> Option<ModuleHandle> {
    SUPERVISOR.lock().find_module_by_module_id(module_id)
}

pub fn uninstall_module(handle: ModuleHandle) -> Result<(), SupervisorError> {
    SUPERVISOR.lock().uninstall_module(handle)
}

pub fn resolve_capability(namespace: &str, name: &str) -> Result<CapabilityToken, SupervisorError> {
    SUPERVISOR
        .lock()
        .resolve_capability(namespace, name)
        .ok_or(SupervisorError::CapabilityNotFound)
}

pub fn endpoint_for_token(token: CapabilityToken) -> Result<EndpointId, SupervisorError> {
    SUPERVISOR
        .lock()
        .endpoint_for_token(token)
        .ok_or(SupervisorError::CapabilityNotFound)
}

pub fn subscribe(consumer_endpoint: EndpointId, provider_endpoint: EndpointId) -> Result<(), SupervisorError> {
    SUPERVISOR.lock().subscribe(consumer_endpoint, provider_endpoint)
}

pub fn template_for_module(handle: ModuleHandle) -> Result<NodeTemplateId, SupervisorError> {
    SUPERVISOR.lock().template_for_module(handle)
}

pub fn spawn_instance(template_id: NodeTemplateId) -> Result<NodeInstanceId, SupervisorError> {
    SUPERVISOR.lock().spawn_instance(template_id)
}

pub fn schedule_instance(instance_id: NodeInstanceId) -> Result<(), SupervisorError> {
    SUPERVISOR.lock().enqueue_ready_instance(instance_id)
}

pub fn dequeue_ready_instance(
    preferred_lane: Option<ExecutionLaneClass>,
) -> Result<Option<NodeInstanceId>, SupervisorError> {
    SUPERVISOR.lock().dequeue_ready_instance(preferred_lane)
}

pub fn current_instance(handle: ModuleHandle) -> Result<NodeInstanceId, SupervisorError> {
    SUPERVISOR
        .lock()
        .active_instance_for_module(handle)
        .ok_or(SupervisorError::InstanceNotFound)
}

pub fn queue_restart(handle: ModuleHandle) -> Result<(), SupervisorError> {
    SUPERVISOR.lock().enqueue_restart_module(handle)
}

pub fn process_restart_queue() -> Result<Option<ModuleHandle>, SupervisorError> {
    SUPERVISOR.lock().process_next_restart()
}

pub fn charge_heap(
    instance_id: NodeInstanceId,
    page_count: u32,
) -> Result<(), SupervisorError> {
    SUPERVISOR.lock().charge_heap(instance_id, page_count)
}

pub fn credit_heap(instance_id: NodeInstanceId, page_count: u32) {
    SUPERVISOR.lock().credit_heap(instance_id, page_count)
}

pub fn set_gpu_quota(instance_id: NodeInstanceId, bytes: u64) -> Result<(), SupervisorError> {
    SUPERVISOR.lock().set_gpu_quota(instance_id, bytes)
}

pub fn charge_gpu_bytes(
    instance_id: NodeInstanceId,
    bytes: u64,
) -> Result<(), SupervisorError> {
    SUPERVISOR.lock().charge_gpu_bytes(instance_id, bytes)
}

pub fn credit_gpu_bytes(instance_id: NodeInstanceId, bytes: u64) {
    SUPERVISOR.lock().credit_gpu_bytes(instance_id, bytes)
}

pub fn instance_gpu_usage(instance_id: NodeInstanceId) -> Option<(u64, u64)> {
    SUPERVISOR.lock().instance_gpu_usage(instance_id)
}

/// Report (used_pages, max_pages) for the given instance, or None if
/// the instance is not registered.  Used by the shell `where` command
/// to surface per-node heap quota state.
pub fn instance_heap_usage(instance_id: NodeInstanceId) -> Option<(u32, u32)> {
    let guard = SUPERVISOR.lock();
    let slot = guard.find_instance_slot(instance_id).ok()?;
    let record = guard.instances[slot];
    Some((record.heap_pages_used, record.heap_quota.max_pages))
}

/// Report the owning module's restart generation for an instance, or
/// None if the instance / module cannot be resolved.  Each entry in
/// `process_next_restart` bumps this by 1, so it doubles as a per-module
/// fault counter for diagnostics.
pub fn instance_restart_generation(instance_id: NodeInstanceId) -> Option<u32> {
    let guard = SUPERVISOR.lock();
    let inst_slot = guard.find_instance_slot(instance_id).ok()?;
    let module = guard.instances[inst_slot].module;
    let mod_slot = guard.find_module_slot(module).ok()?;
    Some(guard.modules[mod_slot].restart_generation)
}

/// Report whether the owning module of an instance is currently in
/// Faulted (degraded) state.  Used by the shell to render a 'DEGRADED'
/// marker next to the quota line.
pub fn instance_is_degraded(instance_id: NodeInstanceId) -> bool {
    let guard = SUPERVISOR.lock();
    let Ok(inst_slot) = guard.find_instance_slot(instance_id) else {
        return false;
    };
    let module = guard.instances[inst_slot].module;
    guard.is_module_faulted(module)
}

/// Phase B.4.1 observability: report the physical address of the owning
/// module's per-domain PML4 root.  After `realize_boot_modules` every
/// module's `root_table_phys` should be non-zero and pairwise distinct;
/// surfaced in shell `where` so a contributor can verify the invariant
/// from the running kernel without needing serial logs.
pub fn instance_domain_root(instance_id: NodeInstanceId) -> Option<u64> {
    let guard = SUPERVISOR.lock();
    let inst_slot = guard.find_instance_slot(instance_id).ok()?;
    let module = guard.instances[inst_slot].module;
    let mod_slot = guard.find_module_slot(module).ok()?;
    Some(guard.modules[mod_slot].domain.root_table_phys)
}

/// One unit of supervisor/runtime work, modeled as a [`gos_mutation_dispatch::Rule`]
/// firing (V2.2c, [`doc/ADR-002`] §3-4): drain the restart queue and
/// lane-class ready queues into the runtime, pump, then apply fault policy
/// to anything pump faulted. Re-posts itself (causal depth + 1) iff there is
/// more work to do — an empty re-post is quiescence.
struct CycleRule;

impl gos_mutation_dispatch::Rule for CycleRule {
    fn fire(&mut self, sig: gos_mutation_dispatch::Signal, out: &mut gos_mutation_dispatch::Emit) {
        let restarted = process_restart_queue().ok().flatten().is_some();
        // Drain supervisor lane-class ready queues into the runtime ready
        // queue so that pump() picks up scheduled instances on this tick.
        let dispatched = SUPERVISOR.lock().drain_ready_to_runtime();
        gos_runtime::pump();
        // Drain node faults produced by this pump tick and apply fault policy.
        while let Some(fault_vec) = gos_runtime::drain_next_fault() {
            if let Some(pid) = gos_runtime::plugin_id_for_vec(fault_vec) {
                let module_id = ModuleId(pid.0);
                if let Some(handle) = SUPERVISOR.lock().find_module_by_module_id(module_id) {
                    let _ = SUPERVISOR.lock().fault_module(handle);
                }
            }
        }
        if restarted || dispatched != 0 {
            out.send(sig.to, sig.kind);
        }
    }
}

/// Causal-depth cap (ADR-002 §4): a cycle whose work doesn't settle within
/// this many self-re-posts is a fault-restart loop or similar pathology —
/// Phase B.5's restart cap catches single-module loops, this cap catches
/// multi-module round-robins that B.5 alone can't see. Same trip point as
/// the old `MAX_CYCLE_ITERATIONS` hardcap, but the *outcome* differs: the
/// returned [`gos_mutation_dispatch::QuiescenceReport`] reports `max_causal_depth` and
/// `steps` instead of silently leaving the runtime mid-drain.
pub const CYCLE_DEPTH_CAP: u32 = 2048;

/// Drive one supervisor service cycle to quiescence (or to
/// [`CYCLE_DEPTH_CAP`] causal depth). The caller decides what to do with a
/// non-quiescent [`gos_mutation_dispatch::QuiescenceReport`] (e.g. log it) — this never
/// silently truncates.
pub fn service_system_cycle() -> gos_mutation_dispatch::QuiescenceReport {
    let mut engine = gos_mutation_dispatch::Engine::new(CycleRule);
    engine.post(gos_mutation_dispatch::Signal::external(gos_mutation_dispatch::NodeId(0), 0));
    let report = engine.run_to_quiescence(CYCLE_DEPTH_CAP);

    // Record peak dispatch depth for observability (V2.3 causal depth counter).
    CAUSAL_DEPTH_MAX.fetch_max(report.max_causal_depth as u64, Ordering::Relaxed);
    if !report.quiesced {
        // Emit a CausalOverflow telemetry event so the shell `where`
        // view and serial logs can surface deep chains or livelock
        // candidates without silently truncating them.
        gos_runtime::notify_causal_overflow(report.max_causal_depth);
    }

    // ── V2.2: Rewrite pass ────────────────────────────────────────────────────
    // After the dispatch loop quiesces, evaluate every registered rewrite rule
    // against the current graph topology.  Each firing rule's mutation is
    // applied via the audit path and a `RuleApplied` control-plane event is
    // emitted so the shell and serial log can trace rule activity.
    //
    // The epoch snapshot after applying all mutations is used for the telemetry
    // arg1, giving operators a stable reference point for "what epoch did this
    // rule produce."
    {
        let sentinel = RewriteAction {
            mutation: gos_cypher_mut::CypherMutation::AddEdge {
                from: NodeId::ZERO,
                to: NodeId::ZERO,
                edge_kind: ReceptiveEdgeKind::Mount,
            },
            source: [0u8; 16],
        };
        let mut out = [(0usize, sentinel); MAX_REWRITE_RULES];
        let fired = REWRITE_ENGINE.lock().apply_rules(&RuntimeGraphView, &mut out);
        for (rule_idx, action) in out[..fired].iter().copied() {
            let _ = gos_runtime::apply_cypher_mutation(action.mutation, action.source);
            let epoch_after = gos_runtime::graph_epoch();
            gos_runtime::emit_rule_applied(action.source, rule_idx as u32, epoch_after);
        }
    }

    // V2.3 epoch-diff render skip: compare current graph_epoch with the epoch
    // recorded at the end of the previous cycle.  When the graph is structurally
    // stable (no node/edge add/remove), we increment the idle counter instead of
    // posting a render signal — the render node's Subscribe path handles wakeup.
    let epoch_now = gos_runtime::graph_epoch();
    let prev_epoch = LAST_RENDER_EPOCH.swap(epoch_now, Ordering::Relaxed);
    if epoch_now == prev_epoch {
        IDLE_CYCLE_COUNT.fetch_add(1, Ordering::Relaxed);
    }

    report
}

/// Register a rewrite rule in the engine.  Rules are evaluated in insertion
/// order at the end of every `service_system_cycle`.  Returns the rule index
/// (for telemetry correlation) or `RewriteError::RuleTableFull` when the
/// 64-rule limit is reached.
pub fn add_rewrite_rule(rule: RewriteRule) -> Result<usize, RewriteError> {
    REWRITE_ENGINE.lock().add_rule(rule)
}

/// Remove all registered rewrite rules and reset the fire counter.
pub fn clear_rewrite_rules() {
    REWRITE_ENGINE.lock().clear();
}

/// The graph_epoch recorded at the end of the most recent service_system_cycle.
/// V2.3 render nodes compare this against `gos_runtime::graph_epoch()` to
/// decide whether a repaint is needed.
pub fn render_epoch() -> u64 {
    LAST_RENDER_EPOCH.load(Ordering::Relaxed)
}

/// Number of service_system_cycle calls where graph_epoch was unchanged since
/// the previous call.  Rising value means the graph is quiescent (idle frames
/// are being suppressed — V2.3 Demo #2 pre-req).
pub fn idle_cycle_count() -> u64 {
    IDLE_CYCLE_COUNT.load(Ordering::Relaxed)
}

/// Peak dispatch-loop iteration depth seen across all service_system_cycle
/// calls since boot.  Compared against MAX_CYCLE_ITERATIONS (2048) this gives
/// operators a continuous margin-to-cap metric without waiting for a
/// CausalOverflow event.
pub fn causal_depth_max() -> u64 {
    CAUSAL_DEPTH_MAX.load(Ordering::Relaxed)
}

pub fn claim_resource(
    instance_id: NodeInstanceId,
    resource_id: ResourceId,
    claim_policy: ClaimPolicy,
    preempt_policy: PreemptPolicy,
) -> Result<ResourceLease, SupervisorError> {
    SUPERVISOR
        .lock()
        .claim_resource(instance_id, resource_id, claim_policy, preempt_policy)
}

pub fn release_claim(claim_id: ClaimId) -> Result<(), SupervisorError> {
    SUPERVISOR.lock().release_claim_internal(claim_id)
}

pub fn drain_revocation(instance_id: NodeInstanceId) -> Result<Option<ResourceLease>, SupervisorError> {
    let mut guard = SUPERVISOR.lock();
    let _ = guard.find_instance_slot(instance_id)?;
    Ok(guard.drain_revocation(instance_id))
}

pub fn template_summary(template_id: NodeTemplateId) -> Result<NodeTemplateSummary, SupervisorError> {
    let guard = SUPERVISOR.lock();
    let slot = guard.find_template_slot(template_id)?;
    let record = guard.templates[slot];
    Ok(NodeTemplateSummary {
        template_id: record.id,
        module: record.module,
        spawn_policy: record.spawn_policy,
        lane: record.lane,
        heap_quota: record.heap_quota,
    })
}

pub fn instance_summary(instance_id: NodeInstanceId) -> Result<NodeInstanceSummary, SupervisorError> {
    let guard = SUPERVISOR.lock();
    let slot = guard.find_instance_slot(instance_id)?;
    let record = guard.instances[slot];
    Ok(NodeInstanceSummary {
        instance_id: record.id,
        template_id: record.template_id,
        module: record.module,
        lane: record.lane,
        lifecycle: record.lifecycle,
        ready_queued: record.ready_queued,
        heap_quota: record.heap_quota,
        heap_pages_used: record.heap_pages_used,
    })
}

pub fn claim_summary(claim_id: ClaimId) -> Result<ClaimSummary, SupervisorError> {
    let guard = SUPERVISOR.lock();
    let slot = guard.find_claim_slot(claim_id)?;
    let record = guard.claims[slot];
    Ok(ClaimSummary {
        claim_id: record.id,
        resource_id: record.resource,
        instance_id: record.instance,
        module: record.module,
        claim_policy: record.claim_policy,
        preempt_policy: record.preempt_policy,
        epoch: record.epoch,
        active: record.active,
    })
}

pub fn heap_grant_summary(module: ModuleHandle, base: u64) -> Result<HeapGrantSummary, SupervisorError> {
    let guard = SUPERVISOR.lock();
    let record = guard
        .heap_grants
        .iter()
        .find(|record| record.occupied && record.module == module && record.base == base)
        .copied()
        .ok_or(SupervisorError::HeapGrantNotFound)?;
    Ok(HeapGrantSummary {
        module: record.module,
        instance_id: record.instance,
        base: record.base,
        page_count: record.page_count,
        writable: record.writable,
    })
}

// ============================================================================
// Phase H.1.x.2 — supervisor gate for Cypher mutations.
//
// `gos-runtime` already exposes `apply_edge_mutation`, which does
// node-lookup + edge-table primitives but no policy.  The supervisor
// is the policy authority: it owns module lifecycle (Faulted /
// degraded), domain boundaries, and audit attribution.  Every Cypher
// write that originates outside the kernel substrate (shell direct
// entry, k-ai suggestion, future external admin) must flow through
// `apply_cypher_mutation` so the gate sees it.
//
// Current gate (Gen-1):
//   * Resolve the from-node of the mutation to its owning plugin/module.
//   * Reject if that module is Faulted (degraded) — degraded modules
//     shouldn't be able to rewrite the graph that the supervisor is
//     trying to restart-loop them out of.
//
// Deferred to follow-up slices:
//   * Cross-domain edge rejection (H.1.x.5)
//   * Mount-target-must-be-mount-capable (H.1.x.5)
//   * Journal ring append (F.5 integration)
// ============================================================================

/// Stable u32 tags returned through `MutationError::DispatcherRejected`
/// for gate-level rejections.  Numbered above 1000 to leave the 1..=13
/// range to `gos_runtime::dispatcher_error_for` (RuntimeError tags).
pub const MUTATION_GATE_DEGRADED: u32 = 1001;
pub const MUTATION_GATE_OWNER_UNKNOWN: u32 = 1002;
pub const MUTATION_GATE_EDGE_NOT_FOUND: u32 = 1003;
/// J.6 — sub-domain ACL rejected the mutation (e.g., user-class
/// node tried to Mount a Hardware node).
pub const MUTATION_GATE_ACL_VIOLATION: u32 = 1004;
/// ADR-019 §五-6 (`fork`) — the node named as `parent` doesn't exist
/// (unknown `NodeId`, or one of its cloned edges' targets vanished
/// between the edge summary read and the clone `AddEdge`).
pub const MUTATION_GATE_FORK_SOURCE_UNKNOWN: u32 = 1005;

/// Apply a Cypher mutation under the supervisor gate.
///
/// `source` is the 16-byte attribution stamped into the audit envelope
/// (e.g. `*b"K_SHELL\0\0\0\0\0\0\0\0\0"`, `*b"K_AI\0\0\0\0\0\0\0\0\0\0\0\0"`).
///
/// Returns the affected EdgeId on success.  On failure, the runtime
/// edge table is untouched and no audit envelope is emitted.
pub fn apply_cypher_mutation(
    mutation: gos_cypher_mut::CypherMutation,
    source: [u8; 16],
) -> Result<gos_protocol::EdgeId, gos_cypher_mut::MutationError> {
    use gos_cypher_mut::{CypherMutation, MutationError};

    // Step 1: pick the node we will gate on.  For AddEdge/RebindUse
    // this is the explicit `from`; for RemoveEdge we have to resolve
    // the edge first to discover its from-node.
    let gate_node = match mutation {
        CypherMutation::AddEdge { from, .. } | CypherMutation::RebindUse { from, .. } => from,
        CypherMutation::RemoveEdge { edge_id } => gos_runtime::edge_from_node(edge_id).ok_or(
            MutationError::DispatcherRejected(MUTATION_GATE_EDGE_NOT_FOUND),
        )?,
        // This gate is edge-scoped (mirrors `gos_runtime::apply_edge_mutation`,
        // which has no `EdgeId` to return for `CreateNode`). Node-creation
        // policy gating is a future slice; callers that want `CreateNode`
        // go through `gos_runtime::apply_cypher_mutation` / `apply_mutation`
        // directly instead of this edge-scoped gate.
        CypherMutation::CreateNode { .. } => return Err(MutationError::UnsupportedMutation),
    };

    // Step 2: gate on owning module's lifecycle.  An unknown owner
    // (node deleted between cypher parse and gate) is also rejected —
    // safer than passing through to runtime and getting a more cryptic
    // UnknownEndpoint two layers down.
    let owner_plugin = gos_runtime::plugin_id_for_node(gate_node).ok_or(
        MutationError::DispatcherRejected(MUTATION_GATE_OWNER_UNKNOWN),
    )?;
    let owner_module = gos_protocol::ModuleId(owner_plugin.0);
    {
        let guard = SUPERVISOR.lock();
        if let Some(handle) = guard.find_module_by_module_id(owner_module) {
            if guard.is_module_faulted(handle) {
                return Err(MutationError::DispatcherRejected(MUTATION_GATE_DEGRADED));
            }
        }
        // Owner module not installed in supervisor (boot-time fixture,
        // host-test plugin) -> permit.  The runtime gate above already
        // confirmed the node exists; degraded check only blocks
        // *installed* modules in Faulted state.
    }

    // Step 2.5: J.6 sub-domain ACL gate.  Look up source + target
    // classes via the runtime's node summaries and reject any
    // mutation that would create or rebind an edge whose (source,
    // target, kind) triple isn't permitted by the policy in
    // `gos_protocol::sub_domain_allows_edge`.  Today the only rule
    // is "Hardware can only be Mounted by KernelDriver"; the
    // framework supports adding more without touching this site.
    if let Some((from_class, to_class, edge_kind_u8)) =
        cypher_acl_endpoints(&mutation)
    {
        if !gos_protocol::sub_domain_allows_edge(from_class, to_class, edge_kind_u8) {
            return Err(MutationError::DispatcherRejected(MUTATION_GATE_ACL_VIOLATION));
        }
    }

    // Step 3: hand to runtime.  Runtime emits a low-level EdgeUpsert
    // envelope from `register_edge`; the audited envelope below is the
    // supervisor-attributed one.
    let edge_id = gos_runtime::apply_edge_mutation(mutation)?;

    // Step 4: emit the audited envelope.  Two sinks:
    //   * general control-plane queue (existing subscribers)
    //   * H.1.x.4 audit ring (shell `show mutations`, Phase I k-scene),
    //     so audit consumers don't have to filter every Hello / Metric.
    let audited = gos_cypher_mut::AuditedMutation {
        mutation,
        source,
        tick: gos_runtime::current_tick(),
    };
    let envelope = audited.to_envelope();
    gos_runtime::push_envelope(envelope);
    gos_runtime::push_audit_envelope(envelope);

    Ok(edge_id)
}

/// Apply a `CypherMutation::CreateNode` under the supervisor gate.
///
/// `CreateNode` doesn't fit `apply_cypher_mutation`'s edge-scoped shape --
/// there's no existing node to gate the owning-module-lifecycle check on,
/// and the return type is a `NodeId` not an `EdgeId` -- so that function's
/// own `CreateNode` arm rejects it outright rather than half-fitting it in.
/// Before this function existed, every caller that needed a fresh node
/// (`gpm_install_raw`, AI-approved `CreateNode` suggestions in
/// `k-chat::ai_approve`) dropped straight to `gos_cypher_mut::apply_mutation`
/// against a bare `RuntimeDispatcher`, which skips the audit envelope
/// entirely -- a live Parity Invariant gap, not a hypothetical one.
///
/// `source` is the same 16-byte attribution as `apply_cypher_mutation`.
/// Policy over *who* may request a non-Vector node type remains
/// deliberately out of scope (unchanged behavior from before this fix)
/// -- see `gos_cypher_mut::CypherMutation::CreateNode`'s own doc comment.
///
/// Returns the freshly allocated `NodeId` on success; on failure no
/// audit envelope is emitted and the runtime node table is untouched.
pub fn apply_cypher_create_node(
    node_type: gos_protocol::RuntimeNodeType,
    entry_policy: gos_protocol::EntryPolicy,
    executor_id: gos_protocol::ExecutorId,
    source: [u8; 16],
) -> Result<gos_protocol::NodeId, gos_cypher_mut::MutationError> {
    use gos_cypher_mut::CypherMutation;

    let mutation = CypherMutation::CreateNode { node_type, entry_policy, executor_id };
    let mut dispatcher = gos_runtime::RuntimeDispatcher;
    let node_id = match gos_cypher_mut::apply_mutation(&mut dispatcher, mutation)? {
        Some(id) => id,
        None => {
            // Unreachable in practice -- apply_mutation's CreateNode arm
            // always returns Some(NodeId) on success (see its own doc
            // comment). No panic in kernel code for a "can't happen"
            // branch; surface it as a gate rejection instead.
            return Err(gos_cypher_mut::MutationError::DispatcherRejected(
                MUTATION_GATE_OWNER_UNKNOWN,
            ));
        }
    };

    let audited = gos_cypher_mut::AuditedMutation {
        mutation,
        source,
        tick: gos_runtime::current_tick(),
    };
    let envelope = audited.to_envelope();
    gos_runtime::push_envelope(envelope);
    gos_runtime::push_audit_envelope(envelope);

    Ok(node_id)
}

/// ADR-019 §五-6 (`fork`) — clone a process node's capability edges onto
/// a freshly minted child node.
///
/// §二's fork-a selection (2026-08-11) keeps memory outside the graph:
/// this is the graph half only ("`fork()` = 新 `CreateNode` 铸造子节点 +
/// 遍历父节点每条 `Use`/`Call` 出边, 对每条边执行... 的 `AddEdge`" --
/// see the ADR §二). The other half (x86 hardware CoW over the parent's
/// page tables) is a `k_vmm`-level operation this function doesn't
/// reach into and does not perform -- a caller wanting full POSIX
/// `fork()` semantics must pair this with that CoW step itself. What
/// this alone gives is a new node sharing the parent's capability
/// edges, with no address space relationship to it.
///
/// Every cloned edge goes through the same gate as any other `AddEdge`
/// (`apply_cypher_mutation`) -- no bulk-clone primitive is invented,
/// per the ADR's own reasoning ("批量操作在这个门禁模型里没有先例;
/// 逐条复制的每一步都是已经证明过安全的动作"). A partial clone (some
/// edges copied, then a later one rejected) is left as-is rather than
/// rolled back -- the same non-transactional shape every other
/// multi-step supervisor operation in this file already has (e.g.
/// `validate_module`/`map_module`/`instantiate_module` are three
/// separate fallible steps, not one atomic transaction).
///
/// `source` is the same 16-byte attribution as `apply_cypher_mutation`/
/// `apply_cypher_create_node`. Returns the child `NodeId` on success.
pub fn fork_process(
    parent: NodeId,
    source: [u8; 16],
) -> Result<NodeId, gos_cypher_mut::MutationError> {
    use gos_cypher_mut::{CypherMutation, MutationError};

    let parent_summary = gos_runtime::node_summary_by_id(parent).ok_or(
        MutationError::DispatcherRejected(MUTATION_GATE_FORK_SOURCE_UNKNOWN),
    )?;

    let child = apply_cypher_create_node(
        parent_summary.node_type,
        parent_summary.entry_policy,
        parent_summary.executor_id,
        source,
    )?;

    // 64 outbound Use/Call edges is generous headroom for a process fd
    // table today (23 builtins total, none anywhere near this count) --
    // matches the buffer size convention every other edge_page_for_node
    // caller in the tree already uses (k-shell/proc.rs, k-cypher).
    let mut edges = [GraphEdgeSummary::EMPTY; 64];
    let (_total, returned) = gos_runtime::edge_page_for_node(parent_summary.vector, 0, &mut edges)
        .map_err(|_| MutationError::DispatcherRejected(MUTATION_GATE_FORK_SOURCE_UNKNOWN))?;

    for edge in &edges[..returned] {
        if edge.direction != GraphEdgeDirection::Outbound {
            continue;
        }
        let edge_kind = match edge.edge_type {
            RuntimeEdgeType::Use => ReceptiveEdgeKind::Use,
            RuntimeEdgeType::Call => ReceptiveEdgeKind::Call,
            // Not a capability edge fork() clones (Mount/Depend/Link/
            // Spawn/Signal/Return/Sync/Stream) -- untouched.
            _ => continue,
        };
        let to = gos_runtime::node_id_for_vec(edge.to_vector).ok_or(
            MutationError::DispatcherRejected(MUTATION_GATE_FORK_SOURCE_UNKNOWN),
        )?;
        apply_cypher_mutation(CypherMutation::AddEdge { from: child, to, edge_kind }, source)?;
    }

    // ADR-019 §五 Phase 1 step F — best-effort module-domain bridge.
    // `parent`'s graph node only carries a real `ModuleId` when something
    // separately bound it via `gos_runtime::bind_native_executor`/
    // `mark_plugin_loaded` (the old plugin-registration path) with the
    // SAME id bytes as an installed `ModuleDescriptor` -- a plain
    // `apply_cypher_create_node` node (like every purely-graph test node,
    // and most nodes in this codebase today) has `plugin_id ==
    // PROVISIONAL_PLUGIN_ID` and skips this entirely, exactly as before
    // this step existed. When it IS a real module, failure here (module
    // not Running, no isolated domain, module table full, ...) must not
    // fail the fork itself -- the graph-level fork above already
    // succeeded and is the primary contract `fork_process` promises;
    // losing the bonus domain clone just means the child stays a
    // graph-only node, same as it always was.
    if let Some(plugin_id) = gos_runtime::plugin_id_for_node(parent) {
        if plugin_id != gos_runtime::PROVISIONAL_PLUGIN_ID {
            if let Some(parent_module) = module_handle_for_id(ModuleId(plugin_id.0)) {
                let _ = fork_module_domain(parent_module);
            }
        }
    }

    Ok(child)
}

/// J.6 helper — extract (source sub_domain, target sub_domain,
/// edge_kind_u8) for ACL gating.  Returns None when the mutation
/// is one for which class restrictions don't apply (RemoveEdge —
/// removing an edge is always permitted; the gate ran on creation).
fn cypher_acl_endpoints(
    mutation: &gos_cypher_mut::CypherMutation,
) -> Option<(gos_protocol::NodeSubDomain, gos_protocol::NodeSubDomain, u8)> {
    use gos_cypher_mut::CypherMutation;
    let (from, to, kind) = match mutation {
        CypherMutation::AddEdge { from, to, edge_kind } => (*from, *to, *edge_kind as u8),
        CypherMutation::RebindUse { from, new_target } => {
            (*from, *new_target, gos_cypher_mut::ReceptiveEdgeKind::Use as u8)
        }
        CypherMutation::RemoveEdge { .. } | CypherMutation::CreateNode { .. } => return None,
    };
    let from_class = gos_runtime::node_summary_by_id(from)?.sub_domain;
    let to_class = gos_runtime::node_summary_by_id(to)?.sub_domain;
    Some((from_class, to_class, kind))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gos_protocol::{ModuleImageFormat, ModuleMessageHeader, ModuleMessageKind, ModuleSegmentKind};

    static INIT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static START_COUNT: AtomicUsize = AtomicUsize::new(0);
    static STOP_COUNT: AtomicUsize = AtomicUsize::new(0);

    const TEST_EXPORTS: &[CapabilitySpec] = &[CapabilitySpec {
        namespace: "demo",
        name: "echo",
        version: 1,
    }];

    const TEST_IMPORTS: &[ImportSpec] = &[ImportSpec {
        namespace: "demo",
        capability: "echo",
        required: true,
        min_version: 1,
        max_version: u32::MAX,
    }];

    const TEST_SEGMENTS: &[gos_protocol::ModuleImageSegment] = &[
        gos_protocol::ModuleImageSegment {
            kind: ModuleSegmentKind::Text,
            virt_addr: 0,
            mem_len: 0x4000,
            file_offset: 0,
            file_len: 0x2000,
            flags: 0,
        },
    ];

    unsafe extern "C" fn test_init(
        _abi: *const ModuleAbiV1,
        _handle: ModuleHandle,
        _domain: DomainId,
    ) -> ModuleCallStatus {
        INIT_COUNT.fetch_add(1, Ordering::SeqCst);
        ModuleCallStatus::Ok
    }

    unsafe extern "C" fn test_start(
        _abi: *const ModuleAbiV1,
        _handle: ModuleHandle,
        _domain: DomainId,
    ) -> ModuleCallStatus {
        START_COUNT.fetch_add(1, Ordering::SeqCst);
        ModuleCallStatus::Ok
    }

    unsafe extern "C" fn test_stop(
        _abi: *const ModuleAbiV1,
        _handle: ModuleHandle,
        _domain: DomainId,
    ) -> ModuleCallStatus {
        STOP_COUNT.fetch_add(1, Ordering::SeqCst);
        ModuleCallStatus::Ok
    }

    const TEST_ENTRY: ModuleEntry = ModuleEntry {
        module_init: Some(test_init),
        module_start: Some(test_start),
        module_stop: Some(test_stop),
        module_suspend: None,
        module_resume: None,
    };

    const PROVIDER: ModuleDescriptor = ModuleDescriptor {
        abi_version: MODULE_ABI_VERSION,
        module_id: gos_protocol::ModuleId::from_ascii("MOD.PROVIDER"),
        name: "MOD_PROVIDER",
        version: 1,
        image_format: ModuleImageFormat::Builtin,
        fault_policy: ModuleFaultPolicy::RestartAlways,
        dependencies: &[],
        permissions: &[],
        exports: TEST_EXPORTS,
        imports: &[],
        segments: TEST_SEGMENTS,
        entry: ModuleEntryPoint::Native(TEST_ENTRY),
        signature: None,
        flags: 0,
        image_bytes: &[],
    };

    const CONSUMER_DEPS: &[gos_protocol::ModuleDependencySpec] = &[gos_protocol::ModuleDependencySpec {
        module_id: gos_protocol::ModuleId::from_ascii("MOD.PROVIDER"),
        required: true,
    }];

    const CONSUMER: ModuleDescriptor = ModuleDescriptor {
        abi_version: MODULE_ABI_VERSION,
        module_id: gos_protocol::ModuleId::from_ascii("MOD.CONSUMER"),
        name: "MOD_CONSUMER",
        version: 1,
        image_format: ModuleImageFormat::Builtin,
        fault_policy: ModuleFaultPolicy::Manual,
        dependencies: CONSUMER_DEPS,
        permissions: &[],
        exports: &[],
        imports: TEST_IMPORTS,
        segments: TEST_SEGMENTS,
        entry: ModuleEntryPoint::NONE,
        signature: None,
        flags: 0,
        image_bytes: &[],
    };

    fn reset_counts() {
        INIT_COUNT.store(0, Ordering::SeqCst);
        START_COUNT.store(0, Ordering::SeqCst);
        STOP_COUNT.store(0, Ordering::SeqCst);
    }

    #[test]
    fn realize_descriptor_modules_builds_domains_and_capabilities() {
        reset_counts();
        bootstrap(0);
        let provider = install_module(PROVIDER).expect("provider install");
        let consumer = install_module(CONSUMER).expect("consumer install");
        let report = realize_boot_modules().expect("realize");
        let snapshot = snapshot().expect("snapshot");

        assert_eq!(report.discovered_modules, 2);
        assert_eq!(report.running_modules, 2);
        assert_eq!(snapshot.installed_modules, 2);
        assert_eq!(snapshot.running_modules, 2);
        assert_eq!(snapshot.isolated_domains, 2);
        assert!(snapshot.published_capabilities >= 1);
        assert_eq!(INIT_COUNT.load(Ordering::SeqCst), 1);
        assert_eq!(START_COUNT.load(Ordering::SeqCst), 1);

        let token = resolve_capability("demo", "echo").expect("capability token");
        let endpoint = endpoint_for_token(token).expect("endpoint");
        let guard = SUPERVISOR.lock();
        let provider_slot = guard.find_module_slot(provider).expect("provider slot");
        let consumer_slot = guard.find_module_slot(consumer).expect("consumer slot");
        assert_ne!(guard.modules[provider_slot].domain.root_table_phys, 0);
        assert_ne!(guard.modules[consumer_slot].domain.root_table_phys, 0);
        assert_ne!(endpoint, EndpointId::ZERO);
    }

    #[test]
    fn abi_message_round_trip_targets_endpoint_owner() {
        reset_counts();
        bootstrap(0);
        let provider = install_module(PROVIDER).expect("provider install");
        let _consumer = install_module(CONSUMER).expect("consumer install");
        realize_boot_modules().expect("realize");

        let token = resolve_capability("demo", "echo").expect("capability token");
        let endpoint = endpoint_for_token(token).expect("endpoint");

        let message = ModuleMessage {
            header: ModuleMessageHeader {
                kind: ModuleMessageKind::Data,
                from: EndpointId::new(7),
                to: EndpointId::ZERO,
                token,
                length: 3,
                _reserved: 0,
            },
            payload: [1, 2, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        };

        let send = abi().send_message.expect("send");
        let recv = abi().receive_message.expect("receive");
        assert_eq!(
            unsafe { send(provider, endpoint, &message) },
            ModuleCallStatus::Ok
        );

        let mut out = ModuleMessage::EMPTY;
        assert_eq!(
            unsafe { recv(provider, endpoint, &mut out) },
            ModuleCallStatus::Ok
        );
        assert_eq!(out.header.to, endpoint);
        assert_eq!(out.payload[0], 1);
        assert_eq!(out.payload[1], 2);
        assert_eq!(out.payload[2], 3);
    }

    #[test]
    fn fault_policy_restart_restarts_descriptor_module() {
        reset_counts();
        bootstrap(0);
        let provider = install_module(PROVIDER).expect("provider install");
        realize_boot_modules().expect("realize");

        assert_eq!(START_COUNT.load(Ordering::SeqCst), 1);
        fault_module(provider).expect("fault");
        assert_eq!(START_COUNT.load(Ordering::SeqCst), 2);
        assert_eq!(STOP_COUNT.load(Ordering::SeqCst), 0);
    }
}
