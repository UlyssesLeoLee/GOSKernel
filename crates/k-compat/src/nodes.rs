//! Programs in the graph.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use gos_compat::Kind;
use gos_cypher_mut::{CypherMutation, ReceptiveEdgeKind};
use gos_protocol::*;

use crate::World;

pub const LINUX_VEC: VectorAddress = vectors::SVC_COMPAT_LINUX;
pub const WINDOWS_VEC: VectorAddress = vectors::SVC_COMPAT_WINDOWS;
pub const CONSOLE_VEC: VectorAddress = vectors::SVC_COMPAT_CONSOLE;

pub const EXECUTOR_ID: ExecutorId = ExecutorId::from_ascii("native.compat");
pub const EXECUTOR_VTABLE: NodeExecutorVTable = NodeExecutorVTable {
    executor_id: EXECUTOR_ID,
    on_init: Some(ready),
    on_event: Some(on_event),
    on_suspend: Some(ready),
    on_resume: None,
    on_teardown: None,
    on_telemetry: None,
};

/// Attribution of our mutations in the audit ring.
const SOURCE: [u8; 16] = *b"k-compat\0\0\0\0\0\0\0\0";

/// Most programs that get a node.  Nodes are never removed, only used again.
const MAX_PROGRAMS: usize = 24;

/// Starts granted by `compat.linux` and `compat.windows`.
static GRANTED: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

fn index(kind: Kind) -> usize {
    usize::from(kind == Kind::Windows)
}

fn system_node(kind: Kind) -> VectorAddress {
    if kind == Kind::Windows { WINDOWS_VEC } else { LINUX_VEC }
}

/// Ask the node of a system for permission to start a program.
pub fn ask(kind: Kind) -> bool {
    gos_runtime::post_signal(system_node(kind), Signal::Spawn { payload: 0 }).is_ok()
}

/// How many starts the node has granted since boot.
pub fn granted(kind: Kind) -> u32 {
    GRANTED[index(kind)].load(Relaxed)
}

struct Program {
    pid: u32,
    session: u32,
    node: NodeId,
    vector: u64,
    name: String,
    edges: Vec<EdgeId>,
    /// The edge to `files.store`, of the program a terminal was opened for.
    files: Option<EdgeId>,
    /// Told to end already.
    asked: bool,
}

/// Which node stands for which program.
#[derive(Default)]
pub struct Programs {
    live: Vec<Program>,
    idle: Vec<(NodeId, u64)>,
    seen: Option<(u64, u64)>,
}

fn connect(from: NodeId, to: Option<NodeId>, edge_kind: ReceptiveEdgeKind) -> Option<EdgeId> {
    let edge = CypherMutation::AddEdge { from, to: to?, edge_kind };
    gos_supervisor::apply_cypher_mutation(edge, SOURCE).ok()
}

impl Programs {
    /// Bring the graph in line with the programs, and their rights in line with
    /// the graph.
    pub fn follow(&mut self, world: &mut World, files: VectorAddress) {
        if self.seen == Some((world.changes, gos_runtime::graph_epoch())) {
            return;
        }
        let now: Vec<_> = world.processes().collect();
        let (gone, live): (Vec<_>, Vec<_>) = core::mem::take(&mut self.live).into_iter().partition(|p| !now.iter().any(|n| n.pid == p.pid));
        self.live = live;
        for program in gone {
            for edge_id in program.edges.into_iter().chain(program.files) {
                // Someone may have removed it already.
                let _ = gos_supervisor::apply_cypher_mutation(CypherMutation::RemoveEdge { edge_id }, SOURCE);
            }
            let _ = gos_runtime::resume_node(VectorAddress::from_u64(program.vector));
            self.idle.push((program.node, program.vector));
        }
        for process in now {
            if let Some(program) = self.live.iter_mut().find(|p| p.pid == process.pid) {
                program.name = process.name; // `exec` changes it
                continue;
            }
            let Some((node, vector)) = self.node() else { break };
            let id = gos_runtime::node_id_for_vec;
            let parent = self.live.iter().find(|p| p.pid == process.parent).map(|p| p.node);
            let edges = [
                connect(node, id(system_node(process.kind)), ReceptiveEdgeKind::Use),
                connect(node, id(CONSOLE_VEC), ReceptiveEdgeKind::Call),
                parent.and_then(|p| connect(p, Some(node), ReceptiveEdgeKind::Link)),
            ];
            let files = if parent.is_none() { connect(node, id(files), ReceptiveEdgeKind::Mount) } else { None };
            self.live.push(Program {
                pid: process.pid,
                session: process.session,
                node,
                vector,
                name: process.name,
                edges: edges.into_iter().flatten().collect(),
                files,
                asked: false,
            });
        }
        for program in &self.live {
            if let Some(edge) = program.files {
                world.allow_files(program.session, gos_runtime::edge_from_node(edge).is_some());
            }
        }
        self.seen = Some((world.changes, gos_runtime::graph_epoch()));
    }

    /// End programs whose nodes have ended: `end` gets the process and whether
    /// it has a say in the matter.  A Terminate signal asks, a fault does not.
    pub fn stop(&mut self, mut end: impl FnMut(u32, bool)) {
        for program in &mut self.live {
            match gos_runtime::node_summary_by_id(program.node).map(|n| n.lifecycle) {
                Some(NodeLifecycle::Terminated) if !core::mem::replace(&mut program.asked, true) => end(program.pid, true),
                Some(NodeLifecycle::Faulted) | None => end(program.pid, false),
                _ => {}
            }
        }
    }

    fn node(&mut self) -> Option<(NodeId, u64)> {
        if let Some(node) = self.idle.pop() {
            return Some(node);
        }
        if self.live.len() >= MAX_PROGRAMS {
            return None;
        }
        let made = gos_supervisor::apply_cypher_create_node(RuntimeNodeType::Compute, EntryPolicy::OnDemand, EXECUTOR_ID, SOURCE);
        let node = made.ok()?;
        let vector = gos_runtime::node_summary_by_id(node)?.vector;
        // Without an executor a Terminate signal would not take effect.
        gos_runtime::bind_native_executor(vector, EXECUTOR_VTABLE).ok()?;
        Some((node, vector.as_u64()))
    }

    /// Name of the program at a node; empty for a node that waits for one.
    pub fn name(&self, vector: u64) -> Option<&str> {
        let live = self.live.iter().find(|p| p.vector == vector).map(|p| p.name.as_str());
        live.or_else(|| self.idle.iter().any(|n| n.1 == vector).then_some(""))
    }
}

unsafe extern "C" fn ready(_: *mut ExecutorContext) -> ExecStatus {
    ExecStatus::Done
}

unsafe extern "C" fn on_event(ctx: *mut ExecutorContext, event: *const NodeEvent) -> ExecStatus {
    // SAFETY: the runtime passes valid pointers for the whole dispatch.
    let (vector, signal) = unsafe { ((*ctx).vector, packet_to_signal((*event).signal)) };
    if let Signal::Spawn { .. } = signal {
        for kind in [Kind::Linux, Kind::Windows] {
            if system_node(kind) == vector {
                GRANTED[index(kind)].fetch_add(1, Relaxed);
            }
        }
    }
    ExecStatus::Done
}

// ── Plugin descriptor ────────────────────────────────────────────────────────

pub const PLUGIN_ID: PluginId = PluginId::from_ascii("K_COMPAT");

pub const PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::PortIo, arg0: 0x5C0, arg1: 0x5CB },
    PermissionSpec { kind: PermissionKind::GraphRead, arg0: 0, arg1: 0 },
    PermissionSpec { kind: PermissionKind::GraphWrite, arg0: 0, arg1: 0 },
];

pub const DEPENDS_ON: &[PluginId] = &[PluginId::from_ascii("K_HEAP"), PluginId::from_ascii("K_IDT")];

const fn node(key: &'static str) -> NodeSpec {
    NodeSpec {
        node_id: derive_node_id(PLUGIN_ID, key),
        local_node_key: key,
        node_type: RuntimeNodeType::Service,
        entry_policy: EntryPolicy::OnDemand,
        executor_id: EXECUTOR_ID,
        state_schema_hash: 0x2023,
        permissions: PERMS,
        exports: &[],
        vector_ref: None,
    }
}

const NODES: &[NodeSpec] = &[node("compat.linux"), node("compat.windows"), node("compat.console")];

pub const PLUGIN_DESCRIPTOR: BuiltinPluginDescriptor = BuiltinPluginDescriptor {
    manifest: PluginManifest {
        abi_version: GOS_ABI_VERSION,
        plugin_id: PLUGIN_ID,
        name: "K_COMPAT",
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
        NativeNodeBinding { vector: LINUX_VEC, local_node_key: "compat.linux", executor: EXECUTOR_VTABLE },
        NativeNodeBinding { vector: WINDOWS_VEC, local_node_key: "compat.windows", executor: EXECUTOR_VTABLE },
        NativeNodeBinding { vector: CONSOLE_VEC, local_node_key: "compat.console", executor: EXECUTOR_VTABLE },
    ],
    register_hook: None,
};
