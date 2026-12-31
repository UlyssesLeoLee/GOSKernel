use gos_protocol::{
    derive_edge_id, derive_node_id, BootContext, CapabilitySpec, EdgeSpec, EntryPolicy,
    ImportSpec, ModuleDependencySpec, ModuleDescriptor, ModuleEntryPoint,
    ModuleFaultPolicy, ModuleId, ModuleImageFormat, NodeExecutorVTable, NodeSpec,
    PermissionKind, PermissionSpec, PluginId, PluginManifest, RoutePolicy,
    RuntimeEdgeType, RuntimeNodeType, Signal, VectorAddress, GOS_ABI_VERSION,
    MODULE_ABI_VERSION,
};
use gos_runtime::{self, RuntimeError};
use gos_cypher_mut::{CypherMutation, ReceptiveEdgeKind};
use gos_rewrite::{RewriteAction, RewritePattern, RewriteRule};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinBootError {
    AbiVersionMismatch(PluginId),
    MissingDependency(PluginId),
    PermissionDenied(PluginId),
    UnresolvedImport(PluginId, &'static str),
    Runtime(RuntimeError),
    /// Audit P2 #5 — a declared edge in `PluginManifest::edges` is
    /// malformed (zero edge_id, zero endpoints, or `from_node` not in
    /// the plugin's own `nodes` slice).  Cross-plugin edges must flow
    /// through `imports`/`depends_on`, which the bundle loader then
    /// synthesises into the runtime graph automatically.
    MalformedEdgeDeclaration(PluginId),
}

impl From<RuntimeError> for BuiltinBootError {
    fn from(value: RuntimeError) -> Self {
        Self::Runtime(value)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BuiltinBootReport {
    pub discovered_plugins: usize,
    pub loaded_plugins: usize,
    pub stable_after_load: bool,
}

#[derive(Clone, Copy)]
struct NativeNodeBinding {
    vector: VectorAddress,
    local_node_key: &'static str,
    executor: NodeExecutorVTable,
}

#[derive(Clone, Copy)]
struct NativeModule {
    manifest: PluginManifest,
    granted_permissions: &'static [PermissionSpec],
    nodes: &'static [NativeNodeBinding],
    register_hook: Option<fn(&mut BootContext)>,
}

#[derive(Clone, Copy)]
enum BuiltinModule {
    Native(NativeModule),
}

impl BuiltinModule {
    const fn manifest(&self) -> PluginManifest {
        match *self {
            Self::Native(module) => module.manifest,
        }
    }

    const fn plugin_id(&self) -> PluginId {
        self.manifest().plugin_id
    }
}

const K_PANIC_ID: PluginId = PluginId::from_ascii("K_PANIC");
const K_SERIAL_ID: PluginId = PluginId::from_ascii("K_SERIAL");
const K_VGA_ID: PluginId = PluginId::from_ascii("K_VGA");
const K_GDT_ID: PluginId = PluginId::from_ascii("K_GDT");
const K_CPUID_ID: PluginId = PluginId::from_ascii("K_CPUID");
const K_PIC_ID: PluginId = PluginId::from_ascii("K_PIC");
const K_PIT_ID: PluginId = PluginId::from_ascii("K_PIT");
const K_PS2_ID: PluginId = PluginId::from_ascii("K_PS2");
const K_IDT_ID: PluginId = PluginId::from_ascii("K_IDT");
const K_PMM_ID: PluginId = PluginId::from_ascii("K_PMM");
const K_VMM_ID: PluginId = PluginId::from_ascii("K_VMM");
const K_HEAP_ID: PluginId = PluginId::from_ascii("K_HEAP");
const K_IME_ID: PluginId = PluginId::from_ascii("K_IME");
const K_NET_ID: PluginId = PluginId::from_ascii("K_NET");
const K_VIRTIO_GPU_ID: PluginId = PluginId::from_ascii("K_VIRTIO_GPU");
const K_MOUSE_ID: PluginId = PluginId::from_ascii("K_MOUSE");
const K_CYPHER_ID: PluginId = PluginId::from_ascii("K_CYPHER");
const K_CUDA_ID: PluginId = PluginId::from_ascii("K_CUDA");
const K_SHELL_ID: PluginId = PluginId::from_ascii("K_SHELL");
const K_AI_ID: PluginId = PluginId::from_ascii("K_AI");
const K_CHAT_ID: PluginId = PluginId::from_ascii("K_CHAT");
const K_NIM_ID:  PluginId = PluginId::from_ascii("K_NIM");
const K_DESK_ID: PluginId = PluginId::from_ascii("K_DESK");
const K_COMPAT_ID: PluginId = k_compat::PLUGIN_ID;
const K_VK_ID:   PluginId = PluginId::from_ascii("K_VK");

const NONE_PERMS: &[PermissionSpec] = &[];

const SERIAL_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::PortIo, arg0: 0x3F8, arg1: 8 },
];
const VGA_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::PhysMap, arg0: 0xA0000, arg1: 65536 },
    PermissionSpec { kind: PermissionKind::PortIo, arg0: 0x3C8, arg1: 0x3C9 },
];
const IRQ_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::IrqBind, arg0: u64::MAX, arg1: 0 },
];
const PIC_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::PortIo, arg0: 0x20, arg1: 0xA1 },
    PermissionSpec { kind: PermissionKind::IrqBind, arg0: u64::MAX, arg1: 0 },
];
const PS2_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::PortIo, arg0: 0x60, arg1: 0x64 },
    PermissionSpec { kind: PermissionKind::IrqBind, arg0: 1, arg1: 0 },
];
const PIT_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::PortIo, arg0: 0x40, arg1: 0x43 },
    PermissionSpec { kind: PermissionKind::IrqBind, arg0: 0, arg1: 0 },
];
const MEM_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::PhysMap, arg0: u64::MAX, arg1: u64::MAX },
    PermissionSpec { kind: PermissionKind::GraphWrite, arg0: 0, arg1: 0 },
];
const SHELL_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::GraphRead, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::GraphWrite, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::CapabilityConsume, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::ExternalSync, arg0: 0, arg1: 0 },
];
const CYPHER_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::GraphRead, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::GraphWrite, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::CapabilityConsume, arg0: 0, arg1: 0 },
];
const CHAT_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::PortIo, arg0: 0x2F8, arg1: 8 }, // COM2
    PermissionSpec { kind: PermissionKind::CapabilityConsume, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::CapabilityExport, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::ExternalSync, arg0: 0, arg1: 0 },
];
const NIM_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::CapabilityConsume, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::CapabilityExport, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::ExternalSync, arg0: 0, arg1: 0 },
];
const AI_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::GraphRead, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::GraphWrite, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::CapabilityConsume, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::CapabilityExport, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::ExternalSync, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::ScheduleHint, arg0: 0, arg1: 0 },
];
const CUDA_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::CapabilityConsume, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::CapabilityExport, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::ExternalSync, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::ScheduleHint, arg0: 0, arg1: 0 },
];
const VK_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::PortIo, arg0: 0x3E8, arg1: 8 }, // COM3 visual bridge
    PermissionSpec { kind: PermissionKind::CapabilityConsume, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::CapabilityExport, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::ExternalSync, arg0: 0, arg1: 0 },
    // ADR-012 option B: render_live_graph (k-vk-host) is the reference
    // fast-path node -- it bulk-reads node_page/edge_page once per frame
    // instead of a per-edge on_event/Subscribe dispatch. Declarative only;
    // see the equivalence-obligation harness in
    // gos-runtime-harness/tests/fast_path_snapshot.rs.
    PermissionSpec { kind: PermissionKind::FastPathSnapshot, arg0: 0, arg1: 0 },
];
const IME_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::GraphRead, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::GraphWrite, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::CapabilityConsume, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::CapabilityExport, arg0: 0, arg1: 0 },
];
const NET_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::PortIo, arg0: 0xCF8, arg1: 8 },
    PermissionSpec { kind: PermissionKind::CapabilityConsume, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::CapabilityExport, arg0: 0, arg1: 0 },
];
const GPU_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::PortIo, arg0: 0xCF8, arg1: 8 },
    PermissionSpec { kind: PermissionKind::CapabilityConsume, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::CapabilityExport, arg0: 0, arg1: 0 },
];
const MOUSE_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::PortIo, arg0: 0x60, arg1: 0x64 },
    PermissionSpec { kind: PermissionKind::IrqBind, arg0: 12, arg1: 0 },
    PermissionSpec { kind: PermissionKind::CapabilityConsume, arg0: 0, arg1: 0 },
];

const VGA_EXPORTS: &[CapabilitySpec] = &[
    CapabilitySpec { namespace: "console", name: "write", version: 1 },
    CapabilitySpec { namespace: "display", name: "pointer", version: 1 },
];
const SERIAL_EXPORTS: &[CapabilitySpec] = &[
    CapabilitySpec { namespace: "serial", name: "write", version: 1 },
];
const PMM_EXPORTS: &[CapabilitySpec] = &[
    CapabilitySpec { namespace: "memory", name: "frame_alloc", version: 1 },
];
const VMM_EXPORTS: &[CapabilitySpec] = &[
    CapabilitySpec { namespace: "memory", name: "map_page", version: 1 },
];
const HEAP_EXPORTS: &[CapabilitySpec] = &[
    CapabilitySpec { namespace: "memory", name: "alloc", version: 1 },
];
const SHELL_EXPORTS: &[CapabilitySpec] = &[
    CapabilitySpec { namespace: "shell", name: "input", version: 1 },
];
const CLIPBOARD_EXPORTS: &[CapabilitySpec] = &[
    CapabilitySpec { namespace: "clipboard", name: "buffer", version: 1 },
];
const CHAT_EXPORTS: &[CapabilitySpec] = &[
    CapabilitySpec { namespace: "chat", name: "bridge", version: 1 },
];
const NIM_EXPORTS: &[CapabilitySpec] = &[
    CapabilitySpec { namespace: "nim", name: "inference", version: 1 },
];
const AI_EXPORTS: &[CapabilitySpec] = &[
    CapabilitySpec { namespace: "ai", name: "supervisor", version: 1 },
    CapabilitySpec { namespace: "graph", name: "orchestrate", version: 1 },
];
const CUDA_EXPORTS: &[CapabilitySpec] = &[
    CapabilitySpec { namespace: "cuda", name: "bridge", version: 1 },
];
const VK_EXPORTS: &[CapabilitySpec] = &[
    CapabilitySpec { namespace: "vk", name: "bridge", version: 1 },
];
const CYPHER_EXPORTS: &[CapabilitySpec] = &[
    CapabilitySpec { namespace: "cypher", name: "query", version: 1 },
];
const IME_EXPORTS: &[CapabilitySpec] = &[
    CapabilitySpec { namespace: "ime", name: "control", version: 1 },
];
const NET_EXPORTS: &[CapabilitySpec] = &[
    CapabilitySpec { namespace: "net", name: "uplink", version: 1 },
];
const GPU_EXPORTS: &[CapabilitySpec] = &[
    CapabilitySpec { namespace: "gpu", name: "status", version: 1 },
];

const SHELL_IMPORTS: &[ImportSpec] = &[
    ImportSpec { namespace: "console", capability: "write", required: true, min_version: 1, max_version: u32::MAX },
    ImportSpec { namespace: "ime", capability: "control", required: true, min_version: 1, max_version: u32::MAX },
    ImportSpec { namespace: "ai", capability: "supervisor", required: true, min_version: 1, max_version: u32::MAX },
    ImportSpec { namespace: "cypher", capability: "query", required: true, min_version: 1, max_version: u32::MAX },
    ImportSpec { namespace: "net", capability: "uplink", required: true, min_version: 1, max_version: u32::MAX },
    ImportSpec { namespace: "cuda", capability: "bridge", required: true, min_version: 1, max_version: u32::MAX },
];
const CYPHER_IMPORTS: &[ImportSpec] = &[
    ImportSpec { namespace: "console", capability: "write", required: true, min_version: 1, max_version: u32::MAX },
];
const CUDA_IMPORTS: &[ImportSpec] = &[
    ImportSpec { namespace: "console", capability: "write", required: true, min_version: 1, max_version: u32::MAX },
    ImportSpec { namespace: "serial", capability: "write", required: true, min_version: 1, max_version: u32::MAX },
];
const VK_IMPORTS: &[ImportSpec] = &[]; // drives COM3 directly, no capability imports
const CHAT_IMPORTS: &[ImportSpec] = &[
    ImportSpec { namespace: "console", capability: "write", required: true, min_version: 1, max_version: u32::MAX },
    ImportSpec { namespace: "net",     capability: "uplink", required: false, min_version: 1, max_version: u32::MAX },
];
const NIM_IMPORTS: &[ImportSpec] = &[
    ImportSpec { namespace: "console", capability: "write", required: true, min_version: 1, max_version: u32::MAX },
    ImportSpec { namespace: "net",     capability: "uplink", required: false, min_version: 1, max_version: u32::MAX },
];
const AI_IMPORTS: &[ImportSpec] = &[
    ImportSpec { namespace: "console", capability: "write", required: true, min_version: 1, max_version: u32::MAX },
    ImportSpec { namespace: "shell", capability: "input", required: true, min_version: 1, max_version: u32::MAX },
];
const IME_IMPORTS: &[ImportSpec] = &[
    ImportSpec { namespace: "shell", capability: "input", required: true, min_version: 1, max_version: u32::MAX },
];
const NET_IMPORTS: &[ImportSpec] = &[
    ImportSpec { namespace: "console", capability: "write", required: true, min_version: 1, max_version: u32::MAX },
];
const GPU_IMPORTS: &[ImportSpec] = &[
    ImportSpec { namespace: "console", capability: "write", required: true, min_version: 1, max_version: u32::MAX },
];
const MOUSE_IMPORTS: &[ImportSpec] = &[
    ImportSpec { namespace: "display", capability: "pointer", required: true, min_version: 1, max_version: u32::MAX },
];
const PS2_IMPORTS: &[ImportSpec] = &[
    ImportSpec { namespace: "shell", capability: "input", required: true, min_version: 1, max_version: u32::MAX },
];

const DEP_PIT: &[PluginId] = &[K_PIC_ID];
const DEP_PS2: &[PluginId] = &[K_PIC_ID];
const DEP_IDT: &[PluginId] = &[K_GDT_ID, K_PIT_ID, K_PS2_ID];
const DEP_VMM: &[PluginId] = &[K_PMM_ID];
const DEP_HEAP: &[PluginId] = &[K_PMM_ID, K_VMM_ID];
const DEP_NET: &[PluginId] = &[K_VGA_ID];
const DEP_GPU: &[PluginId] = &[K_VGA_ID];
const DEP_MOUSE: &[PluginId] = &[K_VGA_ID, K_PS2_ID, K_IDT_ID];
const DEP_CYPHER: &[PluginId] = &[K_VGA_ID];
const DEP_CUDA: &[PluginId] = &[K_VGA_ID, K_SERIAL_ID];
const DEP_SHELL: &[PluginId] = &[K_VGA_ID, K_PS2_ID, K_HEAP_ID, K_IME_ID, K_NET_ID, K_CYPHER_ID, K_CUDA_ID];
const DEP_CHAT: &[PluginId] = &[K_VGA_ID, K_NET_ID];
const DEP_NIM:  &[PluginId] = &[K_VGA_ID, K_NET_ID];
const DEP_VK:   &[PluginId] = &[];
const DEP_AI: &[PluginId] = &[K_SHELL_ID];

const MOD_DEP_PIT: &[ModuleDependencySpec] = &[ModuleDependencySpec {
    module_id: module_id(K_PIC_ID),
    required: true,
}];
const MOD_DEP_PS2: &[ModuleDependencySpec] = &[ModuleDependencySpec {
    module_id: module_id(K_PIC_ID),
    required: true,
}];
const MOD_DEP_IDT: &[ModuleDependencySpec] = &[
    ModuleDependencySpec {
        module_id: module_id(K_GDT_ID),
        required: true,
    },
    ModuleDependencySpec {
        module_id: module_id(K_PIT_ID),
        required: true,
    },
    ModuleDependencySpec {
        module_id: module_id(K_PS2_ID),
        required: true,
    },
];
const MOD_DEP_VMM: &[ModuleDependencySpec] = &[ModuleDependencySpec {
    module_id: module_id(K_PMM_ID),
    required: true,
}];
const MOD_DEP_HEAP: &[ModuleDependencySpec] = &[
    ModuleDependencySpec {
        module_id: module_id(K_PMM_ID),
        required: true,
    },
    ModuleDependencySpec {
        module_id: module_id(K_VMM_ID),
        required: true,
    },
];
const MOD_DEP_NET: &[ModuleDependencySpec] = &[ModuleDependencySpec {
    module_id: module_id(K_VGA_ID),
    required: true,
}];
const MOD_DEP_GPU: &[ModuleDependencySpec] = &[ModuleDependencySpec {
    module_id: module_id(K_VGA_ID),
    required: true,
}];
const MOD_DEP_MOUSE: &[ModuleDependencySpec] = &[
    ModuleDependencySpec {
        module_id: module_id(K_VGA_ID),
        required: true,
    },
    ModuleDependencySpec {
        module_id: module_id(K_PS2_ID),
        required: true,
    },
    ModuleDependencySpec {
        module_id: module_id(K_IDT_ID),
        required: true,
    },
];
const MOD_DEP_CYPHER: &[ModuleDependencySpec] = &[ModuleDependencySpec {
    module_id: module_id(K_VGA_ID),
    required: true,
}];
const MOD_DEP_CUDA: &[ModuleDependencySpec] = &[
    ModuleDependencySpec {
        module_id: module_id(K_VGA_ID),
        required: true,
    },
    ModuleDependencySpec {
        module_id: module_id(K_SERIAL_ID),
        required: true,
    },
];
const MOD_DEP_VK: &[ModuleDependencySpec] = &[];
const MOD_DEP_SHELL: &[ModuleDependencySpec] = &[
    ModuleDependencySpec {
        module_id: module_id(K_VGA_ID),
        required: true,
    },
    ModuleDependencySpec {
        module_id: module_id(K_PS2_ID),
        required: true,
    },
    ModuleDependencySpec {
        module_id: module_id(K_HEAP_ID),
        required: true,
    },
    ModuleDependencySpec {
        module_id: module_id(K_IME_ID),
        required: true,
    },
    ModuleDependencySpec {
        module_id: module_id(K_NET_ID),
        required: true,
    },
    ModuleDependencySpec {
        module_id: module_id(K_CYPHER_ID),
        required: true,
    },
    ModuleDependencySpec {
        module_id: module_id(K_CUDA_ID),
        required: true,
    },
];
const MOD_DEP_CHAT: &[ModuleDependencySpec] = &[
    ModuleDependencySpec { module_id: module_id(K_VGA_ID), required: true },
    ModuleDependencySpec { module_id: module_id(K_NET_ID), required: false },
];
const MOD_DEP_COMPAT: &[ModuleDependencySpec] = &[
    ModuleDependencySpec { module_id: module_id(K_HEAP_ID), required: true },
    ModuleDependencySpec { module_id: module_id(K_IDT_ID), required: true },
];
const MOD_DEP_DESK: &[ModuleDependencySpec] = &[
    ModuleDependencySpec { module_id: module_id(K_COMPAT_ID), required: true },
    ModuleDependencySpec { module_id: module_id(K_HEAP_ID), required: true },
    ModuleDependencySpec { module_id: module_id(K_PS2_ID), required: true },
    ModuleDependencySpec { module_id: module_id(K_MOUSE_ID), required: true },
    ModuleDependencySpec { module_id: module_id(K_IME_ID), required: true },
    ModuleDependencySpec { module_id: module_id(K_SHELL_ID), required: true },
];
const MOD_DEP_NIM: &[ModuleDependencySpec] = &[
    ModuleDependencySpec { module_id: module_id(K_VGA_ID), required: true },
    ModuleDependencySpec { module_id: module_id(K_NET_ID), required: false },
];
const MOD_DEP_AI: &[ModuleDependencySpec] = &[ModuleDependencySpec {
    module_id: module_id(K_SHELL_ID),
    required: true,
}];

const PANIC_MANIFEST: PluginManifest = manifest_with_nodes(
    K_PANIC_ID,
    "K_PANIC",
    &[],
    NONE_PERMS,
    &[],
    &[],
    PANIC_NODE_SPECS,
);
const SERIAL_MANIFEST: PluginManifest = manifest_with_nodes(
    K_SERIAL_ID,
    "K_SERIAL",
    &[],
    SERIAL_PERMS,
    SERIAL_EXPORTS,
    &[],
    SERIAL_NODE_SPECS,
);
const K_PANIC_NODE_ID: gos_protocol::NodeId = derive_node_id(K_PANIC_ID, "panic.entry");
const K_SERIAL_NODE_ID: gos_protocol::NodeId = derive_node_id(K_SERIAL_ID, "serial.entry");
const K_GDT_NODE_ID: gos_protocol::NodeId = derive_node_id(K_GDT_ID, "gdt.entry");
const K_CPUID_NODE_ID: gos_protocol::NodeId = derive_node_id(K_CPUID_ID, "cpuid.entry");
const K_PIC_NODE_ID: gos_protocol::NodeId = derive_node_id(K_PIC_ID, "pic.entry");
const K_PIT_NODE_ID: gos_protocol::NodeId = derive_node_id(K_PIT_ID, "pit.entry");
const K_IDT_NODE_ID: gos_protocol::NodeId = derive_node_id(K_IDT_ID, "idt.entry");
const K_PS2_NODE_ID: gos_protocol::NodeId = derive_node_id(K_PS2_ID, "ps2.entry");
const K_PMM_NODE_ID: gos_protocol::NodeId = derive_node_id(K_PMM_ID, "pmm.entry");
const K_VMM_NODE_ID: gos_protocol::NodeId = derive_node_id(K_VMM_ID, "vmm.entry");
const K_HEAP_NODE_ID: gos_protocol::NodeId = derive_node_id(K_HEAP_ID, "heap.entry");
const K_VGA_NODE_ID: gos_protocol::NodeId = derive_node_id(K_VGA_ID, "vga.entry");
const K_IME_NODE_ID: gos_protocol::NodeId = derive_node_id(K_IME_ID, "ime.router");
const K_NET_NODE_ID: gos_protocol::NodeId = derive_node_id(K_NET_ID, "net.uplink");
const K_VIRTIO_GPU_NODE_ID: gos_protocol::NodeId = derive_node_id(K_VIRTIO_GPU_ID, "gpu.display");
const K_MOUSE_NODE_ID: gos_protocol::NodeId = derive_node_id(K_MOUSE_ID, "mouse.pointer");
const K_CYPHER_NODE_ID: gos_protocol::NodeId = derive_node_id(K_CYPHER_ID, "cypher.query");
const K_CUDA_NODE_ID: gos_protocol::NodeId = derive_node_id(K_CUDA_ID, "cuda.bridge");
const K_SHELL_NODE_ID: gos_protocol::NodeId = derive_node_id(K_SHELL_ID, "shell.entry");
const K_THEME_WABI_NODE_ID: gos_protocol::NodeId = derive_node_id(K_SHELL_ID, "theme.wabi");
const K_THEME_SHOJI_NODE_ID: gos_protocol::NodeId = derive_node_id(K_SHELL_ID, "theme.shoji");
const K_THEME_CURRENT_NODE_ID: gos_protocol::NodeId = derive_node_id(K_SHELL_ID, "theme.current");
const K_CLIPBOARD_NODE_ID: gos_protocol::NodeId = derive_node_id(K_SHELL_ID, "clipboard.mount");
const K_PACKAGES_ROOT_NODE_ID: gos_protocol::NodeId = derive_node_id(K_SHELL_ID, "packages.root");
const K_AI_NODE_ID: gos_protocol::NodeId = derive_node_id(K_AI_ID, "ai.supervisor");
const K_CHAT_NODE_ID: gos_protocol::NodeId = derive_node_id(K_CHAT_ID, "chat.bridge");
const K_NIM_NODE_ID:  gos_protocol::NodeId = derive_node_id(K_NIM_ID,  "nim.inference");
const K_DESK_NODE_ID: gos_protocol::NodeId = derive_node_id(K_DESK_ID, "scene.view");
const K_COMPAT_NODE_ID: gos_protocol::NodeId = derive_node_id(K_COMPAT_ID, "compat.linux");
const K_VK_NODE_ID:   gos_protocol::NodeId = derive_node_id(K_VK_ID,   "vk.bridge");

const PANIC_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_PANIC_NODE_ID,
    local_node_key: "panic.entry",
    node_type: RuntimeNodeType::Service,
    entry_policy: EntryPolicy::Bootstrap,
    executor_id: k_panic::EXECUTOR_ID,
    state_schema_hash: 0x2001,
    permissions: NONE_PERMS,
    exports: &[],
    vector_ref: None,
}];

const SERIAL_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_SERIAL_NODE_ID,
    local_node_key: "serial.entry",
    node_type: RuntimeNodeType::Driver,
    entry_policy: EntryPolicy::Bootstrap,
    executor_id: k_serial::EXECUTOR_ID,
    state_schema_hash: 0x2002,
    permissions: SERIAL_PERMS,
    exports: SERIAL_EXPORTS,
    vector_ref: None,
}];

const GDT_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_GDT_NODE_ID,
    local_node_key: "gdt.entry",
    node_type: RuntimeNodeType::Service,
    entry_policy: EntryPolicy::Bootstrap,
    executor_id: k_gdt::EXECUTOR_ID,
    state_schema_hash: 0x2004,
    permissions: MEM_PERMS,
    exports: &[],
    vector_ref: None,
}];

const CPUID_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_CPUID_NODE_ID,
    local_node_key: "cpuid.entry",
    node_type: RuntimeNodeType::Service,
    entry_policy: EntryPolicy::Bootstrap,
    executor_id: k_cpuid::EXECUTOR_ID,
    state_schema_hash: 0x2005,
    permissions: NONE_PERMS,
    exports: &[],
    vector_ref: None,
}];

const PIC_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_PIC_NODE_ID,
    local_node_key: "pic.entry",
    node_type: RuntimeNodeType::Driver,
    entry_policy: EntryPolicy::Bootstrap,
    executor_id: k_pic::EXECUTOR_ID,
    state_schema_hash: 0x2006,
    permissions: PIC_PERMS,
    exports: &[],
    vector_ref: None,
}];

const PIT_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_PIT_NODE_ID,
    local_node_key: "pit.entry",
    node_type: RuntimeNodeType::Driver,
    entry_policy: EntryPolicy::Bootstrap,
    executor_id: k_pit::EXECUTOR_ID,
    state_schema_hash: 0x2007,
    permissions: PIT_PERMS,
    exports: &[],
    vector_ref: None,
}];

const IDT_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_IDT_NODE_ID,
    local_node_key: "idt.entry",
    node_type: RuntimeNodeType::Service,
    entry_policy: EntryPolicy::Bootstrap,
    executor_id: k_idt::EXECUTOR_ID,
    state_schema_hash: 0x2009,
    permissions: IRQ_PERMS,
    exports: &[],
    vector_ref: None,
}];

const PS2_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_PS2_NODE_ID,
    local_node_key: "ps2.entry",
    node_type: RuntimeNodeType::Driver,
    entry_policy: EntryPolicy::Bootstrap,
    executor_id: k_ps2::EXECUTOR_ID,
    state_schema_hash: 0x2008,
    permissions: PS2_PERMS,
    exports: &[],
    vector_ref: None,
}];

const PMM_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_PMM_NODE_ID,
    local_node_key: "pmm.entry",
    node_type: RuntimeNodeType::Service,
    entry_policy: EntryPolicy::Bootstrap,
    executor_id: k_pmm::EXECUTOR_ID,
    state_schema_hash: 0x200A,
    permissions: MEM_PERMS,
    exports: PMM_EXPORTS,
    vector_ref: None,
}];

const VMM_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_VMM_NODE_ID,
    local_node_key: "vmm.entry",
    node_type: RuntimeNodeType::Service,
    entry_policy: EntryPolicy::Bootstrap,
    executor_id: k_vmm::EXECUTOR_ID,
    state_schema_hash: 0x200B,
    permissions: MEM_PERMS,
    exports: VMM_EXPORTS,
    vector_ref: None,
}];

const HEAP_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_HEAP_NODE_ID,
    local_node_key: "heap.entry",
    node_type: RuntimeNodeType::Service,
    entry_policy: EntryPolicy::Bootstrap,
    executor_id: k_heap::EXECUTOR_ID,
    state_schema_hash: 0x200C,
    permissions: MEM_PERMS,
    exports: HEAP_EXPORTS,
    vector_ref: None,
}];

const VGA_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_VGA_NODE_ID,
    local_node_key: "vga.entry",
    node_type: RuntimeNodeType::Driver,
    entry_policy: EntryPolicy::Bootstrap,
    executor_id: k_vga::EXECUTOR_ID,
    state_schema_hash: 0x2003,
    permissions: VGA_PERMS,
    exports: VGA_EXPORTS,
    vector_ref: None,
}];

const IME_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_IME_NODE_ID,
    local_node_key: "ime.router",
    node_type: RuntimeNodeType::Router,
    entry_policy: EntryPolicy::OnDemand,
    executor_id: k_ime::EXECUTOR_ID,
    state_schema_hash: 0x2011,
    permissions: IME_PERMS,
    exports: IME_EXPORTS,
    vector_ref: None,
}];

const NET_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_NET_NODE_ID,
    local_node_key: "net.uplink",
    node_type: RuntimeNodeType::Driver,
    entry_policy: EntryPolicy::Background,
    executor_id: k_net::EXECUTOR_ID,
    state_schema_hash: 0x2015,
    permissions: NET_PERMS,
    exports: NET_EXPORTS,
    vector_ref: None,
}];

const GPU_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_VIRTIO_GPU_NODE_ID,
    local_node_key: "gpu.display",
    node_type: RuntimeNodeType::Driver,
    entry_policy: EntryPolicy::Background,
    executor_id: k_virtio_gpu::EXECUTOR_ID,
    state_schema_hash: 0x2021,
    permissions: GPU_PERMS,
    exports: GPU_EXPORTS,
    vector_ref: None,
}];

const MOUSE_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_MOUSE_NODE_ID,
    local_node_key: "mouse.pointer",
    node_type: RuntimeNodeType::Driver,
    entry_policy: EntryPolicy::Background,
    executor_id: k_mouse::EXECUTOR_ID,
    state_schema_hash: 0x2013,
    permissions: MOUSE_PERMS,
    exports: &[],
    vector_ref: None,
}];

const CYPHER_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_CYPHER_NODE_ID,
    local_node_key: "cypher.query",
    node_type: RuntimeNodeType::Router,
    entry_policy: EntryPolicy::OnDemand,
    executor_id: k_cypher::EXECUTOR_ID,
    state_schema_hash: 0x2014,
    permissions: CYPHER_PERMS,
    exports: CYPHER_EXPORTS,
    vector_ref: None,
}];

const CUDA_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_CUDA_NODE_ID,
    local_node_key: "cuda.bridge",
    node_type: RuntimeNodeType::Compute,
    entry_policy: EntryPolicy::Background,
    executor_id: k_cuda_host::EXECUTOR_ID,
    state_schema_hash: 0x2016,
    permissions: CUDA_PERMS,
    exports: CUDA_EXPORTS,
    vector_ref: None,
}];

const VK_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_VK_NODE_ID,
    local_node_key: "vk.bridge",
    node_type: RuntimeNodeType::Compute,
    entry_policy: EntryPolicy::Background,
    executor_id: k_vk_host::EXECUTOR_ID,
    state_schema_hash: 0x2022,
    permissions: VK_PERMS,
    exports: VK_EXPORTS,
    vector_ref: None,
}];

const SHELL_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_SHELL_NODE_ID,
    local_node_key: "shell.entry",
    node_type: RuntimeNodeType::PluginEntry,
    entry_policy: EntryPolicy::Manual,
    executor_id: k_shell::EXECUTOR_ID,
    state_schema_hash: 0x200E,
    permissions: SHELL_PERMS,
    exports: SHELL_EXPORTS,
    vector_ref: None,
}, NodeSpec {
    node_id: K_THEME_CURRENT_NODE_ID,
    local_node_key: "theme.current",
    node_type: RuntimeNodeType::Vector,
    entry_policy: EntryPolicy::Manual,
    executor_id: k_shell::THEME_EXECUTOR_ID,
    state_schema_hash: 0x2019,
    permissions: SHELL_PERMS,
    exports: &[],
    vector_ref: None,
}, NodeSpec {
    node_id: K_CLIPBOARD_NODE_ID,
    local_node_key: "clipboard.mount",
    node_type: RuntimeNodeType::Service,
    entry_policy: EntryPolicy::OnDemand,
    executor_id: k_shell::CLIPBOARD_EXECUTOR_ID,
    state_schema_hash: 0x2020,
    permissions: SHELL_PERMS,
    exports: CLIPBOARD_EXPORTS,
    vector_ref: None,
}, NodeSpec {
    // ADR-016 option A — the mount anchor `gpm install` hangs each
    // package's provisional node off of. Passive: no permissions/exports
    // of its own, matching the all-None PACKAGES_EXECUTOR_VTABLE.
    node_id: K_PACKAGES_ROOT_NODE_ID,
    local_node_key: "packages.root",
    node_type: RuntimeNodeType::Service,
    entry_policy: EntryPolicy::Manual,
    executor_id: k_shell::PACKAGES_EXECUTOR_ID,
    state_schema_hash: 0x2023,
    permissions: &[],
    exports: &[],
    vector_ref: None,
}, NodeSpec {
    node_id: K_THEME_WABI_NODE_ID,
    local_node_key: "theme.wabi",
    node_type: RuntimeNodeType::Vector,
    entry_policy: EntryPolicy::Manual,
    executor_id: k_shell::THEME_EXECUTOR_ID,
    state_schema_hash: 0x2017,
    permissions: SHELL_PERMS,
    exports: &[],
    vector_ref: None,
}, NodeSpec {
    node_id: K_THEME_SHOJI_NODE_ID,
    local_node_key: "theme.shoji",
    node_type: RuntimeNodeType::Vector,
    entry_policy: EntryPolicy::Manual,
    executor_id: k_shell::THEME_EXECUTOR_ID,
    state_schema_hash: 0x2018,
    permissions: SHELL_PERMS,
    exports: &[],
    vector_ref: None,
}];

const AI_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_AI_NODE_ID,
    local_node_key: "ai.supervisor",
    node_type: RuntimeNodeType::Aggregator,
    entry_policy: EntryPolicy::Background,
    executor_id: k_ai::EXECUTOR_ID,
    state_schema_hash: 0x2011,
    permissions: AI_PERMS,
    exports: AI_EXPORTS,
    vector_ref: None,
}];

const CHAT_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_CHAT_NODE_ID,
    local_node_key: "chat.bridge",
    node_type: RuntimeNodeType::Service,
    entry_policy: EntryPolicy::OnDemand,
    executor_id: k_chat::EXECUTOR_ID,
    state_schema_hash: 0x2010,
    permissions: CHAT_PERMS,
    exports: CHAT_EXPORTS,
    vector_ref: None,
}];
const NIM_NODE_SPECS: &[NodeSpec] = &[NodeSpec {
    node_id: K_NIM_NODE_ID,
    local_node_key: "nim.inference",
    node_type: RuntimeNodeType::Compute,
    entry_policy: EntryPolicy::OnDemand,
    executor_id: k_nim::EXECUTOR_ID,
    state_schema_hash: 0x2021,
    permissions: NIM_PERMS,
    exports: NIM_EXPORTS,
    vector_ref: None,
}];

const PANIC_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_panic::NODE_VEC,
    local_node_key: "panic.entry",
    executor: k_panic::EXECUTOR_VTABLE,
}];

const SERIAL_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_serial::NODE_VEC,
    local_node_key: "serial.entry",
    executor: k_serial::EXECUTOR_VTABLE,
}];

const GDT_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_gdt::NODE_VEC,
    local_node_key: "gdt.entry",
    executor: k_gdt::EXECUTOR_VTABLE,
}];

const CPUID_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_cpuid::NODE_VEC,
    local_node_key: "cpuid.entry",
    executor: k_cpuid::EXECUTOR_VTABLE,
}];

const PIC_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_pic::NODE_VEC,
    local_node_key: "pic.entry",
    executor: k_pic::EXECUTOR_VTABLE,
}];

const PIT_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_pit::NODE_VEC,
    local_node_key: "pit.entry",
    executor: k_pit::EXECUTOR_VTABLE,
}];

const IDT_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_idt::NODE_VEC,
    local_node_key: "idt.entry",
    executor: k_idt::EXECUTOR_VTABLE,
}];

const PS2_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_ps2::NODE_VEC,
    local_node_key: "ps2.entry",
    executor: k_ps2::EXECUTOR_VTABLE,
}];

const PMM_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_pmm::NODE_VEC,
    local_node_key: "pmm.entry",
    executor: k_pmm::EXECUTOR_VTABLE,
}];

const VMM_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_vmm::NODE_VEC,
    local_node_key: "vmm.entry",
    executor: k_vmm::EXECUTOR_VTABLE,
}];

const HEAP_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_heap::NODE_VEC,
    local_node_key: "heap.entry",
    executor: k_heap::EXECUTOR_VTABLE,
}];

const VGA_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_vga::NODE_VEC,
    local_node_key: "vga.entry",
    executor: k_vga::EXECUTOR_VTABLE,
}];

const IME_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_ime::NODE_VEC,
    local_node_key: "ime.router",
    executor: k_ime::EXECUTOR_VTABLE,
}];

const NET_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_net::NODE_VEC,
    local_node_key: "net.uplink",
    executor: k_net::EXECUTOR_VTABLE,
}];

const GPU_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_virtio_gpu::NODE_VEC,
    local_node_key: "gpu.display",
    executor: k_virtio_gpu::EXECUTOR_VTABLE,
}];

const MOUSE_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_mouse::NODE_VEC,
    local_node_key: "mouse.pointer",
    executor: k_mouse::EXECUTOR_VTABLE,
}];

const CYPHER_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_cypher::NODE_VEC,
    local_node_key: "cypher.query",
    executor: k_cypher::EXECUTOR_VTABLE,
}];

const CUDA_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_cuda_host::NODE_VEC,
    local_node_key: "cuda.bridge",
    executor: k_cuda_host::EXECUTOR_VTABLE,
}];

const VK_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_vk_host::NODE_VEC,
    local_node_key: "vk.bridge",
    executor: k_vk_host::EXECUTOR_VTABLE,
}];

const SHELL_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_shell::NODE_VEC,
    local_node_key: "shell.entry",
    executor: k_shell::EXECUTOR_VTABLE,
}, NativeNodeBinding {
    vector: k_shell::THEME_CURRENT_NODE_VEC,
    local_node_key: "theme.current",
    executor: k_shell::THEME_EXECUTOR_VTABLE,
}, NativeNodeBinding {
    vector: k_shell::CLIPBOARD_NODE_VEC,
    local_node_key: "clipboard.mount",
    executor: k_shell::CLIPBOARD_EXECUTOR_VTABLE,
}, NativeNodeBinding {
    vector: k_shell::PACKAGES_ROOT_NODE_VEC,
    local_node_key: "packages.root",
    executor: k_shell::PACKAGES_EXECUTOR_VTABLE,
}, NativeNodeBinding {
    vector: k_shell::THEME_WABI_NODE_VEC,
    local_node_key: "theme.wabi",
    executor: k_shell::THEME_EXECUTOR_VTABLE,
}, NativeNodeBinding {
    vector: k_shell::THEME_SHOJI_NODE_VEC,
    local_node_key: "theme.shoji",
    executor: k_shell::THEME_EXECUTOR_VTABLE,
}, NativeNodeBinding {
    vector: k_shell::PALETTE_CYAN_NODE_VEC,
    local_node_key: "palette.cyan",
    executor: k_shell::PALETTE_EXECUTOR_VTABLE,
}, NativeNodeBinding {
    vector: k_shell::PALETTE_GOLD_NODE_VEC,
    local_node_key: "palette.gold",
    executor: k_shell::PALETTE_EXECUTOR_VTABLE,
}];

const AI_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_ai::NODE_VEC,
    local_node_key: "ai.supervisor",
    executor: k_ai::EXECUTOR_VTABLE,
}];

const CHAT_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_chat::NODE_VEC,
    local_node_key: "chat.bridge",
    executor: k_chat::EXECUTOR_VTABLE,
}];
const COMPAT_NATIVE_NODES: &[NativeNodeBinding] = &[
    compat_binding(k_compat::LINUX_VEC, "compat.linux"),
    compat_binding(k_compat::WINDOWS_VEC, "compat.windows"),
    compat_binding(k_compat::CONSOLE_VEC, "compat.console"),
];
const fn compat_binding(vector: gos_protocol::VectorAddress, local_node_key: &'static str) -> NativeNodeBinding {
    NativeNodeBinding { vector, local_node_key, executor: k_compat::EXECUTOR_VTABLE }
}
const DESK_NATIVE_NODES: &[NativeNodeBinding] = &[
    desk_binding(k_desk::NODE_VEC, "scene.view"),
    desk_binding(k_desk::FOCUS_VEC, "input.focus"),
    desk_binding(k_desk::FILES_VEC, "files.store"),
    desk_binding(k_desk::EDITOR_VEC, "editor.entry"),
    desk_binding(k_desk::DISK_VEC, "disk.volume"),
];
const fn desk_binding(vector: gos_protocol::VectorAddress, local_node_key: &'static str) -> NativeNodeBinding {
    NativeNodeBinding { vector, local_node_key, executor: k_desk::EXECUTOR_VTABLE }
}
const NIM_NATIVE_NODES: &[NativeNodeBinding] = &[NativeNodeBinding {
    vector: k_nim::NODE_VEC,
    local_node_key: "nim.inference",
    executor: k_nim::EXECUTOR_VTABLE,
}];

const VGA_MANIFEST: PluginManifest = manifest_with_nodes(
    K_VGA_ID,
    "K_VGA",
    &[],
    VGA_PERMS,
    VGA_EXPORTS,
    &[],
    VGA_NODE_SPECS,
);
const GDT_MANIFEST: PluginManifest = manifest_with_nodes(
    K_GDT_ID,
    "K_GDT",
    &[],
    MEM_PERMS,
    &[],
    &[],
    GDT_NODE_SPECS,
);
const CPUID_MANIFEST: PluginManifest = manifest_with_nodes(
    K_CPUID_ID,
    "K_CPUID",
    &[],
    NONE_PERMS,
    &[],
    &[],
    CPUID_NODE_SPECS,
);
const PIC_MANIFEST: PluginManifest = manifest_with_nodes(
    K_PIC_ID,
    "K_PIC",
    &[],
    PIC_PERMS,
    &[],
    &[],
    PIC_NODE_SPECS,
);
const PIT_MANIFEST: PluginManifest = manifest_with_nodes(K_PIT_ID, "K_PIT", DEP_PIT, PIT_PERMS, &[], &[], PIT_NODE_SPECS);
const PS2_MANIFEST: PluginManifest = manifest_with_nodes(
    K_PS2_ID,
    "K_PS2",
    DEP_PS2,
    PS2_PERMS,
    &[],
    PS2_IMPORTS,
    PS2_NODE_SPECS,
);
const IDT_MANIFEST: PluginManifest = manifest_with_nodes(
    K_IDT_ID,
    "K_IDT",
    DEP_IDT,
    IRQ_PERMS,
    &[],
    &[],
    IDT_NODE_SPECS,
);
const PMM_MANIFEST: PluginManifest = manifest_with_nodes(
    K_PMM_ID,
    "K_PMM",
    &[],
    MEM_PERMS,
    PMM_EXPORTS,
    &[],
    PMM_NODE_SPECS,
);
const VMM_MANIFEST: PluginManifest = manifest_with_nodes(
    K_VMM_ID,
    "K_VMM",
    DEP_VMM,
    MEM_PERMS,
    VMM_EXPORTS,
    &[],
    VMM_NODE_SPECS,
);
const HEAP_MANIFEST: PluginManifest = manifest_with_nodes(
    K_HEAP_ID,
    "K_HEAP",
    DEP_HEAP,
    MEM_PERMS,
    HEAP_EXPORTS,
    &[],
    HEAP_NODE_SPECS,
);
const IME_MANIFEST: PluginManifest = manifest_with_nodes(
    K_IME_ID,
    "K_IME",
    &[],
    IME_PERMS,
    IME_EXPORTS,
    IME_IMPORTS,
    IME_NODE_SPECS,
);
const NET_MANIFEST: PluginManifest = manifest_with_nodes(
    K_NET_ID,
    "K_NET",
    DEP_NET,
    NET_PERMS,
    NET_EXPORTS,
    NET_IMPORTS,
    NET_NODE_SPECS,
);
const GPU_MANIFEST: PluginManifest = manifest_with_nodes(
    K_VIRTIO_GPU_ID,
    "K_VIRTIO_GPU",
    DEP_GPU,
    GPU_PERMS,
    GPU_EXPORTS,
    GPU_IMPORTS,
    GPU_NODE_SPECS,
);
const MOUSE_MANIFEST: PluginManifest = manifest_with_nodes(
    K_MOUSE_ID,
    "K_MOUSE",
    DEP_MOUSE,
    MOUSE_PERMS,
    &[],
    MOUSE_IMPORTS,
    MOUSE_NODE_SPECS,
);
const CYPHER_MANIFEST: PluginManifest = manifest_with_nodes(
    K_CYPHER_ID,
    "K_CYPHER",
    DEP_CYPHER,
    CYPHER_PERMS,
    CYPHER_EXPORTS,
    CYPHER_IMPORTS,
    CYPHER_NODE_SPECS,
);
const CUDA_MANIFEST: PluginManifest = manifest_with_nodes(
    K_CUDA_ID,
    "K_CUDA",
    DEP_CUDA,
    CUDA_PERMS,
    CUDA_EXPORTS,
    CUDA_IMPORTS,
    CUDA_NODE_SPECS,
);
const VK_MANIFEST: PluginManifest = manifest_with_nodes(
    K_VK_ID,
    "K_VK",
    DEP_VK,
    VK_PERMS,
    VK_EXPORTS,
    VK_IMPORTS,
    VK_NODE_SPECS,
);
const SHELL_MANIFEST: PluginManifest = manifest_with_nodes(
    K_SHELL_ID,
    "K_SHELL",
    DEP_SHELL,
    SHELL_PERMS,
    SHELL_EXPORTS,
    SHELL_IMPORTS,
    SHELL_NODE_SPECS,
);
const AI_MANIFEST: PluginManifest = manifest_with_nodes(
    K_AI_ID,
    "K_AI",
    DEP_AI,
    AI_PERMS,
    AI_EXPORTS,
    AI_IMPORTS,
    AI_NODE_SPECS,
);
const CHAT_MANIFEST: PluginManifest = manifest_with_nodes(
    K_CHAT_ID,
    "K_CHAT",
    DEP_CHAT,
    CHAT_PERMS,
    CHAT_EXPORTS,
    CHAT_IMPORTS,
    CHAT_NODE_SPECS,
);
const NIM_MANIFEST: PluginManifest = manifest_with_nodes(
    K_NIM_ID,
    "K_NIM",
    DEP_NIM,
    NIM_PERMS,
    NIM_EXPORTS,
    NIM_IMPORTS,
    NIM_NODE_SPECS,
);

const fn module_id(plugin_id: PluginId) -> ModuleId {
    ModuleId::new(plugin_id.0)
}

const fn module_descriptor(
    plugin_id: PluginId,
    name: &'static str,
    dependencies: &'static [ModuleDependencySpec],
    permissions: &'static [PermissionSpec],
    exports: &'static [CapabilitySpec],
    imports: &'static [ImportSpec],
    fault_policy: ModuleFaultPolicy,
) -> ModuleDescriptor {
    module_descriptor_with_flags(
        plugin_id, name, dependencies, permissions, exports, imports, fault_policy, 0,
    )
}

/// Phase G.1 — App-tier descriptor.  Sets `MODULE_FLAG_APP` so the
/// supervisor + builtin_bundle can tell at-a-glance which modules
/// run lazily (signal-driven post-interrupts) vs. synchronously
/// during boot init.
const fn module_descriptor_app(
    plugin_id: PluginId,
    name: &'static str,
    dependencies: &'static [ModuleDependencySpec],
    permissions: &'static [PermissionSpec],
    exports: &'static [CapabilitySpec],
    imports: &'static [ImportSpec],
    fault_policy: ModuleFaultPolicy,
) -> ModuleDescriptor {
    module_descriptor_with_flags(
        plugin_id,
        name,
        dependencies,
        permissions,
        exports,
        imports,
        fault_policy,
        gos_protocol::MODULE_FLAG_APP,
    )
}

#[allow(clippy::too_many_arguments)]
const fn module_descriptor_with_flags(
    plugin_id: PluginId,
    name: &'static str,
    dependencies: &'static [ModuleDependencySpec],
    permissions: &'static [PermissionSpec],
    exports: &'static [CapabilitySpec],
    imports: &'static [ImportSpec],
    fault_policy: ModuleFaultPolicy,
    flags: u64,
) -> ModuleDescriptor {
    ModuleDescriptor {
        abi_version: MODULE_ABI_VERSION,
        module_id: module_id(plugin_id),
        name,
        version: 1,
        image_format: ModuleImageFormat::Builtin,
        fault_policy,
        dependencies,
        permissions,
        exports,
        imports,
        segments: &[],
        entry: ModuleEntryPoint::NONE,
        signature: None,
        flags,
        image_bytes: &[],
    }
}

const fn manifest_with_nodes(
    plugin_id: PluginId,
    name: &'static str,
    depends_on: &'static [PluginId],
    permissions: &'static [PermissionSpec],
    exports: &'static [CapabilitySpec],
    imports: &'static [ImportSpec],
    nodes: &'static [NodeSpec],
) -> PluginManifest {
    PluginManifest {
        abi_version: gos_protocol::GOS_ABI_VERSION,
        plugin_id,
        name,
        version: 1,
        depends_on,
        permissions,
        exports,
        imports,
        nodes,
        edges: &[],
        signature: None,
        policy_hash: [0; 16],
    }
}

// ── V2.6 Boot Manifest Static Graph ──────────────────────────────────────────
//
// Each entry is an `EdgeAbsent(Depend)` rule.  The pattern fires when the
// expected Depend edge is MISSING from the runtime graph.  The action is an
// `AddEdge(Depend)` mutation that re-creates the missing edge.
//
// After `synchronize_manifest_graph` runs imperatively, ALL of these edges
// should already be present.  `verify_boot_manifest_graph()` calls this array
// as a self-healing safety net: any rule that fires means an edge was missed by
// the imperative pass (a bug), and the rule auto-repairs it before the system
// transitions to steady state.
//
// Rules also serve as the canonical machine-readable boot dependency spec:
// scramble `BUILTIN_MODULES` order, the runtime graph must still converge to
// the same edge set (tested by `gos-boot-harness`).

const fn boot_dep_rule(from: gos_protocol::NodeId, to: gos_protocol::NodeId, label: [u8; 16]) -> RewriteRule {
    RewriteRule {
        pattern: RewritePattern::EdgeAbsent { from, to, kind: ReceptiveEdgeKind::Depend },
        guard: None,
        action: RewriteAction {
            mutation: CypherMutation::AddEdge { from, to, edge_kind: ReceptiveEdgeKind::Depend },
            source: *b"boot.manifest\0\0\0",
        },
        label,
    }
}

pub const BOOT_MANIFEST_RULE_COUNT: usize = 36;

static BOOT_MANIFEST_RULES: [RewriteRule; BOOT_MANIFEST_RULE_COUNT] = [
    // PIT depends on PIC
    boot_dep_rule(K_PIT_NODE_ID,    K_PIC_NODE_ID,    *b"dep.PIT.PIC\0\0\0\0\0"),
    // PS2 depends on PIC
    boot_dep_rule(K_PS2_NODE_ID,    K_PIC_NODE_ID,    *b"dep.PS2.PIC\0\0\0\0\0"),
    // IDT depends on GDT, PIT, PS2
    boot_dep_rule(K_IDT_NODE_ID,    K_GDT_NODE_ID,    *b"dep.IDT.GDT\0\0\0\0\0"),
    boot_dep_rule(K_IDT_NODE_ID,    K_PIT_NODE_ID,    *b"dep.IDT.PIT\0\0\0\0\0"),
    boot_dep_rule(K_IDT_NODE_ID,    K_PS2_NODE_ID,    *b"dep.IDT.PS2\0\0\0\0\0"),
    // VMM depends on PMM
    boot_dep_rule(K_VMM_NODE_ID,    K_PMM_NODE_ID,    *b"dep.VMM.PMM\0\0\0\0\0"),
    // HEAP depends on PMM, VMM
    boot_dep_rule(K_HEAP_NODE_ID,   K_PMM_NODE_ID,    *b"dep.HEAP.PMM\0\0\0\0"),
    boot_dep_rule(K_HEAP_NODE_ID,   K_VMM_NODE_ID,    *b"dep.HEAP.VMM\0\0\0\0"),
    // NET depends on VGA
    boot_dep_rule(K_NET_NODE_ID,    K_VGA_NODE_ID,    *b"dep.NET.VGA\0\0\0\0\0"),
    // GPU (virtio-gpu discovery skeleton, ADR-013) depends on VGA
    boot_dep_rule(K_VIRTIO_GPU_NODE_ID, K_VGA_NODE_ID, *b"dep.GPU.VGA\0\0\0\0\0"),
    // MOUSE depends on VGA, PS2, IDT
    boot_dep_rule(K_MOUSE_NODE_ID,  K_VGA_NODE_ID,    *b"dep.MOUSE.VGA\0\0\0"),
    boot_dep_rule(K_MOUSE_NODE_ID,  K_PS2_NODE_ID,    *b"dep.MOUSE.PS2\0\0\0"),
    boot_dep_rule(K_MOUSE_NODE_ID,  K_IDT_NODE_ID,    *b"dep.MOUSE.IDT\0\0\0"),
    // CYPHER depends on VGA
    boot_dep_rule(K_CYPHER_NODE_ID, K_VGA_NODE_ID,    *b"dep.CYPH.VGA\0\0\0\0"),
    // CUDA depends on VGA, SERIAL
    boot_dep_rule(K_CUDA_NODE_ID,   K_VGA_NODE_ID,    *b"dep.CUDA.VGA\0\0\0\0"),
    boot_dep_rule(K_CUDA_NODE_ID,   K_SERIAL_NODE_ID, *b"dep.CUDA.SER\0\0\0\0"),
    // SHELL depends on VGA, PS2, HEAP, IME, NET, CYPHER, CUDA
    boot_dep_rule(K_SHELL_NODE_ID,  K_VGA_NODE_ID,    *b"dep.SHEL.VGA\0\0\0\0"),
    boot_dep_rule(K_SHELL_NODE_ID,  K_PS2_NODE_ID,    *b"dep.SHEL.PS2\0\0\0\0"),
    boot_dep_rule(K_SHELL_NODE_ID,  K_HEAP_NODE_ID,   *b"dep.SHEL.HEP\0\0\0\0"),
    boot_dep_rule(K_SHELL_NODE_ID,  K_IME_NODE_ID,    *b"dep.SHEL.IME\0\0\0\0"),
    boot_dep_rule(K_SHELL_NODE_ID,  K_NET_NODE_ID,    *b"dep.SHEL.NET\0\0\0\0"),
    boot_dep_rule(K_SHELL_NODE_ID,  K_CYPHER_NODE_ID, *b"dep.SHEL.CYP\0\0\0\0"),
    boot_dep_rule(K_SHELL_NODE_ID,  K_CUDA_NODE_ID,   *b"dep.SHEL.CUD\0\0\0\0"),
    // CHAT depends on VGA, NET
    boot_dep_rule(K_CHAT_NODE_ID,   K_VGA_NODE_ID,    *b"dep.CHAT.VGA\0\0\0\0"),
    boot_dep_rule(K_CHAT_NODE_ID,   K_NET_NODE_ID,    *b"dep.CHAT.NET\0\0\0\0"),
    // COMPAT depends on HEAP, IDT
    boot_dep_rule(K_COMPAT_NODE_ID, K_HEAP_NODE_ID,   *b"dep.CMPT.HEAP\0\0\0"),
    boot_dep_rule(K_COMPAT_NODE_ID, K_IDT_NODE_ID,    *b"dep.CMPT.IDT\0\0\0\0"),
    // DESK depends on HEAP, PS2, MOUSE, IME, SHELL, COMPAT
    boot_dep_rule(K_DESK_NODE_ID,   K_COMPAT_NODE_ID, *b"dep.DESK.CMPT\0\0\0"),
    boot_dep_rule(K_DESK_NODE_ID,   K_HEAP_NODE_ID,   *b"dep.DESK.HEAP\0\0\0"),
    boot_dep_rule(K_DESK_NODE_ID,   K_PS2_NODE_ID,    *b"dep.DESK.PS2\0\0\0\0"),
    boot_dep_rule(K_DESK_NODE_ID,   K_MOUSE_NODE_ID,  *b"dep.DESK.MOUSE\0\0"),
    boot_dep_rule(K_DESK_NODE_ID,   K_IME_NODE_ID,    *b"dep.DESK.IME\0\0\0\0"),
    boot_dep_rule(K_DESK_NODE_ID,   K_SHELL_NODE_ID,  *b"dep.DESK.SHELL\0\0"),
    // NIM depends on VGA, NET
    boot_dep_rule(K_NIM_NODE_ID,    K_VGA_NODE_ID,    *b"dep.NIM.VGA\0\0\0\0\0"),
    boot_dep_rule(K_NIM_NODE_ID,    K_NET_NODE_ID,    *b"dep.NIM.NET\0\0\0\0\0"),
    // AI depends on SHELL
    boot_dep_rule(K_AI_NODE_ID,     K_SHELL_NODE_ID,  *b"dep.AI.SHELL\0\0\0\0"),
];

/// Outcome of running `verify_boot_manifest_graph`.
#[derive(Debug, Clone, Copy)]
pub struct BootManifestReport {
    /// Total number of expected Depend edges (= `BOOT_MANIFEST_RULE_COUNT`).
    pub rules_checked: usize,
    /// Number of edges that were missing and were auto-created by self-heal.
    pub edges_healed: usize,
}

/// Verify (and self-heal) the boot manifest Depend-edge graph.
///
/// Iterates `BOOT_MANIFEST_RULES`, checks each expected `Depend` edge via
/// `gos_runtime::edge_exists_by_kind`, and creates any missing edge through
/// the audited `apply_cypher_mutation` path.  Returns a report suitable for
/// serial logging.
///
/// Called from `boot_builtin_graph` after `synchronize_manifest_graph` so
/// the normal imperative pass already created all edges.  In steady state
/// `edges_healed` is 0.  A non-zero count signals a bug in the imperative
/// pass and should be serialised as a warning.
pub fn verify_boot_manifest_graph() -> BootManifestReport {
    let mut healed = 0usize;
    for rule in boot_manifest_rules() {
        if let RewritePattern::EdgeAbsent { from, to, kind } = rule.pattern {
            if !gos_runtime::edge_exists_by_kind(from, to, kind) {
                let _ = gos_runtime::apply_cypher_mutation(rule.action.mutation, rule.action.source);
                healed += 1;
            }
        }
    }
    BootManifestReport {
        rules_checked: BOOT_MANIFEST_RULE_COUNT,
        edges_healed: healed,
    }
}

/// Return the boot manifest rules slice for inspection / testing.
/// Also drives the internal verify pass via `verify_boot_manifest_graph`.
pub fn boot_manifest_rules() -> &'static [RewriteRule] {
    &BOOT_MANIFEST_RULES
}

/// Summarise the manifest report for serial logging.
impl BootManifestReport {
    pub fn is_healthy(&self) -> bool {
        self.edges_healed == 0
    }
}

const BUILTIN_MODULES: [BuiltinModule; 25] = [
    BuiltinModule::Native(NativeModule {
        manifest: PANIC_MANIFEST,
        granted_permissions: NONE_PERMS,
        nodes: PANIC_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: SERIAL_MANIFEST,
        granted_permissions: SERIAL_PERMS,
        nodes: SERIAL_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: VGA_MANIFEST,
        granted_permissions: VGA_PERMS,
        nodes: VGA_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: GDT_MANIFEST,
        granted_permissions: MEM_PERMS,
        nodes: GDT_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: CPUID_MANIFEST,
        granted_permissions: NONE_PERMS,
        nodes: CPUID_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: PIC_MANIFEST,
        granted_permissions: PIC_PERMS,
        nodes: PIC_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: PIT_MANIFEST,
        granted_permissions: PIT_PERMS,
        nodes: PIT_NATIVE_NODES,
        register_hook: Some(pit_register_hook),
    }),
    BuiltinModule::Native(NativeModule {
        manifest: PS2_MANIFEST,
        granted_permissions: PS2_PERMS,
        nodes: PS2_NATIVE_NODES,
        register_hook: Some(k_ps2::register_hook),
    }),
    BuiltinModule::Native(NativeModule {
        manifest: IDT_MANIFEST,
        granted_permissions: IRQ_PERMS,
        nodes: IDT_NATIVE_NODES,
        register_hook: Some(idt_load_hook),
    }),
    BuiltinModule::Native(NativeModule {
        manifest: PMM_MANIFEST,
        granted_permissions: MEM_PERMS,
        nodes: PMM_NATIVE_NODES,
        register_hook: Some(k_pmm::register_hook),
    }),
    BuiltinModule::Native(NativeModule {
        manifest: VMM_MANIFEST,
        granted_permissions: MEM_PERMS,
        nodes: VMM_NATIVE_NODES,
        register_hook: Some(k_vmm::register_hook),
    }),
    BuiltinModule::Native(NativeModule {
        manifest: HEAP_MANIFEST,
        granted_permissions: MEM_PERMS,
        nodes: HEAP_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: IME_MANIFEST,
        granted_permissions: IME_PERMS,
        nodes: IME_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: NET_MANIFEST,
        granted_permissions: NET_PERMS,
        nodes: NET_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: GPU_MANIFEST,
        granted_permissions: GPU_PERMS,
        nodes: GPU_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: MOUSE_MANIFEST,
        granted_permissions: MOUSE_PERMS,
        nodes: MOUSE_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: CYPHER_MANIFEST,
        granted_permissions: CYPHER_PERMS,
        nodes: CYPHER_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: CUDA_MANIFEST,
        granted_permissions: CUDA_PERMS,
        nodes: CUDA_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: SHELL_MANIFEST,
        granted_permissions: SHELL_PERMS,
        nodes: SHELL_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: AI_MANIFEST,
        granted_permissions: AI_PERMS,
        nodes: AI_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: CHAT_MANIFEST,
        granted_permissions: CHAT_PERMS,
        nodes: CHAT_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: NIM_MANIFEST,
        granted_permissions: NIM_PERMS,
        nodes: NIM_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: VK_MANIFEST,
        granted_permissions: VK_PERMS,
        nodes: VK_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: k_compat::PLUGIN_DESCRIPTOR.manifest,
        granted_permissions: k_compat::PERMS,
        nodes: COMPAT_NATIVE_NODES,
        register_hook: None,
    }),
    BuiltinModule::Native(NativeModule {
        manifest: k_desk::PLUGIN_DESCRIPTOR.manifest,
        granted_permissions: k_desk::PERMS,
        nodes: DESK_NATIVE_NODES,
        register_hook: None,
    }),
];

const BUILTIN_SUPERVISOR_MODULES: [ModuleDescriptor; 25] = [
    module_descriptor(
        K_PANIC_ID,
        "K_PANIC",
        &[],
        NONE_PERMS,
        &[],
        &[],
        ModuleFaultPolicy::FaultKernelDegraded,
    ),
    module_descriptor(
        K_SERIAL_ID,
        "K_SERIAL",
        &[],
        SERIAL_PERMS,
        SERIAL_EXPORTS,
        &[],
        ModuleFaultPolicy::FaultKernelDegraded,
    ),
    module_descriptor(
        K_VGA_ID,
        "K_VGA",
        &[],
        VGA_PERMS,
        VGA_EXPORTS,
        &[],
        ModuleFaultPolicy::RestartAlways,
    ),
    module_descriptor(
        K_GDT_ID,
        "K_GDT",
        &[],
        MEM_PERMS,
        &[],
        &[],
        ModuleFaultPolicy::FaultKernelDegraded,
    ),
    module_descriptor(
        K_CPUID_ID,
        "K_CPUID",
        &[],
        NONE_PERMS,
        &[],
        &[],
        ModuleFaultPolicy::FaultKernelDegraded,
    ),
    module_descriptor(
        K_PIC_ID,
        "K_PIC",
        &[],
        PIC_PERMS,
        &[],
        &[],
        ModuleFaultPolicy::FaultKernelDegraded,
    ),
    module_descriptor(
        K_PIT_ID,
        "K_PIT",
        MOD_DEP_PIT,
        PIT_PERMS,
        &[],
        &[],
        ModuleFaultPolicy::FaultKernelDegraded,
    ),
    module_descriptor(
        K_PS2_ID,
        "K_PS2",
        MOD_DEP_PS2,
        PS2_PERMS,
        &[],
        &[],
        ModuleFaultPolicy::FaultKernelDegraded,
    ),
    module_descriptor(
        K_IDT_ID,
        "K_IDT",
        MOD_DEP_IDT,
        IRQ_PERMS,
        &[],
        &[],
        ModuleFaultPolicy::FaultKernelDegraded,
    ),
    module_descriptor(
        K_PMM_ID,
        "K_PMM",
        &[],
        MEM_PERMS,
        PMM_EXPORTS,
        &[],
        ModuleFaultPolicy::FaultKernelDegraded,
    ),
    module_descriptor(
        K_VMM_ID,
        "K_VMM",
        MOD_DEP_VMM,
        MEM_PERMS,
        VMM_EXPORTS,
        &[],
        ModuleFaultPolicy::FaultKernelDegraded,
    ),
    module_descriptor(
        K_HEAP_ID,
        "K_HEAP",
        MOD_DEP_HEAP,
        MEM_PERMS,
        HEAP_EXPORTS,
        &[],
        ModuleFaultPolicy::FaultKernelDegraded,
    ),
    module_descriptor(
        K_IME_ID,
        "K_IME",
        &[],
        IME_PERMS,
        IME_EXPORTS,
        IME_IMPORTS,
        ModuleFaultPolicy::RestartAlways,
    ),
    module_descriptor(
        K_NET_ID,
        "K_NET",
        MOD_DEP_NET,
        NET_PERMS,
        NET_EXPORTS,
        NET_IMPORTS,
        ModuleFaultPolicy::RestartAlways,
    ),
    module_descriptor(
        K_VIRTIO_GPU_ID,
        "K_VIRTIO_GPU",
        MOD_DEP_GPU,
        GPU_PERMS,
        GPU_EXPORTS,
        GPU_IMPORTS,
        ModuleFaultPolicy::RestartAlways,
    ),
    module_descriptor(
        K_MOUSE_ID,
        "K_MOUSE",
        MOD_DEP_MOUSE,
        MOUSE_PERMS,
        &[],
        MOUSE_IMPORTS,
        ModuleFaultPolicy::RestartAlways,
    ),
    // Phase G.1 — App-tier modules: lazy on_init via the runtime pump
    // once the system is interactive.  Marked with MODULE_FLAG_APP so
    // any future "list apps" UI can distinguish them from drivers.
    module_descriptor_app(
        K_CYPHER_ID,
        "K_CYPHER",
        MOD_DEP_CYPHER,
        CYPHER_PERMS,
        CYPHER_EXPORTS,
        CYPHER_IMPORTS,
        ModuleFaultPolicy::RestartAlways,
    ),
    module_descriptor_app(
        K_CUDA_ID,
        "K_CUDA",
        MOD_DEP_CUDA,
        CUDA_PERMS,
        CUDA_EXPORTS,
        CUDA_IMPORTS,
        ModuleFaultPolicy::RestartAlways,
    ),
    module_descriptor_app(
        K_SHELL_ID,
        "K_SHELL",
        MOD_DEP_SHELL,
        SHELL_PERMS,
        SHELL_EXPORTS,
        SHELL_IMPORTS,
        ModuleFaultPolicy::RestartAlways,
    ),
    module_descriptor_app(
        K_AI_ID,
        "K_AI",
        MOD_DEP_AI,
        AI_PERMS,
        AI_EXPORTS,
        AI_IMPORTS,
        ModuleFaultPolicy::RestartAlways,
    ),
    module_descriptor_app(
        K_CHAT_ID,
        "K_CHAT",
        MOD_DEP_CHAT,
        CHAT_PERMS,
        CHAT_EXPORTS,
        CHAT_IMPORTS,
        ModuleFaultPolicy::RestartAlways,
    ),
    module_descriptor_app(
        K_NIM_ID,
        "K_NIM",
        MOD_DEP_NIM,
        NIM_PERMS,
        NIM_EXPORTS,
        NIM_IMPORTS,
        ModuleFaultPolicy::RestartAlways,
    ),
    module_descriptor_app(
        K_VK_ID,
        "K_VK",
        MOD_DEP_VK,
        VK_PERMS,
        VK_EXPORTS,
        VK_IMPORTS,
        ModuleFaultPolicy::RestartAlways,
    ),
    module_descriptor(
        K_COMPAT_ID,
        "K_COMPAT",
        MOD_DEP_COMPAT,
        k_compat::PERMS,
        &[],
        &[],
        ModuleFaultPolicy::RestartAlways,
    ),
    module_descriptor(
        K_DESK_ID,
        "K_DESK",
        MOD_DEP_DESK,
        k_desk::PERMS,
        &[],
        &[],
        ModuleFaultPolicy::RestartAlways,
    ),
];

pub fn boot_builtin_graph(boot_payload: u64) -> Result<BuiltinBootReport, BuiltinBootError> {
    gos_runtime::reset();
    gos_runtime::emit_hello();

    for module in BUILTIN_MODULES {
        validate_manifest(module.manifest())?;
        gos_runtime::discover_plugin(module.manifest())?;
    }
    validate_imports(&BUILTIN_MODULES)?;

    let mut ctx = BootContext::new(boot_payload);
    let mut loaded = [false; BUILTIN_MODULES.len()];
    let mut idx = 0usize;
    while idx < BUILTIN_MODULES.len() {
        let module = BUILTIN_MODULES[idx];
        if let Some(dep) = first_missing_dependency(module.manifest().depends_on, &loaded, &BUILTIN_MODULES) {
            return Err(BuiltinBootError::MissingDependency(dep));
        }
        load_builtin_module(module, &mut ctx)?;
        loaded[idx] = true;
        idx += 1;
    }

    synchronize_manifest_graph(&BUILTIN_MODULES)?;
    synchronize_clipboard_mount_graph()?;
    // V2.6: verify (and self-heal) every expected Depend edge.  In normal boot
    // all edges already exist; edges_healed > 0 indicates a bug in the
    // imperative synchronize_manifest_graph pass.
    let manifest_report = verify_boot_manifest_graph();
    gos_runtime::record_boot_manifest_report(
        manifest_report.rules_checked,
        manifest_report.edges_healed,
    );
    crate::raw_serial_println(format_args!(
        "boot.manifest: checked={} healed={}{}",
        manifest_report.rules_checked,
        manifest_report.edges_healed,
        if manifest_report.is_healthy() { "" } else { " [WARN: edges healed — imperative pass missed edges]" },
    ));
    gos_supervisor::service_system_cycle();

    Ok(BuiltinBootReport {
        discovered_plugins: BUILTIN_MODULES.len(),
        loaded_plugins: loaded.iter().filter(|loaded| **loaded).count(),
        stable_after_load: gos_runtime::is_stable(),
    })
}

pub fn builtin_supervisor_modules() -> &'static [ModuleDescriptor] {
    &BUILTIN_SUPERVISOR_MODULES
}

fn validate_manifest(manifest: PluginManifest) -> Result<(), BuiltinBootError> {
    // Phase D.5: semver compatibility — major must match, plugin's minor
    // must not exceed host's minor.  Patch is observational only.
    if !gos_protocol::abi_compatible(manifest.abi_version, GOS_ABI_VERSION) {
        return Err(BuiltinBootError::AbiVersionMismatch(manifest.plugin_id));
    }
    // Audit P2 #5 — strict-edge declaration check.  See
    // `gos_protocol::manifest_edges_well_formed` for the policy.
    if !gos_protocol::manifest_edges_well_formed(&manifest) {
        return Err(BuiltinBootError::MalformedEdgeDeclaration(
            manifest.plugin_id,
        ));
    }
    Ok(())
}

fn validate_imports(modules: &[BuiltinModule]) -> Result<(), BuiltinBootError> {
    for module in modules {
        let manifest = module.manifest();
        for import in manifest.imports {
            if !capability_is_exported(import, modules) {
                return Err(BuiltinBootError::UnresolvedImport(
                    manifest.plugin_id,
                    import.capability,
                ));
            }
        }
    }
    Ok(())
}

fn capability_is_exported(import: &ImportSpec, modules: &[BuiltinModule]) -> bool {
    // Phase J.4 — version negotiation.  A provider satisfies an
    // import only if its export's `version` falls inside the
    // import's [min_version, max_version] window.  For legacy
    // plugins that don't yet specify versions, the default is
    // version=1 (export) and [1, u32::MAX] (import) → backward
    // compatible.
    modules.iter().any(|module| {
        module.manifest().exports.iter().any(|export| {
            export.namespace == import.namespace
                && export.name == import.capability
                && export.version >= import.min_version
                && export.version <= import.max_version
        })
    })
}

fn first_missing_dependency(
    deps: &'static [PluginId],
    loaded: &[bool; BUILTIN_MODULES.len()],
    modules: &[BuiltinModule],
) -> Option<PluginId> {
    deps.iter().copied().find(|dep| {
        modules
            .iter()
            .enumerate()
            .find(|(_, module)| module.plugin_id() == *dep)
            .map(|(idx, _)| !loaded[idx])
            .unwrap_or(true)
    })
}

fn load_builtin_module(module: BuiltinModule, ctx: &mut BootContext) -> Result<(), BuiltinBootError> {
    let BuiltinModule::Native(module) = module;
    load_native_module(module, ctx)
}

fn load_native_module(module: NativeModule, ctx: &mut BootContext) -> Result<(), BuiltinBootError> {
    ensure_permissions(
        module.manifest.plugin_id,
        module.manifest.permissions,
        module.granted_permissions,
    )?;

    for spec in module.manifest.nodes {
        let binding = module
            .nodes
            .iter()
            .find(|binding| binding.local_node_key == spec.local_node_key)
            .ok_or(BuiltinBootError::Runtime(RuntimeError::NativeExecutorMissing))?;
        gos_runtime::register_node(module.manifest.plugin_id, binding.vector, *spec)?;
        gos_runtime::bind_native_executor(binding.vector, binding.executor)?;
    }

    for edge in module.manifest.edges {
        gos_runtime::register_edge(*edge)?;
    }

    gos_runtime::mark_plugin_loaded(module.manifest.plugin_id)?;

    if let Some(register_hook) = module.register_hook {
        register_hook(ctx);
    }

    for spec in module.manifest.nodes {
        if matches!(spec.entry_policy, EntryPolicy::Bootstrap | EntryPolicy::Background) {
            let binding = module
                .nodes
                .iter()
                .find(|binding| binding.local_node_key == spec.local_node_key)
                .ok_or(BuiltinBootError::Runtime(RuntimeError::NativeExecutorMissing))?;
            gos_runtime::post_signal(binding.vector, Signal::Spawn { payload: 0 })?;
        }
    }
    gos_supervisor::service_system_cycle();

    Ok(())
}

fn ensure_permissions(
    plugin_id: PluginId,
    requested: &'static [PermissionSpec],
    granted: &'static [PermissionSpec],
) -> Result<(), BuiltinBootError> {
    for req in requested {
        let ok = granted.iter().any(|grant| {
            grant.kind == req.kind
                && (grant.arg0 == u64::MAX || grant.arg0 == req.arg0)
                && (grant.arg1 == u64::MAX || grant.arg1 == req.arg1)
        });
        if !ok {
            return Err(BuiltinBootError::PermissionDenied(plugin_id));
        }
    }
    Ok(())
}

fn synchronize_manifest_graph(modules: &[BuiltinModule]) -> Result<(), BuiltinBootError> {
    for module in modules {
        let Some(source_node) = primary_node_for_module(*module) else {
            continue;
        };

        for dep in module.manifest().depends_on {
            let Some(target_node) = primary_node_for_plugin(*dep, modules) else {
                return Err(BuiltinBootError::MissingDependency(*dep));
            };

            let edge_spec = EdgeSpec {
                edge_id: derive_edge_id(source_node, target_node, "manifest.depend"),
                from_node: source_node,
                to_node: target_node,
                edge_type: RuntimeEdgeType::Depend,
                weight: 1.0,
                acl_mask: u64::MAX,
                route_policy: RoutePolicy::FailFast,
                capability_namespace: None,
                capability_binding: None,
                vector_ref: None,
            };
            gos_runtime::register_edge(edge_spec)?;
        }

        for import in module.manifest().imports {
            if let Some((provider_node, capability)) = provider_for_import(import, modules) {
                let edge_spec = EdgeSpec {
                    edge_id: derive_edge_id(source_node, provider_node, capability.name),
                    from_node: source_node,
                    to_node: provider_node,
                    edge_type: RuntimeEdgeType::Mount,
                    weight: 1.0,
                    acl_mask: u64::MAX,
                    route_policy: RoutePolicy::Direct,
                    capability_namespace: Some(capability.namespace),
                    capability_binding: Some(capability.name),
                    vector_ref: None,
                };
                gos_runtime::register_edge(edge_spec)?;
            }
        }
    }

    Ok(())
}

fn synchronize_clipboard_mount_graph() -> Result<(), BuiltinBootError> {
    for source_node in [K_SHELL_NODE_ID, K_CYPHER_NODE_ID, K_AI_NODE_ID, k_desk::EDITOR_NODE_ID] {
        let edge_spec = EdgeSpec {
            edge_id: derive_edge_id(source_node, K_CLIPBOARD_NODE_ID, "clipboard.mount"),
            from_node: source_node,
            to_node: K_CLIPBOARD_NODE_ID,
            edge_type: RuntimeEdgeType::Mount,
            weight: 1.0,
            acl_mask: u64::MAX,
            route_policy: RoutePolicy::Direct,
            capability_namespace: Some("clipboard"),
            capability_binding: Some("buffer"),
            vector_ref: None,
        };
        gos_runtime::register_edge(edge_spec)?;
    }

    Ok(())
}

fn primary_node_for_module(module: BuiltinModule) -> Option<gos_protocol::NodeId> {
    let BuiltinModule::Native(module) = module;
    module.nodes.first().and_then(|binding| gos_runtime::node_id_for_vec(binding.vector))
}

fn primary_node_for_plugin(
    plugin_id: PluginId,
    modules: &[BuiltinModule],
) -> Option<gos_protocol::NodeId> {
    modules
        .iter()
        .find(|module| module.plugin_id() == plugin_id)
        .and_then(|module| primary_node_for_module(*module))
}

fn provider_for_import(
    import: &ImportSpec,
    modules: &[BuiltinModule],
) -> Option<(gos_protocol::NodeId, CapabilitySpec)> {
    modules.iter().find_map(|module| {
        let capability = module
            .manifest()
            .exports
            .iter()
            .find(|export| {
                export.namespace == import.namespace && export.name == import.capability
            })?;
        let node = primary_node_for_module(*module)?;
        Some((node, *capability))
    })
}







fn pit_register_hook(_ctx: &mut BootContext) {
    k_pit::init_pit_hz(120);
}

fn idt_load_hook(_ctx: &mut BootContext) {
    // ── Graph-native IRQ routing ──────────────────────────────────────
    // Instead of injecting per-driver extern "x86-interrupt" handler
    // function pointers into the IDT, we register each driver's graph
    // node as the subscriber for its IRQ vector. The unified handlers
    // in k-idt will normalise every interrupt into a HardwareEvent
    // token and post it through `gos_runtime::post_irq_signal()`.
    // The supervisor's pump() loop then delivers Signal::Interrupt to
    // the subscribed node's on_signal() callback.
    //
    // This removes the hard coupling between k-idt ↔ k-pit/k-ps2/k-mouse
    // and makes IRQ ownership a first-class graph relationship.

    gos_runtime::subscribe_irq(
        k_pic::InterruptIndex::Timer.as_u8(),
        k_pit::NODE_VEC,
    );
    gos_runtime::subscribe_irq(
        k_pic::InterruptIndex::Keyboard.as_u8(),
        k_ps2::NODE_VEC,
    );
    gos_runtime::subscribe_irq(
        k_pic::InterruptIndex::Mouse.as_u8(),
        k_mouse::NODE_VEC,
    );

    // Work that cannot wait for the next frame.  The nodes above still own the
    // interrupts and do all the interpretation.
    gos_runtime::set_irq_top_half(
        k_pic::InterruptIndex::Timer.as_u8(),
        gos_runtime::tick_pulse,
    );
    gos_runtime::set_irq_top_half(
        k_pic::InterruptIndex::Keyboard.as_u8(),
        gos_hal::i8042::top_half,
    );
    gos_runtime::set_irq_top_half(
        k_pic::InterruptIndex::Mouse.as_u8(),
        gos_hal::i8042::top_half,
    );
}

/// Phase G.1: synchronously bring up the kernel-tier drivers (GDT, IDT,
/// PIC, PS/2 drain, on_init activation) before interrupts come up. Builtin
/// modules' on_init never runs via the runtime pump because their
/// ModuleEntry was None; hardware setup must happen on this direct path.
pub fn init_kernel_tier_drivers() {
    // 1. GDT — write the GdtState into HAL_MATRIX, then lgdt + reload
    //    CS + load_tss.  `boot_init_gdt` combines what `gdt_on_init`
    //    and `init_gdt` would do separately under the runtime-pump
    //    path that doesn't run pre-interrupts.
    k_gdt::boot_init_gdt();
    // 2. IDT — k-idt::init_idt is already self-contained (writes the
    //    IDT into HAL_MATRIX and lidts it in one call).
    unsafe { k_idt::init_idt(); }
    // 3. PIC — initialises the 8259 chain, unmasks Timer / Keyboard /
    //    Cascade / Mouse.  PIT was already programmed via
    //    pit_register_hook (120 Hz) during register_hooks pass.
    k_pic::init_pic();
    // 4. Drain the PS/2 controller's output buffer.  BIOS / QEMU
    //    initialization leaves a stale byte in port 0x60 (we observed
    //    IRQ 1 = 1 right after boot).  As long as that byte sits
    //    there, the i8042 controller will NOT raise another IRQ 1 —
    //    its buffer is full from the controller's perspective, so
    //    user keystrokes get queued in the keyboard cable but never
    //    delivered to the CPU.  A defensive drain (read until status
    //    bit 0 clears) lets the controller raise IRQ 1 on the next
    //    real keypress.  Also drain the mouse channel for symmetry.
    drain_ps2_buffer();
    // 5. Activate every Kernel-tier node through the runtime so its
    //    on_init / on_resume run synchronously.  Without this, plugins
    //    like k-ps2 never enter their Keyboard parse state and a
    //    keyboard IRQ would queue but on_event would dereference an
    //    uninitialized Ps2State.  We use gos_runtime::activate()
    //    directly per-vector so order is deterministic and we can
    //    skip App-tier nodes (which init lazily via interrupts).
    activate_kernel_tier_nodes();
}

/// Drain any byte sitting in the i8042 PS/2 controller's output
/// buffer.  Reads port 0x64 (status) — if bit 0 (output buffer full)
/// is set, port 0x60 has a byte for us; reading it clears the buffer
/// so the controller can raise IRQ 1 / IRQ 12 again.  Bounded loop
/// (max 64 iterations) so a misbehaving controller can't hang us.
///
/// V2.2d: called from `hypervisor::main::step_ps2_drain`, the
/// `gos_mutation_dispatch::boot::gos_kernel::PS2_DRAIN` boot node — BIOS/QEMU init
/// leaves a stale byte in port 0x60 (observed IRQ1=1 right after boot); as
/// long as it sits there the i8042 controller won't raise IRQ1 again, so
/// user keystrokes queue in the cable but never reach the CPU.
pub(crate) fn drain_ps2_buffer() {
    use x86_64::instructions::port::Port;
    let mut status: Port<u8> = Port::new(0x64);
    let mut data: Port<u8> = Port::new(0x60);
    for _ in 0..64u8 {
        let s = unsafe { status.read() };
        if s & 0x01 == 0 {
            // Output buffer empty; controller is ready.
            break;
        }
        let _ = unsafe { data.read() };
    }
}

/// Phase G.1 — synchronous on_init pass for Kernel-tier nodes.
///
/// V2.2d: called from `hypervisor::main::step_activate_kernel_tier`, the
/// `gos_mutation_dispatch::boot::gos_kernel::ACTIVATE_KERNEL_TIER` boot node (after
/// GDT/IDT/PIC/PS2_DRAIN). Each `gos_runtime::activate(vec)` runs the node's
/// on_init (first time) then on_resume.  Order matches BUILTIN_MODULES
/// topological order so dependencies (k-pmm before k-vmm before k-heap, etc)
/// are satisfied.
pub(crate) fn activate_kernel_tier_nodes() {
    let order: &[gos_protocol::VectorAddress] = &[
        // Foundation drivers — touch hardware state, must come first.
        k_serial::NODE_VEC, // UART up so subsequent on_init can log
        k_panic::NODE_VEC,
        k_cpuid::NODE_VEC,
        // Memory subsystem — strict ordering.
        k_pmm::NODE_VEC,
        k_vmm::NODE_VEC,
        k_heap::NODE_VEC,
        // Display + input device controllers.
        k_vga::NODE_VEC,
        k_pit::NODE_VEC, // already programmed via register_hook; on_init seeds atomic counter
        k_ps2::NODE_VEC, // initialises Ps2State, the Keyboard parse machine
        k_mouse::NODE_VEC,
        k_net::NODE_VEC,
        k_virtio_gpu::NODE_VEC, // ADR-013 discovery skeleton -- no datapath, safe to activate early
        // Graph-native visual bridge — deterministic boot draw of the seed graph.
        k_vk_host::NODE_VEC,
    ];
    for vec in order {
        let _ = gos_runtime::activate(*vec);
    }
}
