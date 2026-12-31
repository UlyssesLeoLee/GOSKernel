//! The desktop's graph nodes and the edges they move.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU8, Ordering::Relaxed};

use gos_cypher_mut::{CypherMutation, ReceptiveEdgeKind};
use gos_hal::keys;
use gos_protocol::*;

pub const NODE_VEC: VectorAddress = vectors::SVC_DESK_SCENE;
pub const FOCUS_VEC: VectorAddress = vectors::SVC_DESK_FOCUS;
pub const FILES_VEC: VectorAddress = vectors::SVC_DESK_FILES;
pub const EDITOR_VEC: VectorAddress = vectors::SVC_DESK_EDITOR;
pub const DISK_VEC: VectorAddress = vectors::SVC_DESK_DISK;

pub const EXECUTOR_ID: ExecutorId = ExecutorId::from_ascii("native.desk");
pub const EXECUTOR_VTABLE: NodeExecutorVTable = NodeExecutorVTable {
    executor_id: EXECUTOR_ID,
    on_init: Some(ready),
    on_event: Some(on_event),
    on_suspend: Some(ready),
    on_resume: None,
    on_teardown: None,
    on_telemetry: None,
};

/// Attribution of the desktop's mutations in the audit ring.
const SOURCE: [u8; 16] = *b"k-desk\0\0\0\0\0\0\0\0\0\0";

const NOTHING: u8 = 0xFF;
/// View asked for by a Spawn signal, not yet shown.
static ACTIVATED: AtomicU8 = AtomicU8::new(NOTHING);
/// Bytes sent by the clipboard node.
static PASTED: spin::Mutex<Vec<u8>> = spin::Mutex::new(Vec::new());

pub(crate) fn take_activated() -> Option<u8> {
    Some(ACTIVATED.swap(NOTHING, Relaxed)).filter(|&v| v != NOTHING)
}

pub(crate) fn take_pasted() -> Option<String> {
    crate::text_of(core::mem::take(&mut *PASTED.lock()))
}

fn view_node(view: u8) -> Option<VectorAddress> {
    Some(match view {
        keys::FOCUS_SCENE => NODE_VEC,
        keys::FOCUS_FILES => FILES_VEC,
        keys::FOCUS_EDITOR => EDITOR_VEC,
        keys::FOCUS_SHELL => k_shell::NODE_VEC,
        keys::FOCUS_APP => k_compat::CONSOLE_VEC,
        _ => return None,
    })
}

/// View at the end of the focus edge.
pub(crate) fn focused() -> Option<u8> {
    let target = gos_runtime::active_use_target(gos_runtime::node_id_for_vec(FOCUS_VEC)?)?;
    (keys::FOCUS_SCENE..=keys::FOCUS_APP)
        .find(|&v| view_node(v).and_then(gos_runtime::node_id_for_vec) == Some(target))
}

fn move_focus(view: u8) -> Option<()> {
    let from = gos_runtime::node_id_for_vec(FOCUS_VEC)?;
    let new_target = gos_runtime::node_id_for_vec(view_node(view)?)?;
    gos_supervisor::apply_cypher_mutation(CypherMutation::RebindUse { from, new_target }, SOURCE).ok()?;
    Some(())
}

/// The file graph rests on a mounted volume.
pub(crate) fn connect_disk() -> Option<()> {
    let from = gos_runtime::node_id_for_vec(FILES_VEC)?;
    let to = gos_runtime::node_id_for_vec(DISK_VEC)?;
    let edge = CypherMutation::AddEdge { from, to, edge_kind: ReceptiveEdgeKind::Mount };
    gos_supervisor::apply_cypher_mutation(edge, SOURCE).ok().map(drop)
}

unsafe extern "C" fn ready(_: *mut ExecutorContext) -> ExecStatus {
    ExecStatus::Done
}

unsafe extern "C" fn on_event(ctx: *mut ExecutorContext, event: *const NodeEvent) -> ExecStatus {
    // SAFETY: the runtime passes valid pointers for the whole dispatch.
    let (vector, signal) = unsafe { ((*ctx).vector, packet_to_signal((*event).signal)) };
    match signal {
        Signal::Control { cmd: INPUT_CONTROL_FOCUS, val } if vector == FOCUS_VEC => {
            move_focus(val);
        }
        Signal::Data { from, byte } if vector == EDITOR_VEC && from == k_shell::CLIPBOARD_NODE_VEC.as_u64() => {
            PASTED.lock().push(byte);
        }
        Signal::Spawn { .. } => {
            let views = keys::FOCUS_SCENE..=keys::FOCUS_EDITOR;
            if let Some(view) = views.into_iter().find(|&v| view_node(v) == Some(vector)) {
                ACTIVATED.store(view, Relaxed);
            }
        }
        _ => {}
    }
    ExecStatus::Done
}

// ── Plugin descriptor ────────────────────────────────────────────────────────

pub const PLUGIN_ID: PluginId = PluginId::from_ascii("K_DESK");

pub const PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::PortIo, arg0: 0x1F0, arg1: 0x1F7 },
    PermissionSpec { kind: PermissionKind::PortIo, arg0: 0x70, arg1: 0x71 },
    PermissionSpec { kind: PermissionKind::GraphRead, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::GraphWrite, arg0: 0, arg1: 0 },
];

pub const DEPENDS_ON: &[PluginId] = &[
    PluginId::from_ascii("K_HEAP"),
    PluginId::from_ascii("K_PS2"),
    PluginId::from_ascii("K_MOUSE"),
    PluginId::from_ascii("K_IME"),
    PluginId::from_ascii("K_SHELL"),
    k_compat::PLUGIN_ID,
];

const fn node(key: &'static str, node_type: RuntimeNodeType) -> NodeSpec {
    NodeSpec {
        node_id: derive_node_id(PLUGIN_ID, key),
        local_node_key: key,
        node_type,
        entry_policy: EntryPolicy::OnDemand,
        executor_id: EXECUTOR_ID,
        state_schema_hash: 0x2022,
        permissions: PERMS,
        exports: &[],
        vector_ref: None,
    }
}

const NODES: &[NodeSpec] = &[
    node("scene.view", RuntimeNodeType::Service),
    node("input.focus", RuntimeNodeType::Router),
    node("files.store", RuntimeNodeType::Service),
    node("editor.entry", RuntimeNodeType::Service),
    node("disk.volume", RuntimeNodeType::Driver),
];

pub const EDITOR_NODE_ID: NodeId = derive_node_id(PLUGIN_ID, "editor.entry");

const fn binding(vector: VectorAddress, local_node_key: &'static str) -> NativeNodeBinding {
    NativeNodeBinding { vector, local_node_key, executor: EXECUTOR_VTABLE }
}

pub const PLUGIN_DESCRIPTOR: BuiltinPluginDescriptor = BuiltinPluginDescriptor {
    manifest: PluginManifest {
        abi_version: GOS_ABI_VERSION,
        plugin_id: PLUGIN_ID,
        name: "K_DESK",
        version: 1,
        depends_on: DEPENDS_ON,
        permissions: PERMS,
        exports: &[],
        imports: &[],
        nodes: NODES,
        edges: &[],
        signature: None,
        policy_hash: [0; 16],
    },
    granted_permissions: PERMS,
    nodes: &[
        binding(NODE_VEC, "scene.view"),
        binding(FOCUS_VEC, "input.focus"),
        binding(FILES_VEC, "files.store"),
        binding(EDITOR_VEC, "editor.entry"),
        binding(DISK_VEC, "disk.volume"),
    ],
    register_hook: None,
};
