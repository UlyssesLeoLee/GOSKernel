#![no_std]

use core::mem::transmute;
use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

use gos_cypher_mut::{
    CypherMutation, MutationDispatcher, MutationError, ReceptiveEdgeKind,
};
use gos_protocol::{
    derive_edge_id, packet_to_signal, signal_to_packet, BootContext, CapabilitySpec,
    CellDeclaration, CellResult, ConditionalRoute, ControlPlaneEnvelope,
    ControlPlaneMessageKind, EdgeId, EdgeSpec, EdgeVector, EntryPolicy, ExecStatus,
    ExecutorContext, ExecutorId, GOS_ABI_VERSION, GraphDiffEntry, GraphDiffKind,
    GraphEdgeDirection, GraphEdgeSummary, GraphNodeSummary, GraphSnapshot, KernelAbi,
    KernelSignalPacket, MAX_CONDITIONAL_ROUTES, NodeCell, NodeEvent, NodeExecutorVTable,
    NodeId, NodeInstanceId, NodeLifecycle, NodeLogEntry, NodeProcSummary, NodeSpec, NodeState,
    NodeTelemetry, NodeTraceEntry, PluginId, PluginManifest, PluginState, PluginSummary,
    RoutePolicy, RuntimeEdgeType, RuntimeNodeType, Signal, SigDisposition, SigProcMaskHow,
    StateDelta, VectorAddress, signal_is_unmaskable, SIGKILL, SIGSTOP,
    derive_edge_vector, CONTROL_PLANE_PROTOCOL_VERSION, DISPLAY_CONTROL_SUBSCRIBE_TRIGGERED,
};
use spin::Mutex;

#[cfg(feature = "analytics")]
mod analytics;
#[cfg(feature = "analytics")]
pub use analytics::*;

/// Whether the graph metrics are compiled in.
pub const HAS_ANALYTICS: bool = cfg!(feature = "analytics");

/// Monotonic counter incremented on every successful edge mutation
/// applied through `apply_edge_mutation` / `RuntimeDispatcher`.
/// Subscribers (k-scene, shell `show mutations`, journal flush) use it
/// as a cheap "did anything change?" probe without locking RUNTIME.
static GRAPH_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Stable key used when deriving the EdgeId for a Cypher-introduced
/// Mount edge.  Keeping it constant means the same (from, to) pair
/// always maps to the same EdgeId — which makes RemoveEdge addressable
/// without the caller remembering the id we returned.
const MUTATION_MOUNT_EDGE_KEY: &str = "cypher.mount";
const MUTATION_USE_EDGE_KEY: &str = "cypher.use";
const MUTATION_LINK_EDGE_KEY: &str = "cypher.link";
/// ADR-019 slice 0.5 — fork's capability-edge copy path.
const MUTATION_CALL_EDGE_KEY: &str = "cypher.call";
/// Boot-manifest self-repair only; matches the literal used by the
/// inline `MutationDispatcher for GraphRuntime` impl above.
const MUTATION_DEPEND_EDGE_KEY: &str = "manifest.depend";

/// Capacity of the audited-mutation ring.  Shell `show mutations`
/// renders the contents in reverse insertion order; older entries are
/// overwritten silently when the supervisor gate continues to fire.
pub const AUDIT_RING_CAPACITY: usize = 16;

#[derive(Clone, Copy)]
struct AuditRing {
    slots: [Option<ControlPlaneEnvelope>; AUDIT_RING_CAPACITY],
    /// Next write position; ring is full once `wrote >= capacity`.
    head: usize,
    /// Total push count (saturating).  Lets shell render "since boot:
    /// N" without scanning the ring.
    wrote: u64,
}

impl AuditRing {
    const fn new() -> Self {
        Self {
            slots: [None; AUDIT_RING_CAPACITY],
            head: 0,
            wrote: 0,
        }
    }

    fn push(&mut self, env: ControlPlaneEnvelope) {
        self.slots[self.head] = Some(env);
        self.head = (self.head + 1) % AUDIT_RING_CAPACITY;
        self.wrote = self.wrote.saturating_add(1);
    }

    /// Copy entries into `out` in newest-first order, up to `out.len()`.
    /// Returns the number actually written.
    fn snapshot(&self, out: &mut [Option<ControlPlaneEnvelope>]) -> usize {
        let mut count = 0;
        for offset in 1..=AUDIT_RING_CAPACITY {
            if count >= out.len() {
                break;
            }
            let idx = (self.head + AUDIT_RING_CAPACITY - offset) % AUDIT_RING_CAPACITY;
            match self.slots[idx] {
                Some(env) => {
                    out[count] = Some(env);
                    count += 1;
                }
                None => break,
            }
        }
        count
    }
}

static AUDIT_RING: Mutex<AuditRing> = Mutex::new(AuditRing::new());

pub const MAX_PLUGINS: usize = 32;
pub const MAX_NODES: usize = 128;
pub const MAX_EDGES: usize = 512;
pub const MAX_SUBSCRIBE_PAIRS: usize = 64;
pub const MAX_READY_QUEUE: usize = 256;
pub const MAX_SIGNAL_QUEUE: usize = 512;
pub const MAX_FAULT_QUEUE: usize = 32;

/// Audit P1 #3 — node-granular fault attribution.
///
/// When a native executor returns `ExecStatus::Fault`, the runtime
/// captures the failing node together with the caller-chain context and
/// the terminal status.  Prior to this struct the fault queue stored
/// only the bare `VectorAddress`, which made it impossible for the
/// supervisor or audit log to distinguish "module X faulted on its own"
/// from "module X faulted while servicing a signal posted by module Y".
/// The caller field is `None` for top-of-stack dispatches (boot
/// bootstrap, idle pump) and `Some(prev_dispatch_vec)` whenever the
/// executor was invoked from inside another node's dispatch frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FaultEvent {
    pub callee: VectorAddress,
    pub caller: Option<VectorAddress>,
    pub status: ExecStatus,
}

impl FaultEvent {
    pub const EMPTY: Self = Self {
        callee: VectorAddress::new(0, 0, 0, 0),
        caller: None,
        status: ExecStatus::Done,
    };
}
pub const MAX_CALL_FRAMES: usize = 64;
pub const MAX_WAITSETS: usize = 64;
pub const MAX_BARRIERS: usize = 32;
pub const MAX_CONTROL_PLANE_MESSAGES: usize = 256;
/// Dedicated queue for high-priority signals (Control / Spawn / Terminate).
/// Drained before `signal_queue` in `next_work_item` so lifecycle signals
/// are never starved behind a flood of Data traffic.
pub const MAX_CONTROL_SIGNAL_QUEUE: usize = 64;
pub const NODE_ARENA_PAGES: usize = 64;
/// Structural mutation ring capacity (wraps when full, oldest entries lost).
pub const MAX_DIFF_RING: usize = 128;
/// V2.15: per-node u8 property slots for reactive signal val encoding.
pub const MAX_NODE_PROPS_U8: usize = 16;
/// V2.55: per-node u32 attribute slots — palette colors, flags, arbitrary scalars.
pub const MAX_NODE_PROPS_U32: usize = 32;
/// V2.24: per-node signal trace ring depth — most recent N dispatches.
pub const MAX_NODE_TRACE: usize = 16;
/// V2.25: per-node lifecycle event log depth — most recent N transitions.
pub const MAX_NODE_LOG: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeError {
    PluginTableFull,
    NodeTableFull,
    EdgeTableFull,
    ReadyQueueFull,
    SignalQueueFull,
    ControlPlaneQueueFull,
    NodeArenaFull,
    PluginNotFound,
    NodeNotFound,
    EdgeNotFound,
    LegacyCellMissing,
    NativeExecutorMissing,
    SubscribeTableFull,
    /// V2.55: all slots in a per-node property table (node_props_u8 or node_props_u32) are used.
    PropTableFull,
    Fault(&'static str),
}

#[derive(Clone, Copy)]
struct RingQueue<T: Copy, const N: usize> {
    buffer: [Option<T>; N],
    head: usize,
    tail: usize,
}

impl<T: Copy, const N: usize> RingQueue<T, N> {
    const fn new() -> Self {
        Self {
            buffer: [None; N],
            head: 0,
            tail: 0,
        }
    }

    fn push(&mut self, value: T) -> Result<(), RuntimeError> {
        let next_head = (self.head + 1) % N;
        if next_head == self.tail {
            return Err(RuntimeError::ReadyQueueFull);
        }
        self.buffer[self.head] = Some(value);
        self.head = next_head;
        Ok(())
    }

    fn push_signal(&mut self, value: T) -> Result<(), RuntimeError> {
        let next_head = (self.head + 1) % N;
        if next_head == self.tail {
            return Err(RuntimeError::SignalQueueFull);
        }
        self.buffer[self.head] = Some(value);
        self.head = next_head;
        Ok(())
    }

    fn push_control_plane(&mut self, value: T) -> Result<(), RuntimeError> {
        let next_head = (self.head + 1) % N;
        if next_head == self.tail {
            return Err(RuntimeError::ControlPlaneQueueFull);
        }
        self.buffer[self.head] = Some(value);
        self.head = next_head;
        Ok(())
    }

    /// J.7 — return entries oldest-first as a Vec-like collection
    /// (caller copies out).  Used by the priority-aware ready
    /// queue scanner; could become an Iterator but we collect for
    /// simpler logic.
    fn snapshot_oldest_first(&self) -> [Option<T>; N] {
        let mut out = [None; N];
        let mut cursor = self.tail;
        let mut i = 0usize;
        while cursor != self.head {
            out[i] = self.buffer[cursor];
            i += 1;
            cursor = (cursor + 1) % N;
        }
        out
    }

    /// J.7 — remove the i-th entry from the oldest-first snapshot
    /// order, sliding subsequent entries forward.  Used to extract
    /// a chosen non-head entry without destroying queue order.
    fn remove_at_index(&mut self, target: usize) -> Option<T> {
        if self.head == self.tail {
            return None;
        }
        // Build a fresh sequence excluding the target.
        let snap = self.snapshot_oldest_first();
        let mut got = None;
        let mut new_tail_seq: [Option<T>; N] = [None; N];
        let mut write = 0;
        let mut read = 0;
        while let Some(item) = snap[read] {
            if read == target {
                got = Some(item);
            } else {
                new_tail_seq[write] = Some(item);
                write += 1;
            }
            read += 1;
            if read >= N { break; }
        }
        // Reset and re-push.
        self.tail = 0;
        self.head = 0;
        self.buffer = [None; N];
        for i in 0..write {
            if let Some(v) = new_tail_seq[i] {
                self.buffer[self.head] = Some(v);
                self.head = (self.head + 1) % N;
            }
        }
        got
    }

    fn pop(&mut self) -> Option<T> {
        if self.head == self.tail {
            return None;
        }
        let value = self.buffer[self.tail].take();
        self.tail = (self.tail + 1) % N;
        value
    }

    fn len(&self) -> usize {
        if self.head >= self.tail {
            self.head - self.tail
        } else {
            N - self.tail + self.head
        }
    }

    fn is_empty(&self) -> bool {
        self.head == self.tail
    }

    /// Copy up to `out.len()` items from tail (oldest) without consuming them.
    /// Returns the number written into `out`.
    fn peek(&self, out: &mut [T]) -> usize {
        let n = out.len().min(self.len());
        for i in 0..n {
            if let Some(v) = self.buffer[(self.tail + i) % N] {
                out[i] = v;
            }
        }
        n
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PluginLoadState {
    Discovered,
    Loaded,
    Faulted,
}

#[derive(Clone, Copy)]
struct PluginRecord {
    manifest: PluginManifest,
    state: PluginLoadState,
}

type LegacyCellPtr = [usize; 2];

#[derive(Clone, Copy)]
struct NativeExecutorBinding {
    vtable: NodeExecutorVTable,
    initialized: bool,
}

#[derive(Clone, Copy)]
enum NodeBinding {
    Unbound,
    Legacy(LegacyCellPtr),
    Native(NativeExecutorBinding),
}

#[derive(Clone, Copy)]
struct NodeRecord {
    plugin_id: PluginId,
    spec: NodeSpec,
    vector: VectorAddress,
    lifecycle: NodeLifecycle,
    runtime_page: usize,
    binding: NodeBinding,
    /// Active supervisor-issued instance for this node, if any.
    /// `NodeInstanceId::ZERO` means "no instance bound" — boot-time
    /// builtin nodes operate in this mode until the supervisor calls
    /// `bind_instance`.
    instance_id: NodeInstanceId,
    /// Cumulative signals dispatched to this node since registration
    /// (saturates at u32::MAX; matches `NodeProcSummary`/`NodeTraceEntry::serial`).
    signal_count: u32,
    /// Count of outbound Stream edges from this node.  Used to short-circuit
    /// the O(MAX_EDGES) fan-out scan when there are no Stream subscribers.
    stream_out_count: u8,
    /// Conditional-route table (LangGraph-style edge fan-out).
    /// Populated via `register_node_routes` after the node is registered.
    routes: [ConditionalRoute; MAX_CONDITIONAL_ROUTES],
    route_count: u8,
    /// Phase J.7 — scheduling priority hint.  128 = normal (default);
    /// >128 = high priority (jumps the ready queue); <128 = background.
    /// `next_work_item` scans the ready queue and pops the highest-
    /// priority entry; FIFO order is preserved among entries of equal
    /// priority.  Public API: `set_node_priority` / `node_priority`.
    priority: u8,
    /// Phase L.4 — soft deadline in RDTSC cycles.  0 means "no
    /// deadline".  The dispatch wrapper measures cycle delta around
    /// each executor invocation; when delta > deadline_cycles the
    /// runtime emits a Fault control-plane envelope (NON-fatal — the
    /// kernel can't preempt a single dispatch in-flight, but the
    /// audit trail flags the overrun).  Public API:
    /// `set_node_deadline` / `node_deadline` / `deadline_overrun_count`.
    deadline_cycles: u64,
}

/// Default scheduling priority for newly-registered nodes.  See
/// `NodeRecord::priority`.
pub const NODE_PRIORITY_DEFAULT: u8 = 128;
/// Helper constant for plugins that want their handlers to run
/// ahead of the default-priority cohort (e.g., latency-critical
/// IRQ servicers).
pub const NODE_PRIORITY_HIGH: u8 = 192;
/// Background priority — runs only when nothing more urgent is
/// ready.  Useful for telemetry collectors, idle workers.
pub const NODE_PRIORITY_BACKGROUND: u8 = 64;

#[derive(Clone, Copy)]
struct EdgeRecord {
    spec: EdgeSpec,
    edge_vector: EdgeVector,
}

#[derive(Clone, Copy)]
struct RuntimeSignal {
    target: VectorAddress,
    signal: Signal,
}

#[derive(Clone, Copy)]
enum WorkItem {
    Ready(NodeId),
    Signal(RuntimeSignal),
}

#[derive(Clone, Copy)]
struct CallFrame {
    caller: NodeId,
    callee: NodeId,
    _edge_id: EdgeId,
}

#[derive(Clone, Copy)]
struct WaitSet {
    _node: NodeId,
    _dependency: NodeId,
}

#[derive(Clone, Copy)]
struct Barrier {
    _node: NodeId,
    _dependency: NodeId,
}

#[derive(Clone, Copy)]
struct PreparedDispatch {
    slot: usize,
    node_id: NodeId,
    vector: VectorAddress,
    runtime_page: usize,
    binding: NodeBinding,
    instance_id: NodeInstanceId,
}

struct NodeArena {
    owners: [Option<NodeId>; NODE_ARENA_PAGES],
    pages: [[u8; 4096]; NODE_ARENA_PAGES],
}

impl NodeArena {
    const fn new() -> Self {
        Self {
            owners: [None; NODE_ARENA_PAGES],
            pages: [[0; 4096]; NODE_ARENA_PAGES],
        }
    }

    fn allocate(&mut self, owner: NodeId) -> Result<usize, RuntimeError> {
        for (idx, slot) in self.owners.iter_mut().enumerate() {
            if slot.is_none() {
                *slot = Some(owner);
                self.pages[idx][0] = self.pages[idx][0].wrapping_add(0);
                return Ok(idx);
            }
        }
        Err(RuntimeError::NodeArenaFull)
    }

    fn page_ptr(&mut self, page: usize) -> Result<*mut u8, RuntimeError> {
        let slot = self.pages.get_mut(page).ok_or(RuntimeError::NodeArenaFull)?;
        Ok(slot.as_mut_ptr())
    }
}

#[derive(Clone, Copy)]
struct AdjacencyArena {
    slots: [Option<EdgeId>; MAX_EDGES],
}

impl AdjacencyArena {
    const fn new() -> Self {
        Self {
            slots: [None; MAX_EDGES],
        }
    }

    fn allocate(&mut self, edge_id: EdgeId) -> Result<usize, RuntimeError> {
        for (idx, slot) in self.slots.iter_mut().enumerate() {
            if slot.is_none() {
                *slot = Some(edge_id);
                return Ok(idx);
            }
        }
        Err(RuntimeError::EdgeTableFull)
    }

    fn release(&mut self, edge_id: EdgeId) {
        if let Some(slot) = self
            .slots
            .iter()
            .position(|slot| slot.map(|value| value == edge_id).unwrap_or(false))
        {
            self.slots[slot] = None;
        }
    }
}

/// One entry in the cached edge enumeration order: the edge's storage
/// slot plus its endpoints' node slots, resolved once when the order is
/// (re)built so per-edge summaries skip the O(nodes) id lookup that
/// `edge_summary_from_slot` performs.  `u16::MAX` marks an unresolved
/// endpoint.
#[derive(Clone, Copy)]
struct EdgeOrderEntry {
    slot: u16,
    from_slot: u16,
    to_slot: u16,
}

pub struct GraphRuntime {
    plugins: [Option<PluginRecord>; MAX_PLUGINS],
    nodes: [Option<NodeRecord>; MAX_NODES],
    edges: [Option<EdgeRecord>; MAX_EDGES],
    ready_queue: RingQueue<NodeId, MAX_READY_QUEUE>,
    /// High-priority lane: Control / Spawn / Terminate signals.
    /// Always drained before `signal_queue`.
    control_signal_queue: RingQueue<RuntimeSignal, MAX_CONTROL_SIGNAL_QUEUE>,
    signal_queue: RingQueue<RuntimeSignal, MAX_SIGNAL_QUEUE>,
    fault_queue: RingQueue<FaultEvent, MAX_FAULT_QUEUE>,
    call_frames: [Option<CallFrame>; MAX_CALL_FRAMES],
    wait_sets: [Option<WaitSet>; MAX_WAITSETS],
    barriers: [Option<Barrier>; MAX_BARRIERS],
    control_plane: RingQueue<ControlPlaneEnvelope, MAX_CONTROL_PLANE_MESSAGES>,
    /// Phase J.2 — durability primitive.  Every control-plane envelope
    /// also lands here so the kernel maintains a continuous audit log
    /// of its own graph mutations.  Capacity 512 = 20 KB; oldest
    /// entries roll off the front of the ring when full.  Visible via
    /// `journal_count`, `journal_envelope_at`, `journal_snapshot_into`
    /// (for future VFS-backed persistence in J.2.B) and via the
    /// `journal` command in the boot UI.
    journal: gos_journal::JournalRing<512>,
    node_arena: NodeArena,
    adjacency_arena: AdjacencyArena,
    /// Monotonic epoch bumped on every structural mutation (node or edge
    /// add/remove).  Enumeration caches an ordered snapshot keyed on this
    /// epoch, and host bridges can read it to skip re-rendering an
    /// unchanged graph — the change-tracking primitive for live streaming.
    graph_epoch: u64,
    /// V2.3 reactive Subscribe index: pairs of (observed_node, subscriber_node).
    /// When a structural mutation bumps graph_epoch and touches observed_node,
    /// the runtime emits a SubscribeTriggered control-plane envelope for each
    /// matching subscriber — the propagation primitive for Demo #1 and #2.
    subscribe_pairs: [Option<(NodeId, NodeId)>; MAX_SUBSCRIBE_PAIRS],
    /// V2.15 node property store: maps NodeId → u8 val embedded as the `val`
    /// field of `Signal::Control { cmd: DISPLAY_CONTROL_SUBSCRIBE_TRIGGERED }`.
    /// Populated by plugins at boot to declare their reactive signal val so
    /// `fire_subscribers` can encode the active Use-edge target without
    /// hard-coding any theme knowledge inside the runtime.
    node_props_u8: [(NodeId, u8); MAX_NODE_PROPS_U8],
    /// V2.55: per-node u32 attribute slots — stores arbitrary scalar attributes
    /// (palette colors, flags, counters) keyed by NodeId. Parallel to node_props_u8
    /// but wider; forms the graph-native replacement for hardcoded PAL_U32 constants.
    node_props_u32: [(NodeId, u32); MAX_NODE_PROPS_U32],
    /// Cached node enumeration order: storage-slot indices sorted by
    /// vector key, rebuilt lazily when `node_order_epoch != graph_epoch`.
    node_order: [u16; MAX_NODES],
    node_order_len: usize,
    node_order_epoch: u64,
    /// Cached edge enumeration order (with resolved endpoint slots),
    /// rebuilt lazily when `edge_order_epoch != graph_epoch`.
    edge_order: [EdgeOrderEntry; MAX_EDGES],
    edge_order_len: usize,
    edge_order_epoch: u64,
    tick: u64,
    /// Structural mutation changelog ring — one entry per node/edge add or remove.
    /// Wraps around when full; head points to the next write slot.
    diff_ring: [GraphDiffEntry; MAX_DIFF_RING],
    diff_ring_head: usize,
    /// Total structural mutations ever recorded (monotonic; used to detect wrap).
    diff_total: u64,
    /// V2.24 per-node signal trace rings, indexed by node slot.
    /// Each ring holds the most recent MAX_NODE_TRACE signal dispatches for that node.
    node_trace: [[NodeTraceEntry; MAX_NODE_TRACE]; MAX_NODES],
    /// Next write position in each node's trace ring.
    node_trace_head: [u8; MAX_NODES],
    /// V2.27: Total trace entries ever written per node slot (monotonic; saturates at u32::MAX).
    /// Separate from signal_count so node trace clear can reset it without affecting proc stats.
    node_trace_count: [u32; MAX_NODES],
    /// V2.25 per-node lifecycle event log rings, indexed by node slot.
    /// Each ring records the most recent MAX_NODE_LOG lifecycle transitions.
    node_log: [[NodeLogEntry; MAX_NODE_LOG]; MAX_NODES],
    /// Next write position in each node's log ring.
    node_log_head: [u8; MAX_NODES],
    /// Total lifecycle events ever logged per node slot (monotonic; saturates at u16::MAX).
    node_log_total: [u16; MAX_NODES],
    /// ADR-019 §四 — sigprocmask, one bit per POSIX signal number (bit
    /// `n` = signal `n+1`, matching glibc's sigset_t convention). A set
    /// bit blocks delivery of that signal to this node.
    sig_mask: [u64; MAX_NODES],
    /// ADR-019 §四 — signals currently blocked-and-pending for this node
    /// (POSIX standard signals don't queue multiple pending instances of
    /// the same number, so a bitmask is the correct shape, not a count).
    /// Cleared for a bit the moment that signal is unblocked and delivered.
    sig_pending: [u64; MAX_NODES],
    /// ADR-019 §四 — sigaction disposition per signal number, 2 bits each
    /// (64 signals × 2 bits = 128 bits, exactly a u128): bits
    /// `[2n, 2n+1]` hold signal `n+1`'s `SigDisposition`. There is no
    /// per-signal handler *function pointer* to register here -- every
    /// node already has exactly one dispatch entry point (`on_event`),
    /// so `Catch` means "let it reach that entry point as
    /// `Signal::Posix`", not "call a different function".
    sig_disposition: [u128; MAX_NODES],
}

impl Default for GraphRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl GraphRuntime {
    pub const fn new() -> Self {
        Self {
            plugins: [None; MAX_PLUGINS],
            nodes: [None; MAX_NODES],
            edges: [None; MAX_EDGES],
            ready_queue: RingQueue::new(),
            control_signal_queue: RingQueue::new(),
            signal_queue: RingQueue::new(),
            fault_queue: RingQueue::new(),
            call_frames: [None; MAX_CALL_FRAMES],
            wait_sets: [None; MAX_WAITSETS],
            barriers: [None; MAX_BARRIERS],
            control_plane: RingQueue::new(),
            journal: gos_journal::JournalRing::new(),
            node_arena: NodeArena::new(),
            adjacency_arena: AdjacencyArena::new(),
            graph_epoch: 0,
            subscribe_pairs: [None; MAX_SUBSCRIBE_PAIRS],
            node_props_u8: [(NodeId::ZERO, 0u8); MAX_NODE_PROPS_U8],
            node_props_u32: [(NodeId::ZERO, 0u32); MAX_NODE_PROPS_U32],
            node_order: [0u16; MAX_NODES],
            node_order_len: 0,
            node_order_epoch: u64::MAX,
            edge_order: [EdgeOrderEntry {
                slot: 0,
                from_slot: u16::MAX,
                to_slot: u16::MAX,
            }; MAX_EDGES],
            edge_order_len: 0,
            edge_order_epoch: u64::MAX,
            tick: 0,
            diff_ring: [GraphDiffEntry::EMPTY; MAX_DIFF_RING],
            diff_ring_head: 0,
            diff_total: 0,
            node_trace: [[NodeTraceEntry::EMPTY; MAX_NODE_TRACE]; MAX_NODES],
            node_trace_head: [0u8; MAX_NODES],
            node_trace_count: [0u32; MAX_NODES],
            node_log: [[NodeLogEntry::EMPTY; MAX_NODE_LOG]; MAX_NODES],
            node_log_head: [0u8; MAX_NODES],
            node_log_total: [0u16; MAX_NODES],
            sig_mask: [0u64; MAX_NODES],
            sig_pending: [0u64; MAX_NODES],
            sig_disposition: [0u128; MAX_NODES],
        }
    }

    pub fn emit_control_plane(
        &mut self,
        kind: ControlPlaneMessageKind,
        subject: [u8; 16],
        arg0: u64,
        arg1: u64,
    ) {
        let env = ControlPlaneEnvelope {
            version: CONTROL_PLANE_PROTOCOL_VERSION,
            kind,
            subject,
            arg0,
            arg1,
        };
        let _ = self.control_plane.push_control_plane(env);
        // Mirror into the persistent journal (not drained by consumers).
        CP_JOURNAL.lock().push(env);
        // Phase J.2 — continuous audit log via the journal ring.
        // Ring overwrites oldest when full so the kernel maintains a
        // bounded recent-history window without ever blocking.
        self.journal.push(&env);
    }

    /// Phase J.2 — number of journal entries currently stored.
    pub fn journal_len(&self) -> usize {
        self.journal.len()
    }

    /// Phase J.2 — lifetime envelope count (across overwrites).
    pub fn journal_lifetime(&self) -> u64 {
        self.journal.lifetime_pushed()
    }

    /// Phase J.2 — read the i-th OLDEST stored envelope.
    pub fn journal_envelope_at(&self, i: usize) -> Option<ControlPlaneEnvelope> {
        self.journal.envelope_at(i)
    }

    /// Phase J.2 — serialize the journal (header + records) into the
    /// caller's buffer.  Used by the J.2.B follow-up that writes the
    /// blob through VFS for true cross-reboot persistence.
    pub fn journal_snapshot_into(&self, out: &mut [u8]) -> Result<usize, gos_journal::JournalError> {
        self.journal.flush_into(out)
    }

    fn plugin_slot(&self, plugin_id: PluginId) -> Option<usize> {
        self.plugins.iter().position(|slot| {
            slot.map(|record| record.manifest.plugin_id == plugin_id)
                .unwrap_or(false)
        })
    }

    fn node_slot_by_id(&self, node_id: NodeId) -> Option<usize> {
        self.nodes.iter().position(|slot| {
            slot.map(|record| record.spec.node_id == node_id)
                .unwrap_or(false)
        })
    }

    fn node_slot_by_vec(&self, vector: VectorAddress) -> Option<usize> {
        self.nodes.iter().position(|slot| {
            slot.map(|record| record.vector == vector).unwrap_or(false)
        })
    }

    fn edge_slot(&self, edge_id: EdgeId) -> Option<usize> {
        self.edges.iter().position(|slot| {
            slot.map(|record| record.spec.edge_id == edge_id)
                .unwrap_or(false)
        })
    }

    fn edge_slot_by_vector(&self, edge_vector: EdgeVector) -> Option<usize> {
        self.edges.iter().position(|slot| {
            slot.map(|record| record.edge_vector == edge_vector)
                .unwrap_or(false)
        })
    }

    fn plugin_name(&self, plugin_id: PluginId) -> &'static str {
        self.plugin_slot(plugin_id)
            .and_then(|slot| self.plugins[slot].map(|record| record.manifest.name))
            .unwrap_or("UNKNOWN")
    }

    fn node_summary_from_slot(&self, slot: usize) -> Option<GraphNodeSummary> {
        let record = self.nodes.get(slot).and_then(|slot| *slot)?;
        Some(GraphNodeSummary {
            vector: record.vector,
            node_id: record.spec.node_id,
            plugin_id: record.plugin_id,
            plugin_name: self.plugin_name(record.plugin_id),
            local_node_key: record.spec.local_node_key,
            node_type: record.spec.node_type,
            sub_domain: record.spec.node_type.sub_domain(),
            lifecycle: record.lifecycle,
            entry_policy: record.spec.entry_policy,
            executor_id: record.spec.executor_id,
            export_count: record.spec.exports.len(),
            signal_count: record.signal_count as u64,
        })
    }

    fn proc_summary_from_slot(&self, slot: usize) -> Option<NodeProcSummary> {
        let record = self.nodes.get(slot).and_then(|s| *s)?;
        let node_id = record.spec.node_id;
        let edge_out_count = self
            .edges
            .iter()
            .filter(|e| e.map(|r| r.spec.from_node == node_id).unwrap_or(false))
            .count() as u16;
        Some(NodeProcSummary {
            vector: record.vector,
            local_node_key: record.spec.local_node_key,
            plugin_name: self.plugin_name(record.plugin_id),
            lifecycle: record.lifecycle,
            signal_count: record.signal_count,
            edge_out_count,
        })
    }

    /// Return a page of `NodeProcSummary` entries sorted by vector address.
    /// Returns `(total_nodes, filled)`.
    pub fn proc_page<const N: usize>(
        &mut self,
        offset: usize,
        out: &mut [NodeProcSummary; N],
    ) -> (usize, usize) {
        self.refresh_node_order();
        let total = self.node_order_len;
        let mut returned = 0usize;
        let mut cursor = offset.min(total);
        while cursor < total && returned < N {
            let slot = self.node_order[cursor] as usize;
            if let Some(summary) = self.proc_summary_from_slot(slot) {
                out[returned] = summary;
                returned += 1;
            }
            cursor += 1;
        }
        (total, returned)
    }

    /// Total number of registered nodes (same as `node_page` total).
    pub fn proc_count(&self) -> usize {
        self.nodes.iter().filter(|s| s.is_some()).count()
    }

    /// Return a `NodeProcSummary` for the single node whose vector matches `vec`.
    /// Returns `None` if no registered node has that vector address.
    pub fn proc_stat_for_vector(&self, vec: VectorAddress) -> Option<NodeProcSummary> {
        let slot = self.nodes.iter().position(|s| {
            s.map(|r| r.vector == vec).unwrap_or(false)
        })?;
        self.proc_summary_from_slot(slot)
    }

    /// Count registered nodes whose vector address has the given `l4` domain byte.
    pub fn node_count_for_l4(&self, l4: u8) -> usize {
        self.nodes
            .iter()
            .filter(|s| s.map(|r| r.vector.l4 == l4).unwrap_or(false))
            .count()
    }

    /// Return a page of `GraphNodeSummary` for nodes in the given l4 domain,
    /// sorted by vector address.  Returns `(total_in_domain, filled)`.
    pub fn node_page_l4<const N: usize>(
        &mut self,
        l4: u8,
        offset: usize,
        out: &mut [GraphNodeSummary; N],
    ) -> (usize, usize) {
        self.refresh_node_order();
        let mut total = 0usize;
        let mut returned = 0usize;
        let mut cursor = 0usize;
        for i in 0..self.node_order_len {
            let slot = self.node_order[i] as usize;
            let matches = self
                .nodes
                .get(slot)
                .and_then(|s| *s)
                .map(|r| r.vector.l4 == l4)
                .unwrap_or(false);
            if matches {
                if cursor >= offset && returned < N {
                    if let Some(summary) = self.node_summary_from_slot(slot) {
                        out[returned] = summary;
                        returned += 1;
                    }
                }
                total += 1;
                cursor += 1;
            }
        }
        (total, returned)
    }

    /// Count nodes currently in `NodeLifecycle::Faulted` state.
    pub fn faulted_node_count(&self) -> usize {
        self.nodes
            .iter()
            .filter(|s| s.map(|r| r.lifecycle == NodeLifecycle::Faulted).unwrap_or(false))
            .count()
    }

    /// How many valid entries are currently in the structural diff ring.
    /// Equals `min(diff_total, MAX_DIFF_RING)`.
    pub fn diff_ring_fill(&self) -> usize {
        self.diff_total.min(MAX_DIFF_RING as u64) as usize
    }

    // ── Plugin inventory API (V2.20) ──────────────────────────────────────────

    fn plugin_summary_from_slot(&self, slot: usize) -> Option<PluginSummary> {
        let record = self.plugins[slot]?;
        let node_count = self
            .nodes
            .iter()
            .filter(|s| s.map(|r| r.plugin_id == record.manifest.plugin_id).unwrap_or(false))
            .count();
        Some(PluginSummary {
            plugin_id:  record.manifest.plugin_id,
            name:       record.manifest.name,
            version:    record.manifest.version,
            state: match record.state {
                PluginLoadState::Discovered => PluginState::Discovered,
                PluginLoadState::Loaded     => PluginState::Loaded,
                PluginLoadState::Faulted    => PluginState::Faulted,
            },
            node_count,
        })
    }

    /// Return a page of `PluginSummary` in discovery order.
    /// Returns `(total_plugins, filled)`.
    pub fn plugin_page<const N: usize>(
        &self,
        offset: usize,
        out: &mut [PluginSummary; N],
    ) -> (usize, usize) {
        let mut total = 0usize;
        let mut returned = 0usize;
        let mut cursor = 0usize;
        for slot in 0..MAX_PLUGINS {
            if self.plugins[slot].is_none() {
                continue;
            }
            if cursor >= offset && returned < N {
                if let Some(summary) = self.plugin_summary_from_slot(slot) {
                    out[returned] = summary;
                    returned += 1;
                }
            }
            total += 1;
            cursor += 1;
        }
        (total, returned)
    }

    /// Total number of registered (discovered) plugins.
    pub fn plugin_count(&self) -> usize {
        self.plugins.iter().filter(|s| s.is_some()).count()
    }

    fn edge_summary_from_slot(
        &self,
        slot: usize,
        direction: GraphEdgeDirection,
    ) -> Option<GraphEdgeSummary> {
        let record = self.edges.get(slot).and_then(|slot| *slot)?;
        let from_slot = self.node_slot_by_id(record.spec.from_node)?;
        let to_slot = self.node_slot_by_id(record.spec.to_node)?;
        self.edge_summary_resolved(slot, from_slot, to_slot, direction)
    }

    /// Build an edge summary from a storage slot whose endpoints are
    /// already resolved to node slots.  The cached `edge_page` fast path
    /// uses this so each edge avoids the two O(nodes) id lookups that
    /// `edge_summary_from_slot` performs.  An out-of-range endpoint slot
    /// (e.g. `u16::MAX`, unresolved when the order was built) yields
    /// `None`, matching the skip behaviour of the lookup path.
    fn edge_summary_resolved(
        &self,
        slot: usize,
        from_slot: usize,
        to_slot: usize,
        direction: GraphEdgeDirection,
    ) -> Option<GraphEdgeSummary> {
        let record = self.edges.get(slot).and_then(|slot| *slot)?;
        let from = self.nodes.get(from_slot).and_then(|slot| *slot)?;
        let to = self.nodes.get(to_slot).and_then(|slot| *slot)?;
        Some(GraphEdgeSummary {
            edge_vector: record.edge_vector,
            edge_id: record.spec.edge_id,
            direction,
            from_vector: from.vector,
            from_key: from.spec.local_node_key,
            to_vector: to.vector,
            to_key: to.spec.local_node_key,
            edge_type: record.spec.edge_type,
            route_policy: record.spec.route_policy,
            capability_namespace: record.spec.capability_namespace,
            capability_binding: record.spec.capability_binding,
            weight: record.spec.weight,
            acl_mask: record.spec.acl_mask,
        })
    }

    fn state_delta(&mut self, node_id: NodeId, state: NodeLifecycle) {
        self.emit_control_plane(ControlPlaneMessageKind::StateDelta, node_id.0, state as u64, self.tick);
        // V2.25: append lifecycle transition to the per-node log ring.
        if let Some(slot) = self.node_slot_by_id(node_id) {
            let entry = NodeLogEntry { tick: self.tick, lifecycle: state as u8, _pad: [0u8; 7] };
            let head = self.node_log_head[slot] as usize;
            self.node_log[slot][head] = entry;
            self.node_log_head[slot] = ((head + 1) % MAX_NODE_LOG) as u8;
            self.node_log_total[slot] = self.node_log_total[slot].saturating_add(1);
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Current structural epoch (see the `graph_epoch` field).  Bumped on
    /// every node/edge add or remove; stable across pure reads.
    pub fn graph_epoch(&self) -> u64 {
        self.graph_epoch
    }

    /// Push one entry into the structural mutation ring (overwrites oldest when full).
    fn push_diff(&mut self, kind: GraphDiffKind, from_vec: VectorAddress, to_vec: VectorAddress, label: &[u8]) {
        let mut lbl = [0u8; 16];
        let n = label.len().min(16);
        lbl[..n].copy_from_slice(&label[..n]);
        self.diff_ring[self.diff_ring_head] = GraphDiffEntry {
            epoch: self.graph_epoch,
            kind,
            from_vector: from_vec,
            to_vector: to_vec,
            label: lbl,
        };
        self.diff_ring_head = (self.diff_ring_head + 1) % MAX_DIFF_RING;
        self.diff_total = self.diff_total.wrapping_add(1);
    }

    /// Return all diff entries recorded after `since_epoch`, filling `out`
    /// in chronological order.  Returns `(total_matching, filled)`.
    pub fn graph_diff_since<const N: usize>(
        &self,
        since_epoch: u64,
        out: &mut [GraphDiffEntry; N],
    ) -> (usize, usize) {
        // Walk the ring in insertion order starting from the oldest live slot.
        let count = self.diff_total.min(MAX_DIFF_RING as u64) as usize;
        let oldest = if self.diff_total <= MAX_DIFF_RING as u64 {
            0
        } else {
            self.diff_ring_head // head is the oldest when ring is full
        };
        let mut total = 0usize;
        let mut filled = 0usize;
        for i in 0..count {
            let slot = (oldest + i) % MAX_DIFF_RING;
            let entry = &self.diff_ring[slot];
            if entry.epoch > since_epoch {
                total += 1;
                if filled < N {
                    out[filled] = *entry;
                    filled += 1;
                }
            }
        }
        (total, filled)
    }

    /// Total structural diff entries ever pushed (monotonic; wraps at u64::MAX).
    pub fn diff_total(&self) -> u64 {
        self.diff_total
    }

    /// Register a reactive Subscribe pair: whenever a structural mutation
    /// touches `observed` (node/edge add or remove that bumps graph_epoch),
    /// the runtime emits `SubscribeTriggered` for `subscriber`.  Idempotent:
    /// registering the same pair twice is a no-op.
    pub fn register_subscribe_pair(
        &mut self,
        observed: NodeId,
        subscriber: NodeId,
    ) -> Result<(), RuntimeError> {
        for pair in self.subscribe_pairs.iter().flatten() {
            if pair.0 == observed && pair.1 == subscriber {
                return Ok(());
            }
        }
        let slot = self
            .subscribe_pairs
            .iter_mut()
            .find(|s| s.is_none())
            .ok_or(RuntimeError::SubscribeTableFull)?;
        *slot = Some((observed, subscriber));
        Ok(())
    }

    /// Number of active (non-None) subscribe pairs.  Callers can compare
    /// this against `MAX_SUBSCRIBE_PAIRS` to check table headroom before
    /// registering many pairs in a tight loop.
    pub fn subscribe_pair_count(&self) -> usize {
        self.subscribe_pairs.iter().filter(|s| s.is_some()).count()
    }

    /// Remove an (observed, subscriber) pair from the subscribe table.
    /// No-ops silently when the pair is not present.
    pub fn unregister_subscribe_pair(&mut self, observed: NodeId, subscriber: NodeId) {
        for slot in self.subscribe_pairs.iter_mut() {
            if *slot == Some((observed, subscriber)) {
                *slot = None;
                return;
            }
        }
    }

    /// V2.15: Register a u8 property value for a node used as the reactive
    /// signal val when that node is the active Use-edge target of an observed
    /// node. Idempotent: re-registering the same NodeId overwrites the val.
    /// Returns false when the table is full (MAX_NODE_PROPS_U8 slots).
    pub fn register_node_prop_u8(&mut self, node_id: NodeId, val: u8) -> bool {
        for slot in self.node_props_u8.iter_mut() {
            if slot.0 == node_id {
                slot.1 = val;
                return true;
            }
        }
        for slot in self.node_props_u8.iter_mut() {
            if slot.0 == NodeId::ZERO {
                *slot = (node_id, val);
                return true;
            }
        }
        false
    }

    fn node_prop_u8(&self, node_id: NodeId) -> Option<u8> {
        self.node_props_u8.iter().find_map(|&(id, val)| {
            if id == node_id && id != NodeId::ZERO { Some(val) } else { None }
        })
    }

    /// V2.55: Store a u32 attribute on a node (palette color, flag, scalar).
    /// Idempotent: re-registering the same NodeId overwrites the val.
    /// Returns false when the table is full (MAX_NODE_PROPS_U32 slots).
    pub fn register_node_prop_u32(&mut self, node_id: NodeId, val: u32) -> bool {
        for slot in self.node_props_u32.iter_mut() {
            if slot.0 == node_id {
                slot.1 = val;
                return true;
            }
        }
        for slot in self.node_props_u32.iter_mut() {
            if slot.0 == NodeId::ZERO {
                *slot = (node_id, val);
                return true;
            }
        }
        false
    }

    /// V2.55: Retrieve the u32 attribute stored for `node_id`, or None if absent.
    pub fn node_prop_u32(&self, node_id: NodeId) -> Option<u32> {
        self.node_props_u32.iter().find_map(|&(id, val)| {
            if id == node_id && id != NodeId::ZERO { Some(val) } else { None }
        })
    }

    /// V2.55: Set a u32 attribute on the node at `vector`.
    /// Returns Err(NodeNotFound) if no node is registered at that vector.
    /// Returns Err(PropTableFull) if the attribute table is full.
    pub fn node_attr_set_inner(&mut self, vector: VectorAddress, val: u32) -> Result<(), RuntimeError> {
        let node_id = self.node_id_for_vec(vector).ok_or(RuntimeError::NodeNotFound)?;
        if self.register_node_prop_u32(node_id, val) {
            Ok(())
        } else {
            Err(RuntimeError::PropTableFull)
        }
    }

    /// V2.55: Get the u32 attribute stored on the node at `vector`, or None.
    pub fn node_attr_get_inner(&self, vector: VectorAddress) -> Option<u32> {
        let node_id = self.node_id_for_vec(vector)?;
        self.node_prop_u32(node_id)
    }

    /// V2.58: List all nodes that have a u32 attribute set.
    /// Fills `out_vec` / `out_val` in table order, skipping free (ZERO) slots.
    /// Returns the number of entries written (≤ N).
    pub fn node_attr_list_inner<const N: usize>(
        &self,
        out_vec: &mut [VectorAddress; N],
        out_val: &mut [u32; N],
    ) -> usize {
        let mut count = 0usize;
        for &(node_id, val) in self.node_props_u32.iter() {
            if node_id == NodeId::ZERO { continue; }
            if count >= N { break; }
            out_vec[count] = self.node_vector(node_id).unwrap_or(VectorAddress::new(0, 0, 0, 0));
            out_val[count] = val;
            count += 1;
        }
        count
    }

    /// V2.60: List all nodes that have a u8 attribute set.
    /// Fills `out_vec` / `out_val` in table order, skipping free (ZERO) slots.
    /// Returns the number of entries written (≤ N).
    pub fn node_attr_list_u8_inner<const N: usize>(
        &self,
        out_vec: &mut [VectorAddress; N],
        out_val: &mut [u8; N],
    ) -> usize {
        let mut count = 0usize;
        for &(node_id, val) in self.node_props_u8.iter() {
            if node_id == NodeId::ZERO { continue; }
            if count >= N { break; }
            out_vec[count] = self.node_vector(node_id).unwrap_or(VectorAddress::new(0, 0, 0, 0));
            out_val[count] = val;
            count += 1;
        }
        count
    }

    /// V2.15: Return the NodeId pointed to by the first Use edge originating
    /// from `source`. Used by `fire_subscribers` to encode which variant of an
    /// observed node is currently active as the reactive signal val.
    pub fn active_use_target(&self, source: NodeId) -> Option<NodeId> {
        self.edges.iter().flatten().find_map(|rec| {
            if rec.spec.from_node == source && rec.spec.edge_type == RuntimeEdgeType::Use {
                Some(rec.spec.to_node)
            } else {
                None
            }
        })
    }

    /// Emit `SubscribeTriggered` for every subscriber of `changed`.
    /// Called internally after any structural mutation that bumps graph_epoch.
    /// V2.15: also posts `Signal::Control { cmd: DISPLAY_CONTROL_SUBSCRIBE_TRIGGERED }`
    /// directly to each subscriber's runtime queue so nodes can react synchronously
    /// without polling the control-plane. The val encodes the active Use-edge
    /// target's registered node property (e.g. the theme index for theme.current).
    fn fire_subscribers(&mut self, changed: NodeId, epoch: u64) {
        let mut subs = [NodeId::ZERO; MAX_SUBSCRIBE_PAIRS];
        let mut count = 0usize;
        for pair in self.subscribe_pairs.iter().flatten() {
            if pair.0 == changed && count < MAX_SUBSCRIBE_PAIRS {
                subs[count] = pair.1;
                count += 1;
            }
        }
        let signal_val: u8 = self
            .active_use_target(changed)
            .and_then(|tid| self.node_prop_u8(tid))
            .unwrap_or(0);
        for sub in subs[..count].iter().copied() {
            let arg0 = u64::from_le_bytes([
                sub.0[0], sub.0[1], sub.0[2], sub.0[3],
                sub.0[4], sub.0[5], sub.0[6], sub.0[7],
            ]);
            self.emit_control_plane(
                ControlPlaneMessageKind::SubscribeTriggered,
                changed.0,
                arg0,
                epoch,
            );
            if let Ok(sub_vec) = self.node_vector(sub) {
                let _ = self.post_signal(sub_vec, Signal::Control {
                    cmd: DISPLAY_CONTROL_SUBSCRIBE_TRIGGERED,
                    val: signal_val,
                });
            }
        }
    }

    /// Check whether a node identified by `NodeId` is present in the graph.
    /// Used by `RuntimeGraphView` in the supervisor so the rewrite engine
    /// can evaluate `NodePresent` and `EdgePresent` patterns without holding
    /// the runtime lock across the full apply-rules sweep.
    pub fn node_exists_by_id(&self, id: NodeId) -> bool {
        self.node_slot_by_id(id).is_some()
    }

    /// Check whether an edge of the given receptive kind exists between
    /// `from` and `to`.  Used by `RuntimeGraphView` for `EdgePresent` /
    /// `EdgeAbsent` pattern evaluation.
    pub fn edge_exists_by_kind(
        &self,
        from: NodeId,
        to: NodeId,
        kind: gos_cypher_mut::ReceptiveEdgeKind,
    ) -> bool {
        let edge_type = match kind {
            gos_cypher_mut::ReceptiveEdgeKind::Mount => RuntimeEdgeType::Mount,
            gos_cypher_mut::ReceptiveEdgeKind::Use => RuntimeEdgeType::Use,
            gos_cypher_mut::ReceptiveEdgeKind::Depend => RuntimeEdgeType::Depend,
            gos_cypher_mut::ReceptiveEdgeKind::Link => RuntimeEdgeType::Link,
            gos_cypher_mut::ReceptiveEdgeKind::Call => RuntimeEdgeType::Call,
        };
        self.edges.iter().flatten().any(|rec| {
            rec.spec.from_node == from
                && rec.spec.to_node == to
                && rec.spec.edge_type == edge_type
        })
    }

    pub fn discover_plugin(&mut self, manifest: PluginManifest) -> Result<(), RuntimeError> {
        if self.plugin_slot(manifest.plugin_id).is_some() {
            return Ok(());
        }

        let slot = self.plugins.iter_mut().find(|slot| slot.is_none());
        match slot {
            Some(slot) => {
                *slot = Some(PluginRecord {
                    manifest,
                    state: PluginLoadState::Discovered,
                });
                self.emit_control_plane(ControlPlaneMessageKind::PluginDiscovered, manifest.plugin_id.0, manifest.version as u64, 0);
                Ok(())
            }
            None => Err(RuntimeError::PluginTableFull),
        }
    }

    pub fn mark_plugin_loaded(&mut self, plugin_id: PluginId) -> Result<(), RuntimeError> {
        let slot = self.plugin_slot(plugin_id).ok_or(RuntimeError::PluginNotFound)?;
        let mut record = self.plugins[slot].ok_or(RuntimeError::PluginNotFound)?;
        record.state = PluginLoadState::Loaded;
        self.plugins[slot] = Some(record);
        Ok(())
    }

    pub fn mark_plugin_fault(&mut self, plugin_id: PluginId) {
        if let Some(slot) = self.plugin_slot(plugin_id) {
            if let Some(mut record) = self.plugins[slot] {
                record.state = PluginLoadState::Faulted;
                self.plugins[slot] = Some(record);
            }
        }
    }

    pub fn register_node(
        &mut self,
        plugin_id: PluginId,
        vector: VectorAddress,
        spec: NodeSpec,
    ) -> Result<NodeId, RuntimeError> {
        if self.node_slot_by_id(spec.node_id).is_some() {
            return Ok(spec.node_id);
        }

        let runtime_page = self.node_arena.allocate(spec.node_id)?;
        let slot = self.nodes.iter_mut().find(|slot| slot.is_none()).ok_or(RuntimeError::NodeTableFull)?;

        *slot = Some(NodeRecord {
            plugin_id,
            spec,
            vector,
            lifecycle: NodeLifecycle::Allocated,
            runtime_page,
            binding: NodeBinding::Unbound,
            instance_id: NodeInstanceId::ZERO,
            signal_count: 0,
            stream_out_count: 0,
            routes: [ConditionalRoute { key: 0xFF, target: VectorAddress::new(0, 0, 0, 0) }; MAX_CONDITIONAL_ROUTES],
            route_count: 0,
            priority: NODE_PRIORITY_DEFAULT,
            deadline_cycles: 0,
        });

        self.emit_control_plane(ControlPlaneMessageKind::NodeUpsert, spec.node_id.0, vector.as_u64(), runtime_page as u64);
        self.state_delta(spec.node_id, NodeLifecycle::Registered);
        self.state_delta(spec.node_id, NodeLifecycle::Allocated);
        self.graph_epoch = self.graph_epoch.wrapping_add(1);
        self.push_diff(GraphDiffKind::NodeAdded, vector, VectorAddress::new(0,0,0,0), spec.local_node_key.as_bytes());
        self.fire_subscribers(spec.node_id, self.graph_epoch);
        Ok(spec.node_id)
    }

    pub fn register_edge(&mut self, spec: EdgeSpec) -> Result<EdgeId, RuntimeError> {
        if self.edge_slot(spec.edge_id).is_some() {
            return Ok(spec.edge_id);
        }

        self.adjacency_arena.allocate(spec.edge_id)?;
        let slot = self.edges.iter_mut().find(|slot| slot.is_none()).ok_or(RuntimeError::EdgeTableFull)?;
        *slot = Some(EdgeRecord {
            edge_vector: derive_edge_vector(spec.edge_id),
            spec,
        });
        // Maintain stream_out_count so fan-out can short-circuit.
        if spec.edge_type == RuntimeEdgeType::Stream {
            if let Some(from_slot) = self.node_slot_by_id(spec.from_node) {
                if let Some(mut record) = self.nodes[from_slot] {
                    record.stream_out_count = record.stream_out_count.saturating_add(1);
                    self.nodes[from_slot] = Some(record);
                }
            }
        }
        self.emit_control_plane(ControlPlaneMessageKind::EdgeUpsert, spec.edge_id.0, spec.from_node.0[0] as u64, spec.to_node.0[0] as u64);
        self.graph_epoch = self.graph_epoch.wrapping_add(1);
        let from_vec = self.node_slot_by_id(spec.from_node)
            .and_then(|s| self.nodes[s].map(|r| r.vector))
            .unwrap_or(VectorAddress::new(0, 0, 0, 0));
        let to_vec = self.node_slot_by_id(spec.to_node)
            .and_then(|s| self.nodes[s].map(|r| r.vector))
            .unwrap_or(VectorAddress::new(0, 0, 0, 0));
        let edge_label = spec.capability_binding.unwrap_or(spec.capability_namespace.unwrap_or("edge")).as_bytes();
        self.push_diff(GraphDiffKind::EdgeAdded, from_vec, to_vec, edge_label);
        self.fire_subscribers(spec.from_node, self.graph_epoch);
        self.fire_subscribers(spec.to_node, self.graph_epoch);
        Ok(spec.edge_id)
    }

    /// Register a conditional-route table for a node (LangGraph-style edge fan-out).
    ///
    /// When the node's `on_event` returns `ExecStatus::Route`, the runtime
    /// reads `ctx.route_key` and posts the current signal to the matching
    /// `ConditionalRoute::target`.  Calling this more than once overwrites
    /// the previous table.  Routes beyond `MAX_CONDITIONAL_ROUTES` are silently
    /// truncated.
    pub fn register_node_routes(
        &mut self,
        vector: VectorAddress,
        routes: &[ConditionalRoute],
    ) -> Result<(), RuntimeError> {
        let slot = self.node_slot_by_vec(vector).ok_or(RuntimeError::NodeNotFound)?;
        let from_node_id = {
            let record = self.nodes[slot].as_mut().ok_or(RuntimeError::NodeNotFound)?;
            let count = routes.len().min(MAX_CONDITIONAL_ROUTES);
            record.route_count = count as u8;
            for (i, r) in routes.iter().take(count).enumerate() {
                record.routes[i] = *r;
            }
            record.spec.node_id
        };

        // Audit P0 #2 — lift conditional-route static targets to declared
        // Signal edges in the runtime graph.  Before this fix the route
        // table populated by `register_node_routes` was a node-local
        // dispatch hint invisible to the graph; cross-plugin signal flow
        // bypassed the edge table entirely.  Each known target now becomes
        // an idempotent Signal edge stamped with the route key so tooling
        // (Cypher, visualizer) sees the topology.  Targets that aren't yet
        // registered are skipped silently — boot ordering may resolve them
        // later via a subsequent register_node_routes call.
        let count = routes.len().min(MAX_CONDITIONAL_ROUTES);
        for r in routes.iter().take(count) {
            let Some(to_node_id) = self.node_id_for_vec(r.target) else {
                continue;
            };
            if from_node_id == to_node_id {
                continue;
            }
            // Distinguish edges per route key so different keys yield distinct
            // edges (route 0 vs route 1 to the same peer remain separate in
            // the graph).  Gen-1 derive_edge_id label encodes the key byte.
            let label_bytes = [b'r', b'o', b'u', b't', b'e', b'.', b'0' + (r.key / 100) % 10, b'0' + (r.key / 10) % 10, b'0' + r.key % 10];
            // SAFETY: label_bytes is ASCII digits only — valid UTF-8.
            let label = match core::str::from_utf8(&label_bytes) {
                Ok(s) => s,
                Err(_) => "route.???",
            };
            let edge_id = derive_edge_id(from_node_id, to_node_id, label);
            let spec = EdgeSpec {
                edge_id,
                from_node: from_node_id,
                to_node: to_node_id,
                edge_type: RuntimeEdgeType::Signal,
                weight: 1.0,
                acl_mask: u64::MAX,
                route_policy: RoutePolicy::Direct,
                capability_namespace: Some("route"),
                capability_binding: None,
                vector_ref: None,
            };
            let _ = self.register_edge(spec);
        }
        Ok(())
    }

    pub fn unregister_edge(&mut self, edge_id: EdgeId) -> Result<(), RuntimeError> {
        let slot = self.edge_slot(edge_id).ok_or(RuntimeError::EdgeNotFound)?;
        let record = self.edges[slot].ok_or(RuntimeError::EdgeNotFound)?;
        let from_node = record.spec.from_node;
        let to_node = record.spec.to_node;
        let from_vec = self.node_slot_by_id(from_node)
            .and_then(|s| self.nodes[s].map(|r| r.vector))
            .unwrap_or(VectorAddress::new(0, 0, 0, 0));
        let to_vec = self.node_slot_by_id(to_node)
            .and_then(|s| self.nodes[s].map(|r| r.vector))
            .unwrap_or(VectorAddress::new(0, 0, 0, 0));
        let edge_label = record.spec.capability_binding
            .unwrap_or(record.spec.capability_namespace.unwrap_or("edge"));
        // Maintain stream_out_count before clearing the slot.
        if record.spec.edge_type == RuntimeEdgeType::Stream {
            if let Some(from_slot) = self.node_slot_by_id(record.spec.from_node) {
                if let Some(mut from_record) = self.nodes[from_slot] {
                    from_record.stream_out_count = from_record.stream_out_count.saturating_sub(1);
                    self.nodes[from_slot] = Some(from_record);
                }
            }
        }
        self.edges[slot] = None;
        self.adjacency_arena.release(edge_id);
        self.graph_epoch = self.graph_epoch.wrapping_add(1);
        self.push_diff(GraphDiffKind::EdgeRemoved, from_vec, to_vec, edge_label.as_bytes());
        self.fire_subscribers(from_node, self.graph_epoch);
        self.fire_subscribers(to_node, self.graph_epoch);
        Ok(())
    }

    /// Atomically repoint the exclusive `Use` edge out of `from` to
    /// `new_target` (ADR-004 §2.2).  Removes every existing `Use` edge sourced
    /// at `from`, then inserts `from -[Use]-> new_target`, under a **single**
    /// `graph_epoch` bump.  Because the whole remove+insert happens within one
    /// epoch transition, no reader can observe `from` holding zero or two
    /// `Use` edges mid-rebind — which would violate the ADR-001 `Use`
    /// exclusivity invariant (exactly one).  Contrast the multi-step
    /// `unregister_edge`×N + `register_edge` path (3 separate epoch bumps,
    /// with windows of zero `Use` edges) that `k-shell::sync_theme_use_edges`
    /// uses today.  `register_edge`/`unregister_edge` keep their single-bump
    /// semantics unchanged; this is an additional atomic entry, not a rewrite.
    ///
    /// If `from -[Use]-> new_target` already exists (the exclusivity
    /// invariant guarantees it is the *only* `Use` edge from `from`), this is
    /// a true no-op: no removal, no reinsertion, no `graph_epoch` bump, no
    /// `EdgeUpsert`. Idempotent callers (e.g. a Cypher `MERGE` that lowers to
    /// [`RuntimeDispatcher::add_edge`] for a `Use` edge that already points at
    /// `new_target`) must not appear to mutate the graph when nothing changed.
    pub fn rebind_exclusive_use(
        &mut self,
        from: NodeId,
        new_target: NodeId,
    ) -> Result<EdgeId, RuntimeError> {
        self.rebind_exclusive_use_keyed(from, new_target, "use")
    }

    /// Same atomic contract as [`rebind_exclusive_use`], but deriving the new
    /// edge's id from `key` instead of the hardcoded `"use"` — lets callers on
    /// a different edge-key convention (e.g. `RuntimeDispatcher`'s
    /// `MUTATION_USE_EDGE_KEY`) share the same single-epoch atomicity rather
    /// than reimplementing the remove+insert dance with two separate bumps.
    fn rebind_exclusive_use_keyed(
        &mut self,
        from: NodeId,
        new_target: NodeId,
        key: &str,
    ) -> Result<EdgeId, RuntimeError> {
        let edge_id = derive_edge_id(from, new_target, key);
        if self.edge_slot(edge_id).is_some() {
            return Ok(edge_id);
        }

        // Pass 1: drop every existing Use edge sourced at `from` (no bump yet).
        // The match scope ends before the mutation so the edges/adjacency
        // borrows stay disjoint.
        let mut i = 0;
        while i < self.edges.len() {
            let drop_it = match &self.edges[i] {
                Some(rec) => {
                    rec.spec.edge_type == RuntimeEdgeType::Use && rec.spec.from_node == from
                }
                None => false,
            };
            if drop_it {
                let edge_id = self.edges[i].as_ref().unwrap().spec.edge_id;
                self.edges[i] = None;
                self.adjacency_arena.release(edge_id);
            }
            i += 1;
        }

        // Pass 2: insert the new exclusive Use edge. `edge_id` is guaranteed
        // absent here (Pass 1 only removes slots, and the function already
        // returned early above if `edge_id` was present).
        self.adjacency_arena.allocate(edge_id)?;
        let slot = self
            .edges
            .iter_mut()
            .find(|slot| slot.is_none())
            .ok_or(RuntimeError::EdgeTableFull)?;
        *slot = Some(EdgeRecord {
            edge_vector: derive_edge_vector(edge_id),
            spec: EdgeSpec {
                edge_id,
                from_node: from,
                to_node: new_target,
                edge_type: RuntimeEdgeType::Use,
                weight: 1.0,
                acl_mask: u64::MAX,
                route_policy: RoutePolicy::Direct,
                capability_namespace: None,
                capability_binding: None,
                vector_ref: None,
            },
        });
        self.emit_control_plane(
            ControlPlaneMessageKind::EdgeUpsert,
            edge_id.0,
            from.0[0] as u64,
            new_target.0[0] as u64,
        );

        // One epoch bump for the whole logical mutation (ADR-004 §2.2).
        self.graph_epoch = self.graph_epoch.wrapping_add(1);
        Ok(edge_id)
    }

    pub fn bind_legacy_cell(
        &mut self,
        vector: VectorAddress,
        cell_ptr: LegacyCellPtr,
    ) -> Result<(), RuntimeError> {
        let slot = self.node_slot_by_vec(vector).ok_or(RuntimeError::NodeNotFound)?;
        let mut record = self.nodes[slot].ok_or(RuntimeError::NodeNotFound)?;
        record.binding = NodeBinding::Legacy(cell_ptr);
        self.nodes[slot] = Some(record);
        Ok(())
    }

    pub fn bind_native_executor(
        &mut self,
        vector: VectorAddress,
        vtable: NodeExecutorVTable,
    ) -> Result<(), RuntimeError> {
        let slot = self.node_slot_by_vec(vector).ok_or(RuntimeError::NodeNotFound)?;
        let mut record = self.nodes[slot].ok_or(RuntimeError::NodeNotFound)?;
        record.binding = NodeBinding::Native(NativeExecutorBinding {
            vtable,
            initialized: false,
        });
        self.nodes[slot] = Some(record);
        Ok(())
    }

    pub fn describe_legacy_node(&self, vector: VectorAddress) -> Result<CellDeclaration, RuntimeError> {
        let slot = self.node_slot_by_vec(vector).ok_or(RuntimeError::NodeNotFound)?;
        let record = self.nodes[slot].ok_or(RuntimeError::NodeNotFound)?;
        let NodeBinding::Legacy(ptr) = record.binding else {
            return Err(RuntimeError::LegacyCellMissing);
        };
        let mutex = unsafe { legacy_cell_mutex(ptr) };
        let guard = mutex.lock();
        Ok(guard.declare())
    }

    pub fn node_id_for_vec(&self, vector: VectorAddress) -> Option<NodeId> {
        self.node_slot_by_vec(vector)
            .and_then(|slot| self.nodes[slot].map(|record| record.spec.node_id))
    }

    pub fn edge_vector_for_id(&self, edge_id: EdgeId) -> Option<EdgeVector> {
        self.edge_slot(edge_id)
            .and_then(|slot| self.edges[slot].map(|record| record.edge_vector))
    }

    pub fn edge_id_for_vector(&self, edge_vector: EdgeVector) -> Option<EdgeId> {
        self.edge_slot_by_vector(edge_vector)
            .and_then(|slot| self.edges[slot].map(|record| record.spec.edge_id))
    }

    pub fn node_summary(&self, vector: VectorAddress) -> Option<GraphNodeSummary> {
        let slot = self.node_slot_by_vec(vector)?;
        self.node_summary_from_slot(slot)
    }

    /// J.6 — look up a node by NodeId.  Symmetric with `node_summary`
    /// (which keys on VectorAddress).  Used by the supervisor's ACL
    /// gate which sees mutations by node_id (Cypher's natural form).
    pub fn node_summary_by_id(&self, node_id: NodeId) -> Option<GraphNodeSummary> {
        let slot = self.node_slot_by_id(node_id)?;
        self.node_summary_from_slot(slot)
    }

    /// Query a node's telemetry via its executor vtable callback.
    pub fn node_telemetry(&self, vector: VectorAddress) -> Option<NodeTelemetry> {
        let slot = self.node_slot_by_vec(vector)?;
        let record = self.nodes[slot]?;
        if let NodeBinding::Native(binding) = record.binding {
            if let Some(telemetry_fn) = binding.vtable.on_telemetry {
                return Some(unsafe { telemetry_fn() });
            }
        }
        None
    }

    pub fn edge_summary(&self, edge_vector: EdgeVector) -> Option<GraphEdgeSummary> {
        let slot = self.edge_slot_by_vector(edge_vector)?;
        self.edge_summary_from_slot(slot, GraphEdgeDirection::Outbound)
    }

    /// Rebuild the cached node enumeration order if the graph mutated
    /// since it was last built.  Sorting once per snapshot — rather than
    /// on every page request — turns a full paginated walk from
    /// O((V/N)·V²) into one O(V²) build plus O(V) of slicing: every page
    /// after the first is a plain array read.
    fn refresh_node_order(&mut self) {
        if self.node_order_epoch == self.graph_epoch {
            return;
        }
        let mut slots = [0u16; MAX_NODES];
        let mut keys = [0u64; MAX_NODES];
        let mut total = 0usize;
        for (idx, slot) in self.nodes.iter().enumerate() {
            if let Some(record) = slot {
                slots[total] = idx as u16;
                keys[total] = record.vector.as_u64();
                total += 1;
            }
        }
        // Insertion sort on cached keys (loop-invariant key reads).
        let mut i = 1usize;
        while i < total {
            let cur_slot = slots[i];
            let cur_key = keys[i];
            let mut j = i;
            while j > 0 && keys[j - 1] > cur_key {
                slots[j] = slots[j - 1];
                keys[j] = keys[j - 1];
                j -= 1;
            }
            slots[j] = cur_slot;
            keys[j] = cur_key;
            i += 1;
        }
        self.node_order[..total].copy_from_slice(&slots[..total]);
        self.node_order_len = total;
        self.node_order_epoch = self.graph_epoch;
    }

    /// Rebuild the cached edge enumeration order if the graph mutated
    /// since it was last built.  Besides sorting once per snapshot, each
    /// entry caches its endpoints' node slots so `edge_page` skips the two
    /// O(nodes) id lookups `edge_summary_from_slot` would do per edge —
    /// collapsing a full paged edge walk from O((E/N)·E·V) to one
    /// O(E·V) build plus O(E) slicing.
    fn refresh_edge_order(&mut self) {
        if self.edge_order_epoch == self.graph_epoch {
            return;
        }
        let mut entries = [EdgeOrderEntry {
            slot: 0,
            from_slot: u16::MAX,
            to_slot: u16::MAX,
        }; MAX_EDGES];
        let mut keys = [0u64; MAX_EDGES];
        let mut total = 0usize;
        for (idx, edge) in self.edges.iter().enumerate() {
            if let Some(record) = edge {
                let from_slot = self
                    .node_slot_by_id(record.spec.from_node)
                    .map(|s| s as u16)
                    .unwrap_or(u16::MAX);
                let to_slot = self
                    .node_slot_by_id(record.spec.to_node)
                    .map(|s| s as u16)
                    .unwrap_or(u16::MAX);
                entries[total] = EdgeOrderEntry {
                    slot: idx as u16,
                    from_slot,
                    to_slot,
                };
                keys[total] = record.edge_vector.as_u64();
                total += 1;
            }
        }
        // Insertion sort on cached keys (loop-invariant key reads).
        let mut i = 1usize;
        while i < total {
            let cur = entries[i];
            let cur_key = keys[i];
            let mut j = i;
            while j > 0 && keys[j - 1] > cur_key {
                entries[j] = entries[j - 1];
                keys[j] = keys[j - 1];
                j -= 1;
            }
            entries[j] = cur;
            keys[j] = cur_key;
            i += 1;
        }
        self.edge_order[..total].copy_from_slice(&entries[..total]);
        self.edge_order_len = total;
        self.edge_order_epoch = self.graph_epoch;
    }

    pub fn node_page<const N: usize>(
        &mut self,
        offset: usize,
        out: &mut [GraphNodeSummary; N],
    ) -> (usize, usize) {
        self.refresh_node_order();
        let total = self.node_order_len;
        let mut returned = 0usize;
        let mut cursor = offset.min(total);
        while cursor < total && returned < N {
            let slot = self.node_order[cursor] as usize;
            if let Some(summary) = self.node_summary_from_slot(slot) {
                out[returned] = summary;
                returned += 1;
            }
            cursor += 1;
        }
        (total, returned)
    }

    pub fn edge_page_for_node<const N: usize>(
        &self,
        node_vec: VectorAddress,
        offset: usize,
        out: &mut [GraphEdgeSummary; N],
    ) -> Result<(usize, usize), RuntimeError> {
        let node_id = self.node_id_for_vec(node_vec).ok_or(RuntimeError::NodeNotFound)?;
        let mut slots = [(usize::MAX, GraphEdgeDirection::Outbound); MAX_EDGES];
        let mut keys = [0u64; MAX_EDGES];
        let mut total = 0usize;
        for (idx, edge) in self.edges.iter().enumerate() {
            let Some(edge) = edge else {
                continue;
            };
            if edge.spec.from_node == node_id {
                slots[total] = (idx, GraphEdgeDirection::Outbound);
                keys[total] = edge.edge_vector.as_u64();
                total += 1;
            } else if edge.spec.to_node == node_id {
                slots[total] = (idx, GraphEdgeDirection::Inbound);
                keys[total] = edge.edge_vector.as_u64();
                total += 1;
            }
        }

        // Insertion sort on cached keys (see node_page): avoids the
        // O(n^2) recomputation of edge_vector.as_u64() inside the
        // comparison.
        let mut i = 1usize;
        while i < total {
            let cur_slot = slots[i];
            let cur_key = keys[i];
            let mut j = i;
            while j > 0 && keys[j - 1] > cur_key {
                slots[j] = slots[j - 1];
                keys[j] = keys[j - 1];
                j -= 1;
            }
            slots[j] = cur_slot;
            keys[j] = cur_key;
            i += 1;
        }

        let mut returned = 0usize;
        let mut cursor = offset.min(total);
        while cursor < total && returned < N {
            let (slot, direction) = slots[cursor];
            if let Some(summary) = self.edge_summary_from_slot(slot, direction) {
                out[returned] = summary;
                returned += 1;
            }
            cursor += 1;
        }
        Ok((total, returned))
    }

    pub fn edge_page<const N: usize>(
        &mut self,
        offset: usize,
        out: &mut [GraphEdgeSummary; N],
    ) -> (usize, usize) {
        self.refresh_edge_order();
        let total = self.edge_order_len;
        let mut returned = 0usize;
        let mut cursor = offset.min(total);
        while cursor < total && returned < N {
            let entry = self.edge_order[cursor];
            if let Some(summary) = self.edge_summary_resolved(
                entry.slot as usize,
                entry.from_slot as usize,
                entry.to_slot as usize,
                GraphEdgeDirection::Outbound,
            ) {
                out[returned] = summary;
                returned += 1;
            }
            cursor += 1;
        }
        (total, returned)
    }

    pub fn resolve_capability(
        &self,
        namespace: &[u8],
        capability: &[u8],
    ) -> Option<VectorAddress> {
        // Read-only variant retained for callers that don't want the
        // graph-edge side effect (test fixtures, snapshot replay).
        // The kernel ABI path goes through `resolve_capability_with_edge`
        // so cross-plugin imports light up in the runtime graph.
        self.nodes.iter().flatten().find_map(|record| {
            let exported = record.spec.exports.iter().any(|export| {
                export.namespace.as_bytes() == namespace && export.name.as_bytes() == capability
            });
            exported.then_some(record.vector)
        })
    }

    /// Phase H.1.x.5 — graph-attributed capability resolution.
    ///
    /// Same as `resolve_capability` for the lookup, but additionally
    /// registers a `RuntimeEdgeType::Use` edge from the caller node
    /// to the provider node with the matching capability strings
    /// stamped on the edge.  Idempotent: subsequent calls with the
    /// same `(caller, provider)` pair reuse the same EdgeId, so a
    /// node that resolves the same capability every dispatch only
    /// creates the edge once.
    ///
    /// Caller identity normally comes from `CURRENT_DISPATCH` (the
    /// vector of the node the runtime is currently invoking — set
    /// in the dispatch path); the free-function wrapper handles that
    /// automatically.  `caller_vec = None` skips edge creation,
    /// matching the read-only `resolve_capability` semantics.
    pub fn resolve_capability_with_edge(
        &mut self,
        namespace: &[u8],
        capability: &[u8],
        caller_vec: Option<VectorAddress>,
    ) -> Option<VectorAddress> {
        // Find the providing node + grab its `&'static str` export
        // strings (so the edge's `capability_namespace` /
        // `capability_binding` fields stay statically-typed without
        // an arena).
        let mut found: Option<(VectorAddress, &'static str, &'static str)> = None;
        for record_opt in self.nodes.iter() {
            if let Some(record) = record_opt {
                for export in record.spec.exports.iter() {
                    if export.namespace.as_bytes() == namespace
                        && export.name.as_bytes() == capability
                    {
                        found = Some((record.vector, export.namespace, export.name));
                        break;
                    }
                }
                if found.is_some() {
                    break;
                }
            }
        }
        let (provider_vec, ns_str, cap_str) = match found {
            Some(t) => t,
            None => return None,
        };
        if let Some(caller_v) = caller_vec {
            if caller_v != provider_vec {
                let from_node = self.node_id_for_vec(caller_v);
                let to_node = self.node_id_for_vec(provider_vec);
                if let (Some(from_id), Some(to_id)) = (from_node, to_node) {
                    // Gen-1: one Use edge per (caller, provider) pair.
                    // Multiple distinct capabilities between the same
                    // pair currently share the edge and the
                    // first-recorded binding is preserved.  Tracked
                    // for a follow-up that derives edge_id from
                    // `(from, to, ns/cap)` instead.
                    let edge_id = derive_edge_id(from_id, to_id, "cap.use");
                    let spec = EdgeSpec {
                        edge_id,
                        from_node: from_id,
                        to_node: to_id,
                        edge_type: RuntimeEdgeType::Use,
                        weight: 1.0,
                        acl_mask: u64::MAX,
                        route_policy: RoutePolicy::Direct,
                        capability_namespace: Some(ns_str),
                        capability_binding: Some(cap_str),
                        vector_ref: None,
                    };
                    let _ = self.register_edge(spec);
                }
            }
        }
        Some(provider_vec)
    }

    pub fn enqueue_ready(&mut self, node_id: NodeId) -> Result<(), RuntimeError> {
        self.ready_queue.push(node_id)
    }

    pub fn post_signal(&mut self, target: VectorAddress, signal: Signal) -> Result<(), RuntimeError> {
        let rs = RuntimeSignal { target, signal };
        // Control-plane lifecycle signals get their own high-priority queue so
        // they are never starved behind a flood of Data signals.  If that queue
        // is full we fall back to the normal queue rather than dropping.
        match signal {
            Signal::Control { .. } | Signal::Spawn { .. } | Signal::Terminate | Signal::Posix { .. } => {
                if self.control_signal_queue.push_signal(rs).is_err() {
                    self.signal_queue.push_signal(rs)
                } else {
                    Ok(())
                }
            }
            _ => self.signal_queue.push_signal(rs),
        }
    }

    /// POSIX signal number -> bit index (0-63), matching glibc's
    /// `sigset_t` convention (bit `n` = signal `n+1`). `0` and numbers
    /// above 64 aren't valid signal numbers in this system.
    fn sig_bit(number: u8) -> Result<u32, RuntimeError> {
        if number == 0 || number > 64 {
            return Err(RuntimeError::Fault("invalid signal number"));
        }
        Ok((number - 1) as u32)
    }

    /// ADR-019 §四 — register `number`'s disposition for `node_id`
    /// (`sigaction`). Rejects SIGKILL/SIGSTOP, matching real POSIX
    /// (`sigaction(SIGKILL, ...)` always fails with EINVAL).
    pub fn sigaction_set(
        &mut self,
        node_id: NodeId,
        number: u8,
        disposition: SigDisposition,
    ) -> Result<(), RuntimeError> {
        if signal_is_unmaskable(number) {
            return Err(RuntimeError::Fault("signal is unmaskable"));
        }
        let slot = self.node_slot_by_id(node_id).ok_or(RuntimeError::NodeNotFound)?;
        let bit = Self::sig_bit(number)?;
        let shift = bit * 2;
        self.sig_disposition[slot] &= !(0b11u128 << shift);
        self.sig_disposition[slot] |= (disposition as u128) << shift;
        Ok(())
    }

    /// Current disposition of `number` for `node_id` -- `Default` for any
    /// signal never explicitly registered via `sigaction_set`.
    pub fn sigaction_get(&self, node_id: NodeId, number: u8) -> Result<SigDisposition, RuntimeError> {
        let slot = self.node_slot_by_id(node_id).ok_or(RuntimeError::NodeNotFound)?;
        let bit = Self::sig_bit(number)?;
        match (self.sig_disposition[slot] >> (bit * 2)) & 0b11 {
            1 => Ok(SigDisposition::Ignore),
            2 => Ok(SigDisposition::Catch),
            _ => Ok(SigDisposition::Default),
        }
    }

    /// ADR-019 §四 — mirrors POSIX `sigprocmask(2)`: apply `how` to
    /// `node_id`'s blocked-signal mask and return the *previous* mask.
    /// SIGKILL/SIGSTOP's bits are silently forced clear regardless of
    /// `set`/`how`, matching real POSIX behavior (masking them is a
    /// no-op, not an error, when done via a bulk `set` rather than a
    /// direct `sigaction_set` call). Any signal that was blocked and
    /// pending, and is unblocked by this call, is delivered immediately
    /// -- POSIX requires blocked-then-unblocked signals to actually
    /// arrive, not stay silently dropped.
    pub fn sigprocmask(
        &mut self,
        node_id: NodeId,
        how: SigProcMaskHow,
        set: u64,
    ) -> Result<u64, RuntimeError> {
        let slot = self.node_slot_by_id(node_id).ok_or(RuntimeError::NodeNotFound)?;
        let old = self.sig_mask[slot];
        let mut new_mask = match how {
            SigProcMaskHow::Block => old | set,
            SigProcMaskHow::Unblock => old & !set,
            SigProcMaskHow::SetMask => set,
        };
        let unmaskable_bits = (1u64 << (SIGKILL - 1)) | (1u64 << (SIGSTOP - 1));
        new_mask &= !unmaskable_bits;
        self.sig_mask[slot] = new_mask;

        let newly_unblocked = old & !new_mask;
        let to_flush = self.sig_pending[slot] & newly_unblocked;
        self.sig_pending[slot] &= !to_flush;
        let target = self.nodes[slot]
            .expect("node_slot_by_id only returns occupied slots")
            .vector;
        let mut remaining = to_flush;
        while remaining != 0 {
            let bit = remaining.trailing_zeros();
            remaining &= remaining - 1;
            let _ = self.post_signal(target, Signal::Posix { number: (bit + 1) as u8 });
        }
        Ok(old)
    }

    /// ADR-019 §四 — deliver POSIX signal `number` to `target`, gated by
    /// its `sigaction`/`sigprocmask` state. `Ignore` drops it silently;
    /// a blocked signal is recorded as pending (delivered later when
    /// unblocked via `sigprocmask`) instead of dropped or delivered
    /// immediately. SIGKILL/SIGSTOP bypass both gates -- they can
    /// neither be blocked nor ignored.
    pub fn post_posix_signal(&mut self, target: VectorAddress, number: u8) -> Result<(), RuntimeError> {
        if signal_is_unmaskable(number) {
            return self.post_signal(target, Signal::Posix { number });
        }
        let slot = self.node_slot_by_vec(target).ok_or(RuntimeError::NodeNotFound)?;
        let bit = Self::sig_bit(number)?;
        if (self.sig_disposition[slot] >> (bit * 2)) & 0b11 == SigDisposition::Ignore as u128 {
            return Ok(());
        }
        if self.sig_mask[slot] & (1u64 << bit) != 0 {
            self.sig_pending[slot] |= 1u64 << bit;
            return Ok(());
        }
        self.post_signal(target, Signal::Posix { number })
    }

    fn prepare_activation(&mut self, vector: VectorAddress) -> Result<PreparedDispatch, RuntimeError> {
        let slot = self.node_slot_by_vec(vector).ok_or(RuntimeError::NodeNotFound)?;
        let mut record = self.nodes[slot].ok_or(RuntimeError::NodeNotFound)?;
        record.lifecycle = NodeLifecycle::Running;
        self.nodes[slot] = Some(record);
        self.state_delta(record.spec.node_id, NodeLifecycle::Running);
        Ok(PreparedDispatch {
            slot,
            node_id: record.spec.node_id,
            vector: record.vector,
            runtime_page: record.runtime_page,
            binding: record.binding,
            instance_id: record.instance_id,
        })
    }

    fn prepare_signal_dispatch(
        &mut self,
        vector: VectorAddress,
        signal: Signal,
    ) -> Result<PreparedDispatch, RuntimeError> {
        let slot = self.node_slot_by_vec(vector).ok_or(RuntimeError::NodeNotFound)?;
        let mut record = self.nodes[slot].ok_or(RuntimeError::NodeNotFound)?;
        record.lifecycle = NodeLifecycle::Running;
        // Record trace entry before incrementing so serial == index of this dispatch.
        let (kind, from, cmd) = signal_trace_fields(signal);
        let trace = NodeTraceEntry { from, serial: record.signal_count, kind, cmd };
        let head = self.node_trace_head[slot] as usize;
        self.node_trace[slot][head] = trace;
        self.node_trace_head[slot] = ((head + 1) % MAX_NODE_TRACE) as u8;
        self.node_trace_count[slot] = self.node_trace_count[slot].saturating_add(1);
        record.signal_count = record.signal_count.saturating_add(1);
        self.nodes[slot] = Some(record);
        self.state_delta(record.spec.node_id, NodeLifecycle::Running);
        Ok(PreparedDispatch {
            slot,
            node_id: record.spec.node_id,
            vector: record.vector,
            runtime_page: record.runtime_page,
            binding: record.binding,
            instance_id: record.instance_id,
        })
    }

    /// Return the signal trace ring for `vector` — most recent dispatch first.
    /// Returns `(total_traced, entries_written)`.  `total_traced` resets to zero after
    /// `clear_node_trace_inner()` and is independent of the cumulative `signal_count` used by proc.
    pub fn node_trace_page(
        &self,
        vector: VectorAddress,
        out: &mut [NodeTraceEntry; MAX_NODE_TRACE],
    ) -> Result<(u32, usize), RuntimeError> {
        let slot = self.node_slot_by_vec(vector).ok_or(RuntimeError::NodeNotFound)?;
        let _record = self.nodes[slot].ok_or(RuntimeError::NodeNotFound)?;
        let total = self.node_trace_count[slot];
        let ring_fill = (total as usize).min(MAX_NODE_TRACE);
        let head = self.node_trace_head[slot] as usize;
        let mut returned = 0usize;
        let mut idx = 0usize;
        while idx < ring_fill {
            let ring_pos = (head + MAX_NODE_TRACE - 1 - idx) % MAX_NODE_TRACE;
            out[returned] = self.node_trace[slot][ring_pos];
            returned += 1;
            idx += 1;
        }
        Ok((total, returned))
    }

    /// Return the lifecycle event log for `vector` — most recent transition first.
    /// Returns `(total_events, entries_written)`.
    pub fn node_log_page(
        &self,
        vector: VectorAddress,
        out: &mut [NodeLogEntry; MAX_NODE_LOG],
    ) -> Result<(usize, usize), RuntimeError> {
        let slot = self.node_slot_by_vec(vector).ok_or(RuntimeError::NodeNotFound)?;
        let total = self.node_log_total[slot] as usize;
        let ring_fill = total.min(MAX_NODE_LOG);
        let head = self.node_log_head[slot] as usize;
        let mut returned = 0usize;
        for idx in 0..ring_fill {
            let ring_pos = (head + MAX_NODE_LOG - 1 - idx) % MAX_NODE_LOG;
            out[returned] = self.node_log[slot][ring_pos];
            returned += 1;
        }
        Ok((total, returned))
    }

    /// V2.26: Clear the per-node lifecycle log ring for `vector`.
    /// Resets the ring, head pointer, and total counter to zero.
    /// Returns `Err(RuntimeError::NodeNotFound)` if the node is not registered.
    pub fn clear_node_log_inner(&mut self, vector: VectorAddress) -> Result<(), RuntimeError> {
        let slot = self.node_slot_by_vec(vector).ok_or(RuntimeError::NodeNotFound)?;
        self.node_log[slot] = [NodeLogEntry::EMPTY; MAX_NODE_LOG];
        self.node_log_head[slot] = 0;
        self.node_log_total[slot] = 0;
        Ok(())
    }

    /// V2.27: Clear the per-node signal trace ring for `vector`.
    /// Resets the ring, head pointer, and trace counter to zero.
    /// `signal_count` (used by proc) is preserved — only the buffered trace history is discarded.
    /// Returns `Err(RuntimeError::NodeNotFound)` if the node is not registered.
    pub fn clear_node_trace_inner(&mut self, vector: VectorAddress) -> Result<(), RuntimeError> {
        let slot = self.node_slot_by_vec(vector).ok_or(RuntimeError::NodeNotFound)?;
        self.node_trace[slot] = [NodeTraceEntry::EMPTY; MAX_NODE_TRACE];
        self.node_trace_head[slot] = 0;
        self.node_trace_count[slot] = 0;
        Ok(())
    }

    /// V2.28: Reset the cumulative signal_count for `vector` to zero.
    /// Analogous to `perf stat reset` — zeroes the counter shown by `proc` and `stat`
    /// without touching the trace ring or lifecycle log.
    /// Returns `Err(RuntimeError::NodeNotFound)` if the node is not registered.
    pub fn reset_node_stat_inner(&mut self, vector: VectorAddress) -> Result<(), RuntimeError> {
        let slot = self.node_slot_by_vec(vector).ok_or(RuntimeError::NodeNotFound)?;
        let record = self.nodes[slot].as_mut().ok_or(RuntimeError::NodeNotFound)?;
        record.signal_count = 0;
        Ok(())
    }

    /// V2.51: Snapshot the current node state into the structural diff ring as a
    /// `GraphDiffKind::NodeCheckpoint` entry.  Analogous to `perf record -e cycles`
    /// mark — captures the node's vector, key, signal_count, lifecycle, and
    /// edge_out_count into the diff ring without modifying graph structure.
    /// Returns a `NodeProcSummary` of the captured state, or `NodeNotFound`.
    pub fn node_checkpoint_inner(&mut self, vector: VectorAddress) -> Result<NodeProcSummary, RuntimeError> {
        let summary = self.proc_stat_for_vector(vector).ok_or(RuntimeError::NodeNotFound)?;
        self.push_diff(GraphDiffKind::NodeCheckpoint, vector, VectorAddress::new(0, 0, 0, 0), summary.local_node_key.as_bytes());
        Ok(summary)
    }

    /// V2.31: BFS shortest-path search from `from` to `to` across registered edges.
    ///
    /// Returns `(path, length)` where `path[0..length]` is the ordered sequence of
    /// VectorAddresses from `from` to `to` (inclusive at both ends).  `length == 0`
    /// means no path exists (nodes unreachable or not found).  `length == 1` means
    /// `from == to` (trivial self-path).
    ///
    /// Uses iterative BFS over the flat edge table.  Fixed-size stack arrays only —
    /// no heap allocation, safe in `no_std` interrupt context.
    pub fn find_graph_path_inner<const N: usize>(
        &self,
        from: VectorAddress,
        to: VectorAddress,
    ) -> ([VectorAddress; N], usize) {
        const SENTINEL: usize = MAX_NODES; // "no predecessor"
        let mut out = [VectorAddress::new(0, 0, 0, 0); N];

        let from_slot = match self.node_slot_by_vec(from) {
            Some(s) => s,
            None => return (out, 0),
        };
        let to_slot = match self.node_slot_by_vec(to) {
            Some(s) => s,
            None => return (out, 0),
        };

        // Trivial self-path.
        if from_slot == to_slot {
            out[0] = from;
            return (out, 1);
        }

        let mut visited  = [false;    MAX_NODES];
        let mut prev     = [SENTINEL; MAX_NODES];
        // Ring queue of node slots.
        let mut q        = [0usize;   MAX_NODES];
        let mut q_head   = 0usize;
        let mut q_tail   = 0usize;

        visited[from_slot] = true;
        q[q_tail] = from_slot;
        q_tail = (q_tail + 1) % MAX_NODES;

        let mut found = false;

        'bfs: while q_head != q_tail {
            let cur_slot = q[q_head];
            q_head = (q_head + 1) % MAX_NODES;

            let cur_node_id = match self.nodes[cur_slot] {
                Some(r) => r.spec.node_id,
                None => continue,
            };

            // Enumerate all edges whose from_node == cur_node_id.
            for edge_opt in &self.edges {
                let edge = match edge_opt {
                    Some(e) => e,
                    None => continue,
                };
                if edge.spec.from_node != cur_node_id {
                    continue;
                }
                let next_slot = match self.node_slot_by_id(edge.spec.to_node) {
                    Some(s) => s,
                    None => continue,
                };
                if visited[next_slot] {
                    continue;
                }
                visited[next_slot] = true;
                prev[next_slot] = cur_slot;
                if next_slot == to_slot {
                    found = true;
                    break 'bfs;
                }
                let next_tail = (q_tail + 1) % MAX_NODES;
                // If queue is full, stop exploring this branch (shouldn't happen with MAX_NODES).
                if next_tail != q_head {
                    q[q_tail] = next_slot;
                    q_tail = next_tail;
                }
            }
        }

        if !found {
            return (out, 0);
        }

        // Reconstruct path from to_slot back to from_slot via prev[].
        let mut path_slots = [0usize; MAX_NODES];
        let mut path_len   = 0usize;
        let mut cur = to_slot;
        while cur != SENTINEL && path_len < MAX_NODES {
            path_slots[path_len] = cur;
            path_len += 1;
            if cur == from_slot {
                break;
            }
            cur = prev[cur];
        }

        // path_slots[0..path_len] is currently [to .. from]; reverse it.
        let mut lo = 0usize;
        let mut hi = path_len.saturating_sub(1);
        while lo < hi {
            path_slots.swap(lo, hi);
            lo += 1;
            hi -= 1;
        }

        // Copy into output, capped at N.
        let copy_len = path_len.min(N);
        for i in 0..copy_len {
            let slot = path_slots[i];
            out[i] = self.nodes[slot].map(|r| r.vector).unwrap_or(VectorAddress::new(0,0,0,0));
        }
        (out, copy_len)
    }

    /// V2.32: Directed cycle detection via iterative DFS with 3-color marking.
    ///
    /// Returns `(path, length)` where `path[0..length]` is the detected cycle:
    /// `path[0] == path[length-1]` is the node where the back-edge closes the
    /// cycle.  `length == 0` means no cycle exists (the graph is a DAG).
    ///
    /// Color semantics:
    ///   0 = WHITE (unvisited)
    ///   1 = GRAY  (on the current DFS path — ancestor)
    ///   2 = BLACK (fully explored — no further cycles through here)
    ///
    /// A back edge (edge from a GRAY node to another GRAY node) signals a cycle.
    /// The algorithm is O(V+E), no_std safe, and uses only stack arrays.
    pub fn find_graph_cycle_inner<const N: usize>(&self) -> ([VectorAddress; N], usize) {
        const WHITE: u8 = 0;
        const GRAY:  u8 = 1;
        const BLACK: u8 = 2;

        let mut out   = [VectorAddress::new(0, 0, 0, 0); N];
        let mut color = [WHITE; MAX_NODES];

        // DFS stack: (node_slot, resume_edge_array_index)
        let mut stack: [(usize, usize); MAX_NODES] = [(0, 0); MAX_NODES];

        for start_slot in 0..MAX_NODES {
            if self.nodes[start_slot].is_none() { continue; }
            if color[start_slot] != WHITE { continue; }

            color[start_slot] = GRAY;
            stack[0] = (start_slot, 0);
            let mut stack_top = 1usize;

            while stack_top > 0 {
                let frame_idx = stack_top - 1;
                let (cur_slot, scan_start) = stack[frame_idx];

                let cur_node_id = match self.nodes[cur_slot] {
                    Some(r) => r.spec.node_id,
                    None => { color[cur_slot] = BLACK; stack_top -= 1; continue; }
                };

                let mut pushed_child = false;

                let mut ei = scan_start;
                while ei < MAX_EDGES {
                    let edge = match self.edges[ei] {
                        Some(e) => e,
                        None => { ei += 1; continue; }
                    };
                    if edge.spec.from_node != cur_node_id {
                        ei += 1;
                        continue;
                    }

                    // Save resume position past this edge before acting on it.
                    stack[frame_idx].1 = ei + 1;

                    let nbr_slot = match self.node_slot_by_id(edge.spec.to_node) {
                        Some(s) => s,
                        None => { ei += 1; continue; }
                    };

                    if color[nbr_slot] == GRAY {
                        // Back edge → cycle detected.
                        // Locate where nbr_slot appears on the current path.
                        let mut cycle_start = frame_idx; // fallback to end
                        for j in 0..stack_top {
                            if stack[j].0 == nbr_slot {
                                cycle_start = j;
                                break;
                            }
                        }
                        // Cycle path: stack[cycle_start..=frame_idx] then close back to nbr_slot.
                        let cycle_len = (frame_idx - cycle_start + 1) + 1;
                        let copy_len  = cycle_len.min(N);
                        for k in 0..copy_len.saturating_sub(1) {
                            let s = stack[cycle_start + k].0;
                            out[k] = self.nodes[s].map(|r| r.vector)
                                .unwrap_or(VectorAddress::new(0, 0, 0, 0));
                        }
                        if copy_len > 0 {
                            out[copy_len - 1] = self.nodes[nbr_slot]
                                .map(|r| r.vector)
                                .unwrap_or(VectorAddress::new(0, 0, 0, 0));
                        }
                        return (out, copy_len);

                    } else if color[nbr_slot] == WHITE {
                        // Tree edge → descend into neighbor.
                        color[nbr_slot] = GRAY;
                        stack[stack_top] = (nbr_slot, 0);
                        stack_top += 1;
                        pushed_child = true;
                        break;
                    }
                    // BLACK → already fully explored, no cycle this way.
                    ei += 1;
                }

                if !pushed_child {
                    color[cur_slot] = BLACK;
                    stack_top -= 1;
                }
            }
        }

        (out, 0) // graph is a DAG
    }

    pub fn is_cyclic_inner(&self) -> bool {
        let (_, len) = self.find_graph_cycle_inner::<2>();
        len > 0
    }

    pub fn bind_instance(
        &mut self,
        vector: VectorAddress,
        instance_id: NodeInstanceId,
    ) -> Result<(), RuntimeError> {
        let slot = self.node_slot_by_vec(vector).ok_or(RuntimeError::NodeNotFound)?;
        let mut record = self.nodes[slot].ok_or(RuntimeError::NodeNotFound)?;
        record.instance_id = instance_id;
        self.nodes[slot] = Some(record);
        Ok(())
    }

    pub fn instance_id_for_vec(&self, vector: VectorAddress) -> Option<NodeInstanceId> {
        self.node_slot_by_vec(vector)
            .and_then(|slot| self.nodes[slot].map(|r| r.instance_id))
    }

    /// Bind every node of a plugin to a given supervisor instance.
    /// Returns the count of nodes bound.  No-op for unknown plugins.
    pub fn bind_plugin_instance(
        &mut self,
        plugin_id: PluginId,
        instance_id: NodeInstanceId,
    ) -> usize {
        let mut bound = 0usize;
        for slot in self.nodes.iter_mut() {
            if let Some(record) = slot.as_mut() {
                if record.plugin_id == plugin_id {
                    record.instance_id = instance_id;
                    bound += 1;
                }
            }
        }
        bound
    }

    /// Enqueue every node belonging to a plugin onto the ready queue.
    /// Used by the supervisor when draining its lane-class ready queues
    /// into runtime dispatch.  Returns the number of nodes enqueued.
    pub fn enqueue_ready_for_plugin(&mut self, plugin_id: PluginId) -> usize {
        let mut ids: [Option<NodeId>; MAX_NODES] = [None; MAX_NODES];
        let mut count = 0usize;
        for record in self.nodes.iter().flatten() {
            if record.plugin_id == plugin_id && count < MAX_NODES {
                ids[count] = Some(record.spec.node_id);
                count += 1;
            }
        }
        let mut enqueued = 0usize;
        for id in ids.iter().flatten() {
            if self.ready_queue.push(*id).is_ok() {
                enqueued += 1;
            }
        }
        enqueued
    }

    pub fn route_edge(&mut self, edge_id: EdgeId, signal: Signal) -> Result<(), RuntimeError> {
        let slot = self.edge_slot(edge_id).ok_or(RuntimeError::EdgeNotFound)?;
        let edge = self.edges[slot].ok_or(RuntimeError::EdgeNotFound)?.spec;

        match edge.edge_type {
            RuntimeEdgeType::Call => {
                self.alloc_call_frame(edge.from_node, edge.to_node, edge_id)?;
                let target_vec = self.node_vector(edge.to_node)?;
                self.post_signal(target_vec, signal)?;
            }
            RuntimeEdgeType::Spawn
            | RuntimeEdgeType::Signal
            | RuntimeEdgeType::Mount
            | RuntimeEdgeType::Use
            | RuntimeEdgeType::Link => {
                // Link is metadata (declared correspondence between a
                // node and an interface-file node); routing a signal
                // along one just delivers the payload like Mount/Use
                // do, no special handling in Gen-1.
                let target_vec = self.node_vector(edge.to_node)?;
                self.post_signal(target_vec, signal)?;
            }
            // ── Stream: fan-out to ALL outbound Stream edges from source ──
            // Mimics LangGraph's multi-target edge: one signal, N subscribers.
            RuntimeEdgeType::Stream => {
                let source_node = edge.from_node;
                // Short-circuit: if the source has no outbound stream edges
                // (tracked cheaply per node) skip the O(MAX_EDGES) scan.
                let has_subscribers = self.node_slot_by_id(source_node)
                    .and_then(|s| self.nodes[s])
                    .map(|r| r.stream_out_count > 0)
                    .unwrap_or(false);
                if !has_subscribers {
                    // nothing to fan out
                } else {
                    // Collect targets first to avoid borrow issues.
                    let mut targets = [VectorAddress::new(0, 0, 0, 0); MAX_EDGES];
                    let mut target_count = 0usize;
                    for slot in 0..MAX_EDGES {
                        let Some(e) = self.edges[slot] else { continue };
                        if e.spec.from_node == source_node
                            && e.spec.edge_type == RuntimeEdgeType::Stream
                            && target_count < MAX_EDGES
                        {
                            if let Ok(v) = self.node_vector(e.spec.to_node) {
                                targets[target_count] = v;
                                target_count += 1;
                            }
                        }
                    }
                    for &v in targets.iter().take(target_count) {
                        let _ = self.post_signal(v, signal);
                    }
                }
            }
            RuntimeEdgeType::Depend => {
                self.alloc_wait_set(edge.from_node, edge.to_node)?;
            }
            RuntimeEdgeType::Return => {
                self.complete_call(edge.to_node)?;
            }
            RuntimeEdgeType::Sync => {
                self.alloc_barrier(edge.from_node, edge.to_node)?;
            }
        }

        let _ = edge.route_policy;
        let _ = edge.capability_binding;
        let _ = RoutePolicy::Direct;
        Ok(())
    }

    fn node_vector(&self, node_id: NodeId) -> Result<VectorAddress, RuntimeError> {
        let slot = self.node_slot_by_id(node_id).ok_or(RuntimeError::NodeNotFound)?;
        Ok(self.nodes[slot].ok_or(RuntimeError::NodeNotFound)?.vector)
    }

    fn alloc_call_frame(
        &mut self,
        caller: NodeId,
        callee: NodeId,
        edge_id: EdgeId,
    ) -> Result<(), RuntimeError> {
        let slot = self.call_frames.iter_mut().find(|slot| slot.is_none()).ok_or(RuntimeError::Fault("call frame table full"))?;
        *slot = Some(CallFrame { caller, callee, _edge_id: edge_id });
        Ok(())
    }

    fn complete_call(&mut self, callee: NodeId) -> Result<(), RuntimeError> {
        if let Some(slot) = self.call_frames.iter().position(|slot| {
            slot.map(|frame| frame.callee == callee).unwrap_or(false)
        }) {
            if let Some(frame) = self.call_frames[slot] {
                self.call_frames[slot] = None;
                self.enqueue_ready(frame.caller)?;
            }
        }
        Ok(())
    }

    fn alloc_wait_set(&mut self, node: NodeId, dependency: NodeId) -> Result<(), RuntimeError> {
        let slot = self.wait_sets.iter_mut().find(|slot| slot.is_none()).ok_or(RuntimeError::Fault("wait set table full"))?;
        *slot = Some(WaitSet { _node: node, _dependency: dependency });
        Ok(())
    }

    fn alloc_barrier(&mut self, node: NodeId, dependency: NodeId) -> Result<(), RuntimeError> {
        let slot = self.barriers.iter_mut().find(|slot| slot.is_none()).ok_or(RuntimeError::Fault("barrier table full"))?;
        *slot = Some(Barrier { _node: node, _dependency: dependency });
        Ok(())
    }

    fn finish_legacy_invocation(&mut self, slot: usize, ptr: LegacyCellPtr) {
        if let Some(mut record) = self.nodes[slot] {
            let mutex = unsafe { legacy_cell_mutex(ptr) };
            let guard = mutex.lock();
            record.lifecycle = map_legacy_state(guard.state());
            drop(guard);
            self.nodes[slot] = Some(record);
            self.state_delta(record.spec.node_id, record.lifecycle);
        }
    }

    fn finish_native_invocation(
        &mut self,
        slot: usize,
        status: ExecStatus,
        initialized: bool,
        terminated: bool,
        callee_vec: VectorAddress,
        caller_vec: Option<VectorAddress>,
    ) {
        if let Some(mut record) = self.nodes[slot] {
            if let NodeBinding::Native(mut binding) = record.binding {
                binding.initialized = binding.initialized || initialized;
                record.binding = NodeBinding::Native(binding);
            }

            record.lifecycle = if terminated {
                NodeLifecycle::Terminated
            } else {
                map_exec_status(status)
            };

            self.nodes[slot] = Some(record);
            self.state_delta(record.spec.node_id, record.lifecycle);

            if status == ExecStatus::Fault {
                // Audit P1 #3 — capture node-granular attribution
                // (callee + caller + terminal status) instead of just
                // the failing vector.  The supervisor's legacy path
                // continues to work via drain_next_fault(), which
                // projects FaultEvent::callee for callers that
                // haven't migrated to the enriched API.
                let event = FaultEvent {
                    callee: callee_vec,
                    caller: caller_vec.filter(|prev| *prev != callee_vec),
                    status,
                };
                let _ = self.fault_queue.push(event);
                FAULT_DISPATCH_COUNT.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Drain the next fault event with full attribution context
    /// (callee + caller + status).  Audit P1 #3.
    pub fn drain_next_fault_event(&mut self) -> Option<FaultEvent> {
        self.fault_queue.pop()
    }

    /// Forcibly fault the node at `vector` — the graph-OS equivalent of
    /// `kill -9 <pid>`.  Sets the node's lifecycle to `NodeLifecycle::Faulted`,
    /// emits a `StateDelta` control-plane event, and enqueues the vector on the
    /// fault queue so the supervisor's restart policy fires on the next pump tick.
    /// Already-faulted nodes are re-enqueued without error.
    /// Returns `Err(NodeNotFound)` when no registered node has that vector address.
    pub fn fault_node(&mut self, vector: VectorAddress) -> Result<(), RuntimeError> {
        let slot = self.node_slot_by_vec(vector).ok_or(RuntimeError::NodeNotFound)?;
        let mut record = self.nodes[slot].ok_or(RuntimeError::NodeNotFound)?;
        record.lifecycle = NodeLifecycle::Faulted;
        self.nodes[slot] = Some(record);
        self.state_delta(record.spec.node_id, NodeLifecycle::Faulted);
        // No dispatch-loop caller context for an admin-forced fault.
        let _ = self.fault_queue.push(FaultEvent {
            callee: vector,
            caller: None,
            status: ExecStatus::Fault,
        });
        Ok(())
    }

    /// Resume a node at `vector` — the graph-OS equivalent of `systemctl restart`
    /// for faulted or suspended nodes.  Sets the node's lifecycle to
    /// `NodeLifecycle::Ready` so it can receive signals again, and emits a
    /// `StateDelta` control-plane event.  Does NOT bump `graph_epoch` (lifecycle
    /// state is not a structural mutation) and does NOT touch the fault queue.
    /// Returns `Err(NodeNotFound)` when no registered node has that vector address.
    pub fn resume_node(&mut self, vector: VectorAddress) -> Result<(), RuntimeError> {
        let slot = self.node_slot_by_vec(vector).ok_or(RuntimeError::NodeNotFound)?;
        let mut record = self.nodes[slot].ok_or(RuntimeError::NodeNotFound)?;
        record.lifecycle = NodeLifecycle::Ready;
        self.nodes[slot] = Some(record);
        self.state_delta(record.spec.node_id, NodeLifecycle::Ready);
        Ok(())
    }

    /// Back-compat projection — returns only the failing node's vector.
    /// New code should prefer `drain_next_fault_event` for full
    /// attribution.
    pub fn drain_next_fault(&mut self) -> Option<VectorAddress> {
        self.fault_queue.pop().map(|e| e.callee)
    }

    pub fn plugin_id_for_vec(&self, vector: VectorAddress) -> Option<PluginId> {
        self.node_slot_by_vec(vector)
            .and_then(|slot| self.nodes[slot].map(|record| record.plugin_id))
    }

    /// L.12 — invoke `f` for every exported capability across all
    /// loaded plugins.  Callback receives:
    ///   (plugin_id, plugin_name, capability)
    ///
    /// Order matches the plugin slot order (boot order in practice).
    /// Used by k-cypher's SHOW CAPABILITIES verb.
    pub fn for_each_exported_capability<F>(&self, mut f: F)
    where
        F: FnMut(PluginId, &'static str, &CapabilitySpec),
    {
        for slot in self.plugins.iter() {
            let Some(record) = slot else { continue };
            for cap in record.manifest.exports {
                f(record.manifest.plugin_id, record.manifest.name, cap);
            }
        }
    }

    pub fn plugin_id_for_node(&self, node_id: NodeId) -> Option<PluginId> {
        self.node_slot_by_id(node_id)
            .and_then(|slot| self.nodes[slot].map(|record| record.plugin_id))
    }

    /// Phase H.1.x.2 — resolve the `from_node` of an edge.  Supervisor
    /// gate uses this to find the owning plugin for a RemoveEdge target
    /// without forcing the caller to remember it.
    pub fn edge_from_node(&self, edge_id: EdgeId) -> Option<NodeId> {
        self.edge_slot(edge_id)
            .and_then(|slot| self.edges[slot].map(|record| record.spec.from_node))
    }

    fn next_work_item(&mut self) -> Option<WorkItem> {
        // Phase J.7 — priority-aware ready queue.  Scan the ring
        // for the highest-priority node id, rotating it to the
        // front for pop.  Stable: FIFO order is preserved among
        // entries of equal priority.  O(N) per pop where N is the
        // current ready-queue depth (≤ MAX_READY_QUEUE = 256), so
        // negligible vs the dispatch cost itself.
        if let Some(node_id) = self.pop_highest_priority_ready() {
            return Some(WorkItem::Ready(node_id));
        }
        // High-priority lane: Control / Spawn / Terminate signals before Data.
        if let Some(signal) = self.control_signal_queue.pop() {
            return Some(WorkItem::Signal(signal));
        }
        if let Some(signal) = self.signal_queue.pop() {
            return Some(WorkItem::Signal(signal));
        }
        None
    }

    /// J.7 helper — pop the highest-priority node from the ready
    /// ring.  Stable in FIFO order for equal-priority entries.
    fn pop_highest_priority_ready(&mut self) -> Option<NodeId> {
        let snapshot = self.ready_queue.snapshot_oldest_first();
        // Find the first non-None entry; that's the FIFO head.
        let mut best_idx: Option<usize> = None;
        let mut best_prio: u8 = 0;
        for (i, slot) in snapshot.iter().enumerate() {
            let Some(node_id) = slot else { break; }; // contiguous from front
            let p = self.priority_for(*node_id);
            match best_idx {
                None => {
                    best_idx = Some(i);
                    best_prio = p;
                }
                Some(_) => {
                    if p > best_prio {
                        best_idx = Some(i);
                        best_prio = p;
                    }
                }
            }
        }
        self.ready_queue.remove_at_index(best_idx?)
    }

    fn priority_for(&self, node_id: NodeId) -> u8 {
        self.node_slot_by_id(node_id)
            .and_then(|slot| self.nodes[slot].map(|r| r.priority))
            .unwrap_or(NODE_PRIORITY_DEFAULT)
    }

    /// J.7 — set a node's scheduling priority.  Takes effect at
    /// the next ready-queue pop.
    pub fn set_node_priority(&mut self, vector: VectorAddress, priority: u8) -> Result<(), RuntimeError> {
        let slot = self.node_slot_by_vec(vector).ok_or(RuntimeError::NodeNotFound)?;
        if let Some(mut record) = self.nodes[slot] {
            record.priority = priority;
            self.nodes[slot] = Some(record);
            Ok(())
        } else {
            Err(RuntimeError::NodeNotFound)
        }
    }

    pub fn node_priority(&self, vector: VectorAddress) -> Option<u8> {
        self.node_slot_by_vec(vector)
            .and_then(|slot| self.nodes[slot].map(|r| r.priority))
    }

    /// L.4 — set a node's soft RDTSC deadline.  0 = no deadline.
    pub fn set_node_deadline(&mut self, vector: VectorAddress, cycles: u64) -> Result<(), RuntimeError> {
        let slot = self.node_slot_by_vec(vector).ok_or(RuntimeError::NodeNotFound)?;
        if let Some(mut record) = self.nodes[slot] {
            record.deadline_cycles = cycles;
            self.nodes[slot] = Some(record);
            Ok(())
        } else {
            Err(RuntimeError::NodeNotFound)
        }
    }

    /// L.4 — read a node's soft RDTSC deadline.  Returns None if the
    /// vector doesn't resolve; Some(0) means "no deadline configured".
    pub fn node_deadline(&self, vector: VectorAddress) -> Option<u64> {
        self.node_slot_by_vec(vector)
            .and_then(|slot| self.nodes[slot].map(|r| r.deadline_cycles))
    }

    /// L.4 helper — look up deadline by NodeId for the dispatch wrapper.
    /// 0 = no deadline configured for this node.
    fn deadline_for(&self, node_id: NodeId) -> u64 {
        self.node_slot_by_id(node_id)
            .and_then(|slot| self.nodes[slot].map(|r| r.deadline_cycles))
            .unwrap_or(0)
    }

    fn bump_tick(&mut self) {
        self.tick = self.tick.wrapping_add(1);
    }

    pub fn snapshot(&self) -> GraphSnapshot {
        GraphSnapshot {
            plugin_count: self.plugins.iter().filter(|slot| slot.is_some()).count(),
            node_count: self.nodes.iter().filter(|slot| slot.is_some()).count(),
            edge_count: self.edges.iter().filter(|slot| slot.is_some()).count(),
            ready_queue_len: self.ready_queue.len(),
            signal_queue_len: self.signal_queue.len(),
            control_queue_len: self.control_signal_queue.len(),
            tick: self.tick,
            graph_epoch: self.graph_epoch,
        }
    }

    pub fn is_stable(&self) -> bool {
        self.ready_queue.is_empty()
            && self.control_signal_queue.is_empty()
            && self.signal_queue.is_empty()
            && self.call_frames.iter().all(|slot| slot.is_none())
            && self.wait_sets.iter().all(|slot| slot.is_none())
            && self.barriers.iter().all(|slot| slot.is_none())
            && self.nodes.iter().flatten().all(|record| {
                matches!(
                    record.lifecycle,
                    NodeLifecycle::Ready
                        | NodeLifecycle::Suspended
                        | NodeLifecycle::Terminated
                        | NodeLifecycle::Faulted
                        | NodeLifecycle::Allocated
                )
            })
    }

    pub fn drain_control_plane(&mut self) -> Option<ControlPlaneEnvelope> {
        self.control_plane.pop()
    }

    /// Phase H.1.x.2 — append a pre-built envelope verbatim.  The
    /// supervisor's `apply_cypher_mutation` gate uses this to surface
    /// `MutationAudit` envelopes carrying source attribution
    /// without round-tripping through the per-field `emit_control_plane`
    /// helper.  Quietly drops on overflow (same backpressure semantics).
    pub fn push_envelope(&mut self, envelope: ControlPlaneEnvelope) {
        let _ = self.control_plane.push_control_plane(envelope);
    }

    pub fn emit_hello(&mut self) {
        self.emit_control_plane(ControlPlaneMessageKind::Hello, [0; 16], self.snapshot().node_count as u64, self.tick);
    }

    pub fn last_state_delta(&self, node_id: NodeId) -> Option<StateDelta> {
        let slot = self.node_slot_by_id(node_id)?;
        let record = self.nodes[slot]?;
        Some(StateDelta {
            node_id,
            state: record.lifecycle,
            tick: self.tick,
        })
    }

    pub fn current_tick(&self) -> u64 {
        self.tick
    }

}

fn map_legacy_state(state: NodeState) -> NodeLifecycle {
    match state {
        NodeState::Unregistered => NodeLifecycle::Loaded,
        NodeState::Ready => NodeLifecycle::Ready,
        NodeState::Running => NodeLifecycle::Running,
        NodeState::Suspended => NodeLifecycle::Suspended,
        NodeState::Terminated => NodeLifecycle::Terminated,
    }
}

fn map_exec_status(status: ExecStatus) -> NodeLifecycle {
    match status {
        ExecStatus::Done | ExecStatus::Route => NodeLifecycle::Ready,
        ExecStatus::Yield => NodeLifecycle::Waiting,
        ExecStatus::Fault => NodeLifecycle::Faulted,
    }
}

unsafe fn legacy_cell_mutex(ptr: LegacyCellPtr) -> &'static Mutex<dyn NodeCell> {
    let fat: *const Mutex<dyn NodeCell> = transmute(ptr);
    &*fat
}

fn control_plane_kind_from_u8(raw: u8) -> ControlPlaneMessageKind {
    match raw {
        x if x == ControlPlaneMessageKind::Hello as u8 => ControlPlaneMessageKind::Hello,
        x if x == ControlPlaneMessageKind::PluginDiscovered as u8 => ControlPlaneMessageKind::PluginDiscovered,
        x if x == ControlPlaneMessageKind::NodeUpsert as u8 => ControlPlaneMessageKind::NodeUpsert,
        x if x == ControlPlaneMessageKind::EdgeUpsert as u8 => ControlPlaneMessageKind::EdgeUpsert,
        x if x == ControlPlaneMessageKind::StateDelta as u8 => ControlPlaneMessageKind::StateDelta,
        x if x == ControlPlaneMessageKind::SnapshotChunk as u8 => ControlPlaneMessageKind::SnapshotChunk,
        x if x == ControlPlaneMessageKind::Fault as u8 => ControlPlaneMessageKind::Fault,
        x if x == ControlPlaneMessageKind::MutationAudit as u8 => ControlPlaneMessageKind::MutationAudit,
        x if x == ControlPlaneMessageKind::CausalOverflow as u8 => ControlPlaneMessageKind::CausalOverflow,
        x if x == ControlPlaneMessageKind::RuleApplied as u8 => ControlPlaneMessageKind::RuleApplied,
        x if x == ControlPlaneMessageKind::SubscribeTriggered as u8 => ControlPlaneMessageKind::SubscribeTriggered,
        _ => ControlPlaneMessageKind::Metric,
    }
}

// ── Pluggable heap backend ──────────────────────────────────────────────────
//
// `kernel_alloc_pages` / `kernel_free_pages` only enforce supervisor quota.
// The actual page-frame allocation is delegated to a backend that the kernel
// installs at boot (typically forwarding to k-pmm / k-heap).  Until a backend
// is installed, alloc returns null and a plugin's failed allocation surfaces
// as `ExecStatus::Fault`, which the B.1 fault bridge then routes to the
// supervisor's restart policy.

#[derive(Clone, Copy)]
pub struct HeapBackend {
    pub alloc: unsafe extern "C" fn(page_count: usize) -> *mut u8,
    pub free: unsafe extern "C" fn(ptr: *mut u8, page_count: usize),
}

static HEAP_BACKEND: Mutex<Option<HeapBackend>> = Mutex::new(None);

pub fn install_heap_backend(backend: HeapBackend) {
    *HEAP_BACKEND.lock() = Some(backend);
}

// Audit counter: every alloc_pages call that takes the NodeInstanceId::ZERO
// fallback (no supervisor instance bound) increments this counter.  After
// realize_boot_modules + the rebind sweep, additional increments mean a
// builtin slipped past B.3.3 — surfaced via shell `where` for verification.
static BOOT_FALLBACK_ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);

pub fn boot_fallback_alloc_count() -> u64 {
    BOOT_FALLBACK_ALLOC_COUNT.load(Ordering::Relaxed)
}

pub fn reset_boot_fallback_alloc_count() {
    BOOT_FALLBACK_ALLOC_COUNT.store(0, Ordering::Relaxed);
}

// Boot manifest verification report — written once at the end of the boot
// sequence by `record_boot_manifest_report()`, which hypervisor calls after
// `verify_boot_manifest_graph()` returns.  Shell's `boot verify` command reads
// these to show the self-heal outcome without re-running the check.
static BOOT_MANIFEST_RULES_CHECKED: AtomicU64 = AtomicU64::new(0);
static BOOT_MANIFEST_EDGES_HEALED:  AtomicU64 = AtomicU64::new(0);

pub fn record_boot_manifest_report(rules_checked: usize, edges_healed: usize) {
    BOOT_MANIFEST_RULES_CHECKED.store(rules_checked as u64, Ordering::Relaxed);
    BOOT_MANIFEST_EDGES_HEALED.store(edges_healed as u64, Ordering::Relaxed);
}

pub fn boot_manifest_rules_checked() -> usize {
    BOOT_MANIFEST_RULES_CHECKED.load(Ordering::Relaxed) as usize
}

pub fn boot_manifest_edges_healed() -> usize {
    BOOT_MANIFEST_EDGES_HEALED.load(Ordering::Relaxed) as usize
}

// Tracks the vector currently dispatching a native plugin so the heap ABI
// can resolve the active instance.  The kernel is single-threaded, so a
// plain Mutex<Option<_>> is sufficient.
static CURRENT_DISPATCH: Mutex<Option<VectorAddress>> = Mutex::new(None);

/// Sets the dispatching node and returns the previous value so the
/// caller can restore it (stack-style nesting).  Audit P1 #3 — the
/// previous dispatch is the *caller* in fault-attribution terms.
fn set_current_dispatch(vector: VectorAddress) -> Option<VectorAddress> {
    let mut slot = CURRENT_DISPATCH.lock();
    let prev = *slot;
    *slot = Some(vector);
    prev
}

/// Restores a saved previous-dispatch value (or clears when None).
fn restore_current_dispatch(prev: Option<VectorAddress>) {
    *CURRENT_DISPATCH.lock() = prev;
}

fn current_dispatch_instance() -> Option<NodeInstanceId> {
    let vector = (*CURRENT_DISPATCH.lock())?;
    RUNTIME.lock().instance_id_for_vec(vector)
}

/// Public reader for the currently-dispatching instance.  Used by the
/// fault path in k-idt to attribute CPU exceptions to whichever module
/// was on the stack when the exception fired.  Returns None if the CPU
/// is not inside a native dispatch (boot init, idle, etc).
pub fn dispatching_instance() -> Option<NodeInstanceId> {
    current_dispatch_instance()
}

// ── Fault dispatch hook (Phase B.4.3) ────────────────────────────────────────
//
// When a CPU exception fires inside a native plugin dispatch, the trap
// normalizer needs to notify the supervisor so its ModuleFaultPolicy can
// run.  To avoid a runtime->supervisor dependency cycle, the supervisor
// installs a fault-dispatch hook here at bootstrap, and k-idt calls
// `dispatch_fault(instance_id)` from the trap path.
#[derive(Clone, Copy)]
pub struct FaultDispatch {
    pub fault: unsafe extern "C" fn(instance_id: NodeInstanceId),
}

static FAULT_DISPATCH: Mutex<Option<FaultDispatch>> = Mutex::new(None);

pub fn install_fault_dispatch(hook: FaultDispatch) {
    *FAULT_DISPATCH.lock() = Some(hook);
}

/// Notify the supervisor that the given instance has faulted at the CPU
/// level (page fault, GP fault, etc).  No-op if no supervisor hook is
/// installed (boot-time / unit tests).
pub fn dispatch_fault(instance_id: NodeInstanceId) {
    let hook = *FAULT_DISPATCH.lock();
    if let Some(hook) = hook {
        unsafe { (hook.fault)(instance_id) };
    }
}

// ── Scheduler hooks (Phase E.1) ──────────────────────────────────────────────
//
// PIT tick fires -> Scheduler::on_tick decrements the active instance's
// time-slice budget.  When budget reaches zero, the supervisor sets
// `preempt_requested` on the instance.  The runtime checks the flag
// after every native callback returns; if set, the instance is
// re-enqueued at the ready-queue tail and the flag cleared — soft
// preemption that catches both event-loop hogs and instances that take
// many short callbacks but never voluntarily yield.
//
// True hard preemption (interrupt long-running plugin code mid-callback)
// is Phase E.4 territory and depends on per-domain CR3 + IST stacks
// (B.4.3/.4 are already in).
#[derive(Clone, Copy)]
pub struct Scheduler {
    /// A dispatch of `instance_id` just returned and `ticks` PIT interrupts
    /// arrived while it ran.  Never called from interrupt context, so the
    /// supervisor may take its locks.
    pub charge_ticks: unsafe extern "C" fn(instance_id: NodeInstanceId, ticks: u32),
    /// Did this instance exhaust its time slice since last check?
    pub should_preempt: unsafe extern "C" fn(instance_id: NodeInstanceId) -> bool,
    /// Acknowledge: clear the preempt flag and reset the budget.
    pub clear_preempt: unsafe extern "C" fn(instance_id: NodeInstanceId),
}

static SCHEDULER: Mutex<Option<Scheduler>> = Mutex::new(None);
static PREEMPT_COUNT: AtomicU64 = AtomicU64::new(0);
/// Incremented once per PIT interrupt (120 Hz) by `tick_pulse()`.
/// Use for wall-clock elapsed time: `pit_tick_count() / 120` = seconds.
static PIT_TICK_COUNT: AtomicU64 = AtomicU64::new(0);
/// Total signals routed since boot (both legacy and native).
static SIGNAL_DISPATCH_COUNT: AtomicU64 = AtomicU64::new(0);
/// Total native-executor activations (Spawn + subsequent events).
static ACTIVATION_COUNT: AtomicU64 = AtomicU64::new(0);
/// Total faults dispatched to the fault queue.
static FAULT_DISPATCH_COUNT: AtomicU64 = AtomicU64::new(0);

pub fn install_scheduler(hook: Scheduler) {
    *SCHEDULER.lock() = Some(hook);
}

pub fn preempt_count() -> u64 {
    PREEMPT_COUNT.load(Ordering::Relaxed)
}

/// Called from the PIT interrupt top half: advances the wall clock.
///
/// Must stay a bare atomic.  The interrupted code may hold any runtime or
/// supervisor lock, so time-slice accounting is done after each dispatch by
/// `charge_dispatch_ticks` instead of here.
pub fn tick_pulse() {
    PIT_TICK_COUNT.fetch_add(1, Ordering::Relaxed);
}

/// Bill the ticks that elapsed since `started_at` to `instance_id`.
fn charge_dispatch_ticks(instance_id: NodeInstanceId, started_at: u64) {
    let ticks = pit_tick_count().wrapping_sub(started_at);
    if ticks == 0 || instance_id == NodeInstanceId::ZERO {
        return;
    }
    let hook = *SCHEDULER.lock();
    if let Some(hook) = hook {
        let ticks = ticks.min(u32::MAX as u64) as u32;
        unsafe { (hook.charge_ticks)(instance_id, ticks) };
    }
}

/// Returns the number of PIT interrupts since boot (120 Hz).
/// Divide by 120 for wall-clock seconds.
pub fn pit_tick_count() -> u64 {
    PIT_TICK_COUNT.load(Ordering::Relaxed)
}

/// Total signals routed since boot via `route_signal`.
pub fn signal_dispatch_count() -> u64 {
    SIGNAL_DISPATCH_COUNT.load(Ordering::Relaxed)
}

/// Total node activations since boot via `activate`.
pub fn activation_count() -> u64 {
    ACTIVATION_COUNT.load(Ordering::Relaxed)
}

/// Total fault dispatches pushed to the fault queue since boot.
pub fn fault_dispatch_count() -> u64 {
    FAULT_DISPATCH_COUNT.load(Ordering::Relaxed)
}

/// Reset all edge-case telemetry counters to zero.
/// PIT_TICK_COUNT is intentionally excluded (it is a wall-clock reference).
pub fn reset_telemetry_counters() {
    SIGNAL_DISPATCH_COUNT.store(0, Ordering::Relaxed);
    ACTIVATION_COUNT.store(0, Ordering::Relaxed);
    FAULT_DISPATCH_COUNT.store(0, Ordering::Relaxed);
    PREEMPT_COUNT.store(0, Ordering::Relaxed);
    DOMAIN_SWITCH_COUNT.store(0, Ordering::Relaxed);
    IRQ_COALESCED_COUNT.store(0, Ordering::Relaxed);
    BOOT_FALLBACK_ALLOC_COUNT.store(0, Ordering::Relaxed);
}

fn scheduler_should_preempt(instance_id: NodeInstanceId) -> bool {
    if instance_id == NodeInstanceId::ZERO {
        return false;
    }
    let hook = *SCHEDULER.lock();
    match hook {
        Some(hook) => unsafe { (hook.should_preempt)(instance_id) },
        None => false,
    }
}

fn scheduler_clear_preempt(instance_id: NodeInstanceId) {
    let hook = *SCHEDULER.lock();
    if let Some(hook) = hook {
        unsafe { (hook.clear_preempt)(instance_id) };
    }
}

// ── Domain CR3 trampoline (Phase B.4.4) ──────────────────────────────────────
//
// Per the B.4 design doc, every native dispatch is bracketed with a CR3
// switch into the target instance's domain.  The supervisor installs the
// actual switch implementation at bootstrap (`enter` returns a saved
// token, `leave` restores from it).  Without an installed hook the
// trampoline is a no-op — covers host-testing and pre-bootstrap boot.
//
// The hook is permitted (and expected today) to short-circuit when the
// target's root_table_phys equals the live CR3 — that's the case for
// every builtin until ELF-loaded modules ship in B.4.6.  Until then,
// this gives us the API surface, RAII guard, and a measurable
// transition counter without changing on-CPU semantics.
#[derive(Clone, Copy)]
pub struct DomainSwitch {
    /// Switch CR3 to the domain owning `instance_id`; return an opaque
    /// token the supervisor can later use in `leave` to restore.
    pub enter: unsafe extern "C" fn(instance_id: NodeInstanceId) -> u64,
    /// Restore CR3 from a token previously returned by `enter`.
    pub leave: unsafe extern "C" fn(token: u64),
}

static DOMAIN_SWITCH: Mutex<Option<DomainSwitch>> = Mutex::new(None);
static DOMAIN_SWITCH_COUNT: AtomicU64 = AtomicU64::new(0);

pub fn install_domain_switch(hook: DomainSwitch) {
    *DOMAIN_SWITCH.lock() = Some(hook);
}

pub fn domain_switch_count() -> u64 {
    DOMAIN_SWITCH_COUNT.load(Ordering::Relaxed)
}

/// Begin a domain dispatch.  Returns an opaque token the caller must
/// pass to `end_domain_dispatch` (or `DomainGuard::drop` does it).
fn begin_domain_dispatch(instance_id: NodeInstanceId) -> u64 {
    let hook = *DOMAIN_SWITCH.lock();
    let Some(hook) = hook else { return 0 };
    if instance_id == NodeInstanceId::ZERO {
        return 0;
    }
    DOMAIN_SWITCH_COUNT.fetch_add(1, Ordering::Relaxed);
    unsafe { (hook.enter)(instance_id) }
}

fn end_domain_dispatch(token: u64) {
    let hook = *DOMAIN_SWITCH.lock();
    if let Some(hook) = hook {
        unsafe { (hook.leave)(token) };
    }
}

/// RAII guard ensuring `leave` runs on drop.  Used inside route_signal
/// and activate to bracket every native callback.
struct DomainGuard {
    token: u64,
    active: bool,
}

impl DomainGuard {
    fn enter(instance_id: NodeInstanceId) -> Self {
        let active = DOMAIN_SWITCH.lock().is_some() && instance_id != NodeInstanceId::ZERO;
        let token = if active {
            begin_domain_dispatch(instance_id)
        } else {
            0
        };
        Self { token, active }
    }
}

impl Drop for DomainGuard {
    fn drop(&mut self) {
        if self.active {
            end_domain_dispatch(self.token);
        }
    }
}

unsafe extern "C" fn kernel_alloc_pages(page_count: usize) -> *mut u8 {
    if page_count == 0 {
        return core::ptr::null_mut();
    }
    let Some(instance_id) = current_dispatch_instance() else {
        return core::ptr::null_mut();
    };
    if instance_id == NodeInstanceId::ZERO {
        // Boot-time builtin nodes have no instance binding yet — let them
        // through unaccounted for now.  Once every builtin is mapped to an
        // instance this branch can be removed.  Audit count: every hit
        // here after realize_boot_modules indicates an unbound builtin.
        BOOT_FALLBACK_ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        let backend = *HEAP_BACKEND.lock();
        return match backend {
            Some(backend) => unsafe { (backend.alloc)(page_count) },
            None => core::ptr::null_mut(),
        };
    }
    // Charge supervisor quota first; refuse on exceed.
    if gos_supervisor_charge_heap(instance_id, page_count as u32).is_err() {
        return core::ptr::null_mut();
    }
    let backend = *HEAP_BACKEND.lock();
    match backend {
        Some(backend) => {
            let ptr = unsafe { (backend.alloc)(page_count) };
            if ptr.is_null() {
                gos_supervisor_credit_heap(instance_id, page_count as u32);
            }
            ptr
        }
        None => {
            // No backend installed — give back the accounting and fail.
            gos_supervisor_credit_heap(instance_id, page_count as u32);
            core::ptr::null_mut()
        }
    }
}

unsafe extern "C" fn kernel_free_pages(ptr: *mut u8, page_count: usize) {
    if ptr.is_null() || page_count == 0 {
        return;
    }
    let backend = *HEAP_BACKEND.lock();
    if let Some(backend) = backend {
        unsafe { (backend.free)(ptr, page_count) };
    }
    if let Some(instance_id) = current_dispatch_instance() {
        if instance_id != NodeInstanceId::ZERO {
            gos_supervisor_credit_heap(instance_id, page_count as u32);
        }
    }
}

// Heap accounting hooks installed by the supervisor at bootstrap.  The
// runtime cannot depend on the supervisor crate directly (that would form
// a dependency cycle), so we use an installable hook table.  When unset,
// allocation is unaccounted (boot-time fallback).
#[derive(Clone, Copy)]
pub struct HeapAccounting {
    pub charge:
        unsafe extern "C" fn(instance_id: NodeInstanceId, page_count: u32) -> i32,
    pub credit: unsafe extern "C" fn(instance_id: NodeInstanceId, page_count: u32),
}

static HEAP_ACCOUNTING: Mutex<Option<HeapAccounting>> = Mutex::new(None);

pub fn install_heap_accounting(hooks: HeapAccounting) {
    *HEAP_ACCOUNTING.lock() = Some(hooks);
}

#[inline]
fn gos_supervisor_charge_heap(
    instance_id: NodeInstanceId,
    page_count: u32,
) -> Result<(), ()> {
    let hooks = *HEAP_ACCOUNTING.lock();
    match hooks {
        Some(hooks) => {
            if unsafe { (hooks.charge)(instance_id, page_count) } == 0 {
                Ok(())
            } else {
                Err(())
            }
        }
        // No supervisor wired yet — accept everything (boot-time fallback).
        None => Ok(()),
    }
}

#[inline]
fn gos_supervisor_credit_heap(instance_id: NodeInstanceId, page_count: u32) {
    let hooks = *HEAP_ACCOUNTING.lock();
    if let Some(hooks) = hooks {
        unsafe { (hooks.credit)(instance_id, page_count) };
    }
}

unsafe extern "C" fn kernel_emit_signal(target: u64, packet: KernelSignalPacket) -> i32 {
    match route_signal(VectorAddress::from_u64(target), packet_to_signal(packet)) {
        Ok(CellResult::Fault(_)) | Err(_) => -1,
        _ => 0,
    }
}

unsafe extern "C" fn kernel_resolve_capability(
    namespace: *const u8,
    namespace_len: usize,
    name: *const u8,
    name_len: usize,
) -> u64 {
    if namespace.is_null() || name.is_null() {
        return 0;
    }

    let namespace = unsafe { core::slice::from_raw_parts(namespace, namespace_len) };
    let name = unsafe { core::slice::from_raw_parts(name, name_len) };
    // Phase H.1.x.5 — the kernel ABI path reads CURRENT_DISPATCH to
    // attribute the resolve to whichever node was executing.  This
    // is what turns cross-plugin imports into real runtime graph
    // edges (`Use` with capability_binding stamped), satisfying the
    // architecture audit's P0 #1.  Test fixtures and snapshot
    // replay use the bare `resolve_capability` free fn (below) and
    // skip edge attribution by passing None.
    let caller = *CURRENT_DISPATCH.lock();
    RUNTIME
        .lock()
        .resolve_capability_with_edge(namespace, name, caller)
        .map(|vector| vector.as_u64())
        .unwrap_or(0)
}

unsafe extern "C" fn kernel_emit_control_plane(
    kind: u8,
    subject: *const u8,
    subject_len: usize,
    arg0: u64,
    arg1: u64,
) {
    let mut subject_buf = [0u8; 16];
    if !subject.is_null() {
        let copied_len = subject_len.min(subject_buf.len());
        let src = unsafe { core::slice::from_raw_parts(subject, copied_len) };
        subject_buf[..copied_len].copy_from_slice(src);
    }

    with_runtime(|runtime| {
        runtime.emit_control_plane(control_plane_kind_from_u8(kind), subject_buf, arg0, arg1);
    });
}

// ── Control-plane event journal ───────────────────────────────────────────────
//
// A persistent ring buffer that mirrors every emit_control_plane call.
// Unlike the 256-slot `GraphRuntime::control_plane` queue (which is drained
// by consumers and then gone), this journal keeps the last
// CP_JOURNAL_CAPACITY events for shell inspection via `journal`.

pub const CP_JOURNAL_CAPACITY: usize = 64;

struct CpJournal {
    entries: [ControlPlaneEnvelope; CP_JOURNAL_CAPACITY],
    head: usize,  // next write slot
    count: usize, // total written, capped at CP_JOURNAL_CAPACITY
}

impl CpJournal {
    const fn new() -> Self {
        Self {
            entries: [ControlPlaneEnvelope {
                version: 0,
                kind: ControlPlaneMessageKind::Hello,
                subject: [0; 16],
                arg0: 0,
                arg1: 0,
            }; CP_JOURNAL_CAPACITY],
            head: 0,
            count: 0,
        }
    }

    fn push(&mut self, env: ControlPlaneEnvelope) {
        self.entries[self.head] = env;
        self.head = (self.head + 1) % CP_JOURNAL_CAPACITY;
        if self.count < CP_JOURNAL_CAPACITY {
            self.count += 1;
        }
    }

    fn read_recent(&self, out: &mut [ControlPlaneEnvelope]) -> usize {
        let n = out.len().min(self.count);
        if n == 0 {
            return 0;
        }
        // Oldest-first: start from (head - count) wrapping.
        let start = (self.head + CP_JOURNAL_CAPACITY - self.count) % CP_JOURNAL_CAPACITY;
        // Skip entries to show only the last `n`.
        let skip = self.count - n;
        for i in 0..n {
            out[i] = self.entries[(start + skip + i) % CP_JOURNAL_CAPACITY];
        }
        n
    }
}

static CP_JOURNAL: Mutex<CpJournal> = Mutex::new(CpJournal::new());

/// Read up to `out.len()` recent control-plane events, oldest first.
/// Returns the number of entries written into `out`.
pub fn cp_journal_recent(out: &mut [ControlPlaneEnvelope]) -> usize {
    CP_JOURNAL.lock().read_recent(out)
}

static KERNEL_ABI: KernelAbi = KernelAbi {
    abi_version: GOS_ABI_VERSION,
    log: None,
    alloc_pages: Some(kernel_alloc_pages),
    free_pages: Some(kernel_free_pages),
    emit_signal: Some(kernel_emit_signal),
    resolve_capability: Some(kernel_resolve_capability),
    emit_control_plane: Some(kernel_emit_control_plane),
};

/// Decompose a `Signal` into the (kind, from, cmd) triple stored in a `NodeTraceEntry`.
fn signal_trace_fields(signal: Signal) -> (u8, u64, u8) {
    match signal {
        Signal::Call { from }               => (0x01, from, 0),
        Signal::Spawn { payload }           => (0x02, payload, 0),
        Signal::Interrupt { irq }           => (0x03, 0, irq),
        Signal::Data { from, byte }         => (0x04, from, byte),
        Signal::Control { cmd, val: _ }     => (0x05, 0, cmd),
        Signal::Terminate                   => (0xFF, 0, 0),
        Signal::Posix { number }            => (0x06, 0, number),
    }
}

static RUNTIME: Mutex<GraphRuntime> = Mutex::new(GraphRuntime::new());

// ── Phase E.3: syscall surface wrappers ─────────────────────────────────────
//
// These thin public wrappers expose the same kernel-ABI functions that
// native plugins call through ExecutorContext::abi, but without requiring
// a context pointer.  The Ring 3 syscall trampoline (hypervisor::ring3)
// calls them after decoding syscall arguments from registers.
//
// Packet encoding for EmitSignal:
//   packet_lo bits [63:56] = KernelSignalKind tag
//   packet_lo bits [55: 0] = arg0 (VectorAddress / payload; 56-bit cap)
//   packet_hi               = arg1

pub unsafe fn syscall_alloc_pages(page_count: usize) -> *mut u8 {
    kernel_alloc_pages(page_count)
}

pub unsafe fn syscall_free_pages(ptr: *mut u8, page_count: usize) {
    kernel_free_pages(ptr, page_count)
}

pub unsafe fn syscall_emit_signal(target: u64, packet_lo: u64, packet_hi: u64) -> i32 {
    let tag = (packet_lo >> 56) as u8;
    let arg0 = packet_lo & 0x00FF_FFFF_FFFF_FFFF;
    let packet = KernelSignalPacket { tag, arg0, arg1: packet_hi, arg2: 0 };
    kernel_emit_signal(target, packet)
}

pub unsafe fn syscall_resolve_capability(
    ns: *const u8,
    ns_len: usize,
    name: *const u8,
    name_len: usize,
) -> u64 {
    kernel_resolve_capability(ns, ns_len, name, name_len)
}

pub fn reset() {
    RUNTIME.lock().reset();
}

pub fn emit_hello() {
    RUNTIME.lock().emit_hello();
}

pub fn discover_plugin(manifest: PluginManifest) -> Result<(), RuntimeError> {
    RUNTIME.lock().discover_plugin(manifest)
}

pub fn mark_plugin_loaded(plugin_id: PluginId) -> Result<(), RuntimeError> {
    RUNTIME.lock().mark_plugin_loaded(plugin_id)
}

pub fn mark_plugin_fault(plugin_id: PluginId) {
    RUNTIME.lock().mark_plugin_fault(plugin_id);
}

pub fn register_node(
    plugin_id: PluginId,
    vector: VectorAddress,
    spec: NodeSpec,
) -> Result<NodeId, RuntimeError> {
    RUNTIME.lock().register_node(plugin_id, vector, spec)
}

/// First byte of every [`NodeId`] allocated by [`create_provisional_node`].
///
/// `derive_node_id` (used for builtin/plugin NodeIds) hashes plugin+key
/// bytes, so its first byte is effectively uniform over `0..=255` — no fixed
/// value is reserved a priori. A constant tag byte here instead makes
/// "is this NodeId provisional" ([`is_provisional_node_id`]) an exact O(1)
/// check rather than a probabilistic one, at the cost of reserving this one
/// namespace point for ADR-005 option A node creation.
const PROVISIONAL_NODE_ID_TAG: u8 = 0xC0;

/// `VectorAddress.l4` for provisional nodes. Existing builtin/plugin vectors
/// use small hand-assigned `l4` values (0-30 across the codebase); `0xC0`
/// keeps the provisional range disjoint from those without needing a
/// registry.
const PROVISIONAL_VECTOR_L4: u8 = PROVISIONAL_NODE_ID_TAG;

/// Plugin identity stamped on every node created via
/// [`create_provisional_node`] (ADR-005 option A). Not a real plugin —
/// `register_node` does not validate `plugin_id` against the plugin table —
/// this exists purely so `node_summary`/`node_telemetry` can attribute
/// provisional nodes to "Cypher CREATE" rather than a boot module.
pub const PROVISIONAL_PLUGIN_ID: PluginId = PluginId::from_ascii("cypher.provisional");

/// Monotonic source for provisional `NodeId`/`VectorAddress` allocation.
/// Sequence 0 is never issued so `NodeId([0xC0, 0, ..., 0])` (all-zero
/// sequence) stays distinguishable from a real allocation in debug output.
static NEXT_PROVISIONAL_SEQ: AtomicU64 = AtomicU64::new(1);

/// Register a fresh provisional node (ADR-005 option A, §五 step 1):
/// visible / connectable / renderable (V2.5a `provisional_render.rs`,
/// V2.5c `vk_auto_refresh`), but `NodeBinding::Unbound` +
/// `NodeInstanceId::ZERO` — no claim/quota/instance until "promoted" via a
/// Grant edge (§五 step 3, not yet wired).
///
/// Each call allocates a new, distinct `NodeId`/`VectorAddress` pair from
/// [`NEXT_PROVISIONAL_SEQ`] — the returned pair is always fresh, so
/// `register_node`'s idempotent-on-`node_id` short-circuit never triggers
/// here (unlike boot nodes, which intentionally re-register the same
/// `derive_node_id`-derived id every boot).
///
/// ADR-019 §五-2: `node_type`/`entry_policy`/`executor_id` used to be
/// hardcoded to `Vector`/`Manual`/`ZERO` here — every provisional node
/// was a passive data node by construction, with no way for a caller to
/// ask for anything else (e.g. a future "process" node bound to a real
/// executor). Every existing caller now passes that same triple
/// explicitly instead of it being baked in three call frames deep; this
/// alone doesn't grant any caller a new capability (see the doc comment
/// on `CypherMutation::CreateNode`).
pub fn create_provisional_node(
    node_type: RuntimeNodeType,
    entry_policy: EntryPolicy,
    executor_id: ExecutorId,
) -> Result<(NodeId, VectorAddress), RuntimeError> {
    RUNTIME
        .lock()
        .create_provisional_node_locked(node_type, entry_policy, executor_id)
}

impl GraphRuntime {
    /// Core of [`create_provisional_node`], operating on an already-held
    /// `&mut self` instead of re-locking `RUNTIME` — used by
    /// [`gos_cypher_mut::MutationDispatcher::create_node`] for `GraphRuntime`,
    /// which is invoked while the caller already holds the `RUNTIME` guard
    /// (re-locking would deadlock the non-reentrant `spin::Mutex`).
    fn create_provisional_node_locked(
        &mut self,
        node_type: RuntimeNodeType,
        entry_policy: EntryPolicy,
        executor_id: ExecutorId,
    ) -> Result<(NodeId, VectorAddress), RuntimeError> {
        let seq = NEXT_PROVISIONAL_SEQ.fetch_add(1, Ordering::Relaxed);

        let mut id_bytes = [0u8; 16];
        id_bytes[0] = PROVISIONAL_NODE_ID_TAG;
        id_bytes[8..16].copy_from_slice(&seq.to_be_bytes());
        let node_id = NodeId(id_bytes);

        let vector = VectorAddress {
            l4: PROVISIONAL_VECTOR_L4,
            l3: ((seq >> 24) & 0x0FFF) as u16,
            l2: ((seq >> 12) & 0x0FFF) as u16,
            offset: (seq & 0x0FFF) as u16,
        };

        // Passing `ExecutorId::ZERO` (with any node_type/entry_policy)
        // still leaves the node `NodeBinding::Unbound` +
        // `NodeInstanceId::ZERO` after `register_node` — exactly the
        // "visible, connectable, renderable, but no claim/quota/instance"
        // state ADR-005 §四 already proved is render- and
        // capability-transparent. A caller asking for a real
        // `executor_id` gets a genuinely bound node instead; that's the
        // point of parameterizing this.
        let spec = NodeSpec {
            node_id,
            local_node_key: "cypher.provisional",
            node_type,
            entry_policy,
            executor_id,
            state_schema_hash: 0,
            permissions: &[],
            exports: &[],
            vector_ref: None,
        };
        self.register_node(PROVISIONAL_PLUGIN_ID, vector, spec)
            .map(|id| (id, vector))
    }
}

/// `true` iff `node_id` was allocated by [`create_provisional_node`]
/// (ADR-005 option A namespace marker, see [`PROVISIONAL_NODE_ID_TAG`]).
pub fn is_provisional_node_id(node_id: NodeId) -> bool {
    node_id.0[0] == PROVISIONAL_NODE_ID_TAG
}

pub fn register_edge(spec: EdgeSpec) -> Result<EdgeId, RuntimeError> {
    RUNTIME.lock().register_edge(spec)
}

pub fn unregister_edge(edge_id: EdgeId) -> Result<(), RuntimeError> {
    RUNTIME.lock().unregister_edge(edge_id)
}

pub fn bind_legacy_cell(vector: VectorAddress, cell_ptr: [usize; 2]) -> Result<(), RuntimeError> {
    RUNTIME.lock().bind_legacy_cell(vector, cell_ptr)
}

pub fn bind_native_executor(
    vector: VectorAddress,
    vtable: NodeExecutorVTable,
) -> Result<(), RuntimeError> {
    RUNTIME.lock().bind_native_executor(vector, vtable)
}

pub fn describe_legacy_node(vector: VectorAddress) -> Result<CellDeclaration, RuntimeError> {
    RUNTIME.lock().describe_legacy_node(vector)
}

pub fn node_id_for_vec(vector: VectorAddress) -> Option<NodeId> {
    RUNTIME.lock().node_id_for_vec(vector)
}

pub fn edge_vector_for_id(edge_id: EdgeId) -> Option<EdgeVector> {
    RUNTIME.lock().edge_vector_for_id(edge_id)
}

pub fn edge_id_for_vector(edge_vector: EdgeVector) -> Option<EdgeId> {
    RUNTIME.lock().edge_id_for_vector(edge_vector)
}

/// Atomically repoint the exclusive `Use` edge out of `from` to `new_target`
/// under a single epoch bump (ADR-004 §2.2).  Free-function wrapper over
/// [`GraphRuntime::rebind_exclusive_use`].
pub fn rebind_use(from: NodeId, new_target: NodeId) -> Result<EdgeId, RuntimeError> {
    RUNTIME.lock().rebind_exclusive_use(from, new_target)
}

pub fn node_summary_by_id(node_id: NodeId) -> Option<GraphNodeSummary> {
    RUNTIME.lock().node_summary_by_id(node_id)
}

/// J.7 — set a node's scheduling priority.  Higher = run sooner.
pub fn set_node_priority(vector: VectorAddress, priority: u8) -> Result<(), RuntimeError> {
    RUNTIME.lock().set_node_priority(vector, priority)
}

/// J.7 — read a node's current scheduling priority.
pub fn node_priority(vector: VectorAddress) -> Option<u8> {
    RUNTIME.lock().node_priority(vector)
}

/// L.4 — set a node's soft RDTSC deadline.  When the dispatch
/// wrapper measures > deadline_cycles between executor enter/exit,
/// `deadline_overrun_count` increments and a Fault control-plane
/// envelope is emitted (the kernel can't preempt an in-flight
/// dispatch; this is observability + restart input).  0 = no deadline.
pub fn set_node_deadline(vector: VectorAddress, cycles: u64) -> Result<(), RuntimeError> {
    RUNTIME.lock().set_node_deadline(vector, cycles)
}

/// L.4 — read a node's deadline (cycles).  None if vector unknown;
/// Some(0) if no deadline.
pub fn node_deadline(vector: VectorAddress) -> Option<u64> {
    RUNTIME.lock().node_deadline(vector)
}

/// L.4 — total lifetime count of deadline overruns observed by the
/// dispatch wrapper.  Used by SHOW STATS and external monitoring.
pub fn deadline_overrun_count() -> u64 {
    DEADLINE_OVERRUN_COUNT.load(core::sync::atomic::Ordering::Relaxed)
}

/// L.4 helper exposed for the dispatch wrapper sites.  Records an
/// overrun + emits a Fault envelope so it lands in the journal ring.
fn record_deadline_overrun(node_id: NodeId, observed_cycles: u64, budget_cycles: u64) {
    DEADLINE_OVERRUN_COUNT.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    // Emit a Fault envelope through the runtime so journal/scrollback
    // observers (J.2/L.9) see the overrun in real time.
    RUNTIME.lock().emit_control_plane(
        ControlPlaneMessageKind::Fault,
        node_id.0,
        observed_cycles,
        budget_cycles,
    );
}

static DEADLINE_OVERRUN_COUNT: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(0);

pub fn node_summary(vector: VectorAddress) -> Option<GraphNodeSummary> {
    RUNTIME.lock().node_summary(vector)
}

pub fn node_telemetry(vector: VectorAddress) -> Option<NodeTelemetry> {
    RUNTIME.lock().node_telemetry(vector)
}

pub fn edge_summary(edge_vector: EdgeVector) -> Option<GraphEdgeSummary> {
    RUNTIME.lock().edge_summary(edge_vector)
}

/// Current structural epoch of the runtime graph.  Increments on every
/// node/edge add or remove and is stable across pure reads, so a host
/// bridge can poll it to render only when the topology actually changed.
pub fn graph_epoch() -> u64 {
    RUNTIME.lock().graph_epoch()
}

/// All structural diff entries recorded after `since_epoch`, filled into `out`
/// in chronological order.  Returns `(total_matching, filled)`.
///
/// Call with `since_epoch = 0` to get all entries since boot.
/// Call with `since_epoch = graph_epoch()` at time T1, then re-call later
/// to see only the mutations that occurred between T1 and now.
pub fn graph_diff_since<const N: usize>(
    since_epoch: u64,
    out: &mut [GraphDiffEntry; N],
) -> (usize, usize) {
    RUNTIME.lock().graph_diff_since(since_epoch, out)
}

/// Monotonic count of all structural diff entries ever pushed to the ring
/// (wraps at u64::MAX; useful for detecting ring wrap-around).
pub fn diff_total() -> u64 {
    RUNTIME.lock().diff_total()
}

/// Register a reactive Subscribe pair.  Whenever a structural mutation
/// touches `observed` (register_node / register_edge / unregister_edge),
/// the runtime emits `SubscribeTriggered` for `subscriber`.  Idempotent.
pub fn register_subscribe(observed: NodeId, subscriber: NodeId) -> Result<(), RuntimeError> {
    RUNTIME.lock().register_subscribe_pair(observed, subscriber)
}

/// Remove a reactive Subscribe pair.  No-ops when the pair is not present.
/// Must be called during module unload to prevent dead entries accumulating
/// in the subscribe table (which is a fixed-size 64-slot pool).
pub fn unregister_subscribe(observed: NodeId, subscriber: NodeId) {
    RUNTIME.lock().unregister_subscribe_pair(observed, subscriber)
}

/// Current number of active subscribe pairs.  Compare against
/// `MAX_SUBSCRIBE_PAIRS` (64) to check headroom before bulk registration.
pub fn subscribe_pair_count() -> usize {
    RUNTIME.lock().subscribe_pair_count()
}

/// V2.15: Register a u8 property value for `node_id` used as the reactive signal
/// val when that node is the active Use-edge target of an observed node.
/// Returns false when the property table is full (MAX_NODE_PROPS_U8 = 16 slots).
pub fn register_node_prop_u8(node_id: NodeId, val: u8) -> bool {
    RUNTIME.lock().register_node_prop_u8(node_id, val)
}

/// V2.15: Return the NodeId of the first active Use-edge target from `source`,
/// or None if no Use edge exists. Useful for theme-variant graph queries.
pub fn active_use_target(source: NodeId) -> Option<NodeId> {
    RUNTIME.lock().active_use_target(source)
}

/// V2.15: Drain one pending runtime Signal from the signal queue.
/// Returns `(target_vector, signal)` or None when the queue is empty.
/// Primarily for test harnesses that need to verify reactive signal delivery.
pub fn drain_signal() -> Option<(VectorAddress, Signal)> {
    let mut rt = RUNTIME.lock();
    rt.signal_queue.pop().map(|rs| (rs.target, rs.signal))
}

/// Drain one pending runtime Signal from the high-priority control queue
/// (Control / Spawn / Terminate signals -- see `post_signal`).  Returns
/// `(target_vector, signal)` or None when the queue is empty.  Companion to
/// `drain_signal` for test harnesses: since control-class signals never land
/// in the normal `signal_queue`, verifying their delivery requires draining
/// this queue too.
pub fn drain_control_signal() -> Option<(VectorAddress, Signal)> {
    let mut rt = RUNTIME.lock();
    rt.control_signal_queue.pop().map(|rs| (rs.target, rs.signal))
}

/// Check whether a node with `id` is currently present in the live graph.
/// Used by the supervisor's `RuntimeGraphView` for rewrite-rule pattern
/// evaluation.
pub fn node_exists_by_id(id: NodeId) -> bool {
    RUNTIME.lock().node_exists_by_id(id)
}

/// Check whether a receptive edge of `kind` exists from `from` to `to`.
/// Used by the supervisor's `RuntimeGraphView` for rewrite-rule pattern
/// evaluation.
pub fn edge_exists_by_kind(
    from: NodeId,
    to: NodeId,
    kind: gos_cypher_mut::ReceptiveEdgeKind,
) -> bool {
    RUNTIME.lock().edge_exists_by_kind(from, to, kind)
}

/// Current monotonic tick counter.  Bumped by `pump()` on every dispatch
/// cycle.  Useful as the `tick` field in `AuditedMutation` when the caller
/// does not have a wall-clock source (e.g. bare-metal shell commands).
pub fn runtime_tick() -> u64 {
    RUNTIME.lock().tick
}

pub fn node_page<const N: usize>(
    offset: usize,
    out: &mut [GraphNodeSummary; N],
) -> (usize, usize) {
    RUNTIME.lock().node_page(offset, out)
}

pub fn edge_page_for_node<const N: usize>(
    node_vec: VectorAddress,
    offset: usize,
    out: &mut [GraphEdgeSummary; N],
) -> Result<(usize, usize), RuntimeError> {
    RUNTIME.lock().edge_page_for_node(node_vec, offset, out)
}

pub fn edge_page<const N: usize>(
    offset: usize,
    out: &mut [GraphEdgeSummary; N],
) -> (usize, usize) {
    RUNTIME.lock().edge_page(offset, out)
}

pub fn resolve_capability(namespace: &[u8], capability: &[u8]) -> Option<VectorAddress> {
    RUNTIME.lock().resolve_capability(namespace, capability)
}

/// Graph-attributed capability resolver — public wrapper around
/// `Runtime::resolve_capability_with_edge` so test fixtures (and
/// any in-tree caller that wants to bypass `CURRENT_DISPATCH` and
/// pass an explicit caller vector) can drive the same path the
/// kernel ABI uses on the IRQ-driven dispatch loop.
pub fn resolve_capability_with_edge(
    namespace: &[u8],
    capability: &[u8],
    caller: Option<VectorAddress>,
) -> Option<VectorAddress> {
    RUNTIME
        .lock()
        .resolve_capability_with_edge(namespace, capability, caller)
}

/// Register a conditional-route table for a node (LangGraph-style fan-out).
///
/// Call this after the node is registered (e.g. in a `register_hook`).
/// When the node's `on_event` returns `ExecStatus::Route`, the runtime
/// looks up `ctx.route_key` in this table and posts the original signal
/// to the matched `ConditionalRoute::target`.
pub fn register_node_routes(
    vector: VectorAddress,
    routes: &[ConditionalRoute],
) -> Result<(), RuntimeError> {
    RUNTIME.lock().register_node_routes(vector, routes)
}

pub fn enqueue_ready(node_id: NodeId) -> Result<(), RuntimeError> {
    RUNTIME.lock().enqueue_ready(node_id)
}

pub fn post_signal(target: VectorAddress, signal: Signal) -> Result<(), RuntimeError> {
    RUNTIME.lock().post_signal(target, signal)
}

/// ADR-019 §四 — see `GraphRuntime::post_posix_signal`'s doc comment.
pub fn post_posix_signal(target: VectorAddress, number: u8) -> Result<(), RuntimeError> {
    RUNTIME.lock().post_posix_signal(target, number)
}

/// ADR-019 §四 — see `GraphRuntime::sigaction_set`'s doc comment.
pub fn sigaction_set(node_id: NodeId, number: u8, disposition: SigDisposition) -> Result<(), RuntimeError> {
    RUNTIME.lock().sigaction_set(node_id, number, disposition)
}

/// ADR-019 §四 — see `GraphRuntime::sigaction_get`'s doc comment.
pub fn sigaction_get(node_id: NodeId, number: u8) -> Result<SigDisposition, RuntimeError> {
    RUNTIME.lock().sigaction_get(node_id, number)
}

/// ADR-019 §四 — see `GraphRuntime::sigprocmask`'s doc comment.
pub fn sigprocmask(node_id: NodeId, how: SigProcMaskHow, set: u64) -> Result<u64, RuntimeError> {
    RUNTIME.lock().sigprocmask(node_id, how, set)
}

// ══════════════════════════════════════════════════════════════════
// Phase J.3 — request-response RPC primitive
// ══════════════════════════════════════════════════════════════════
//
// Synchronous call-into-another-node, kernel-internal.  The caller
// invokes `rpc_invoke(target, request)`; the kernel dispatches the
// target's executor with a `Signal::Call { from: request }`; the
// target reads `rpc_request()` and writes its answer via
// `rpc_reply(value)`; after dispatch returns, the caller receives
// the response.
//
// One u64 in, one u64 out — the simplest complete primitive.
// Higher-level RPC schemes (pointer + length payloads, multi-word
// requests, async pipelines) all compose on top of this; the
// architectural commitment is just "synchronous bidirectional call
// between two graph nodes" which is the missing communication
// primitive in the H/I era.
//
// Nested RPCs are supported via save/restore of the slot — if a
// target node calls `rpc_invoke` to delegate to a deeper target,
// the outer slot is preserved.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RpcError {
    /// The target executor returned without calling `rpc_reply`.
    NoReply,
    /// Target lookup / dispatch errored — see RuntimeError variant.
    Runtime(RuntimeError),
    /// The target's dispatch ended in fault / terminate / other
    /// non-OK status.
    BadStatus,
}

#[derive(Debug, Clone, Copy)]
struct RpcSlot {
    request: u64,
    response: Option<u64>,
}

static RPC_SLOT: Mutex<Option<RpcSlot>> = Mutex::new(None);

/// Phase J.3.B — pointer-payload RPC slot.  Parallel to RPC_SLOT
/// (word path), but carries `(&[u8], &mut [u8])` for arbitrary-
/// sized byte-stream calls.  Pointers are stored as usize so the
/// struct is `Copy`; lifetime is bounded by the caller's stack
/// frame which holds the original buffers alive until rpc_invoke_buf
/// returns.
#[derive(Debug, Clone, Copy)]
struct RpcBufSlot {
    request_ptr: usize,
    request_len: usize,
    response_ptr: usize,
    response_cap: usize,
    response_len: Option<usize>,
}

static RPC_BUF_SLOT: Mutex<Option<RpcBufSlot>> = Mutex::new(None);

/// Phase L.8 — RPC counters.  Incremented on every rpc_invoke /
/// rpc_invoke_buf call regardless of success.  Read via
/// `rpc_call_count_word` / `rpc_call_count_buf`.  Useful for
/// SHOW STATS, BENCH validation, and ad-hoc load measurement.
static RPC_CALL_COUNT_WORD: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static RPC_CALL_COUNT_BUF: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn rpc_call_count_word() -> u64 {
    RPC_CALL_COUNT_WORD.load(core::sync::atomic::Ordering::Relaxed)
}

pub fn rpc_call_count_buf() -> u64 {
    RPC_CALL_COUNT_BUF.load(core::sync::atomic::Ordering::Relaxed)
}

/// Phase L.6 — internal RPC debug target.  Vector `0.0.0.0` is
/// reserved as a runtime-handled "echo" service: `rpc_invoke`
/// against it bypasses dispatch entirely and returns the request
/// word unchanged.  Useful for benchmarking the RPC plumbing,
/// validating end-to-end wiring from Cypher, and writing harness
/// tests without needing a target plugin.
pub const RPC_ECHO_VECTOR: VectorAddress = VectorAddress::new(0, 0, 0, 0);

/// Synchronously dispatch a u64 request to `target` and return its
/// u64 reply.  The target's executor must call `rpc_reply` from
/// within its `on_event` handler before returning, otherwise this
/// returns `Err(RpcError::NoReply)`.
///
/// Special case: `RPC_ECHO_VECTOR` (0.0.0.0) is a runtime-internal
/// echo — request is returned verbatim without going through
/// dispatch.  Useful for testing RPC plumbing.
pub fn rpc_invoke(target: VectorAddress, request: u64) -> Result<u64, RpcError> {
    RPC_CALL_COUNT_WORD.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    if target == RPC_ECHO_VECTOR {
        return Ok(request);
    }
    // Save the outer slot so a nested rpc_invoke from inside the
    // target's executor doesn't clobber this call's reply.
    let prev = RPC_SLOT.lock().take();
    *RPC_SLOT.lock() = Some(RpcSlot { request, response: None });

    let dispatch_result = route_signal(target, Signal::Call { from: request });

    let our_slot = RPC_SLOT.lock().take();
    // Restore the outer slot (if any) so the caller's reply can
    // continue to be written by an upstream executor.
    *RPC_SLOT.lock() = prev;

    let status = match dispatch_result {
        Ok(CellResult::Done) | Ok(CellResult::Yield) => Ok(()),
        Ok(_) => Err(RpcError::BadStatus),
        Err(e) => Err(RpcError::Runtime(e)),
    };
    status?;

    our_slot
        .and_then(|s| s.response)
        .ok_or(RpcError::NoReply)
}

/// Called from inside a target node's executor while servicing an
/// RPC.  Stores the reply word in the active RPC slot.  No-op when
/// not inside an RPC dispatch (so safe to call defensively).
pub fn rpc_reply(value: u64) {
    if let Some(slot) = RPC_SLOT.lock().as_mut() {
        slot.response = Some(value);
    }
}

/// Called from inside a target node's executor to retrieve the
/// incoming RPC request word.  Returns None when not inside an RPC
/// dispatch.
pub fn rpc_request() -> Option<u64> {
    RPC_SLOT.lock().as_ref().map(|s| s.request)
}

// ── Phase J.3.B — pointer-payload RPC ─────────────────────────────
//
// Word-sized rpc_invoke is the simplest possible primitive but
// limits payloads to 8 bytes.  J.3.B adds an arbitrary-byte-stream
// variant that carries a request slice in and writes the response
// into a caller-provided output buffer.
//
// Surface:
//   pub fn rpc_invoke_buf(target, payload: &[u8], response: &mut [u8])
//        -> Result<usize, RpcError>;
//
//   // Inside the target's executor:
//   pub fn rpc_payload_copy(out: &mut [u8]) -> usize;
//   pub fn rpc_payload_len() -> usize;
//   pub fn rpc_reply_buf(data: &[u8]) -> usize;  // returns bytes written
//
// Echo short-circuit: RPC_ECHO_VECTOR (0.0.0.0) copies the payload
// into the response buffer without going through dispatch.

pub fn rpc_invoke_buf(
    target: VectorAddress,
    payload: &[u8],
    response: &mut [u8],
) -> Result<usize, RpcError> {
    RPC_CALL_COUNT_BUF.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    if target == RPC_ECHO_VECTOR {
        let n = payload.len().min(response.len());
        response[..n].copy_from_slice(&payload[..n]);
        return Ok(n);
    }

    // Save outer slots so nested rpc_invoke_buf works.
    let prev_buf = RPC_BUF_SLOT.lock().take();
    let prev_word = RPC_SLOT.lock().take();
    *RPC_BUF_SLOT.lock() = Some(RpcBufSlot {
        request_ptr: payload.as_ptr() as usize,
        request_len: payload.len(),
        response_ptr: response.as_mut_ptr() as usize,
        response_cap: response.len(),
        response_len: None,
    });
    // Also stash the request length as the word so executors that
    // mix both paths can read either side.
    *RPC_SLOT.lock() = Some(RpcSlot { request: payload.len() as u64, response: None });

    let dispatch_result = route_signal(target, Signal::Call { from: payload.len() as u64 });

    let our_buf = RPC_BUF_SLOT.lock().take();
    *RPC_BUF_SLOT.lock() = prev_buf;
    let _ = RPC_SLOT.lock().take();
    *RPC_SLOT.lock() = prev_word;

    let status = match dispatch_result {
        Ok(CellResult::Done) | Ok(CellResult::Yield) => Ok(()),
        Ok(_) => Err(RpcError::BadStatus),
        Err(e) => Err(RpcError::Runtime(e)),
    };
    status?;

    our_buf
        .and_then(|s| s.response_len)
        .ok_or(RpcError::NoReply)
}

/// Called from inside a target executor during a buf-path RPC.
/// Copies the incoming payload into `out` and returns the number of
/// bytes copied (`min(payload_len, out.len())`).  Returns 0 when
/// not inside a buf-path RPC.
pub fn rpc_payload_copy(out: &mut [u8]) -> usize {
    let guard = RPC_BUF_SLOT.lock();
    let Some(slot) = guard.as_ref() else { return 0; };
    if slot.request_ptr == 0 {
        return 0;
    }
    let n = slot.request_len.min(out.len());
    // SAFETY: caller of rpc_invoke_buf holds the source buffer
    // alive until we return from route_signal.
    let src = unsafe {
        core::slice::from_raw_parts(slot.request_ptr as *const u8, slot.request_len)
    };
    out[..n].copy_from_slice(&src[..n]);
    n
}

/// Length of the incoming buf-path RPC payload.  Returns 0 outside
/// a buf-path RPC dispatch.
pub fn rpc_payload_len() -> usize {
    RPC_BUF_SLOT
        .lock()
        .as_ref()
        .map(|s| if s.request_ptr == 0 { 0 } else { s.request_len })
        .unwrap_or(0)
}

/// Write a response payload from inside a target executor.  Caps
/// at the caller-provided response_cap; returns the number of bytes
/// actually written.  No-op outside a buf-path RPC dispatch.
pub fn rpc_reply_buf(data: &[u8]) -> usize {
    let mut guard = RPC_BUF_SLOT.lock();
    let Some(slot) = guard.as_mut() else { return 0; };
    if slot.response_ptr == 0 {
        return 0;
    }
    let n = data.len().min(slot.response_cap);
    // SAFETY: caller of rpc_invoke_buf holds the response buffer
    // alive until we return.
    let dst = unsafe {
        core::slice::from_raw_parts_mut(slot.response_ptr as *mut u8, slot.response_cap)
    };
    dst[..n].copy_from_slice(&data[..n]);
    slot.response_len = Some(n);
    n
}

pub fn route_signal(target: VectorAddress, signal: Signal) -> Result<CellResult, RuntimeError> {
    SIGNAL_DISPATCH_COUNT.fetch_add(1, Ordering::Relaxed);
    let dispatch = {
        let mut runtime = RUNTIME.lock();
        runtime.prepare_signal_dispatch(target, signal)?
    };

    match dispatch.binding {
        NodeBinding::Legacy(ptr) => {
            let result = {
                let mutex = unsafe { legacy_cell_mutex(ptr) };
                let mut guard = mutex.lock();
                if matches!(signal, Signal::Spawn { .. }) && guard.state() == NodeState::Unregistered {
                    unsafe { guard.init(); }
                }
                guard.on_signal(signal)
            };

            {
                let mut runtime = RUNTIME.lock();
                runtime.finish_legacy_invocation(dispatch.slot, ptr);
            }

            Ok(result)
        }
        NodeBinding::Native(binding) => {
            let state_ptr = {
                let mut runtime = RUNTIME.lock();
                runtime.node_arena.page_ptr(dispatch.runtime_page)?
            };

            // Pre-encode the incoming signal so the node can read or replace it
            // via ctx.route_signal before returning ExecStatus::Route.
            let event_packet = signal_to_packet(signal);

            let mut ctx = ExecutorContext {
                abi: &KERNEL_ABI,
                node_id: dispatch.node_id,
                vector: dispatch.vector,
                state_ptr,
                state_len: 4096,
                instance_id: dispatch.instance_id,
                route_key: 0xFF,       // sentinel — no conditional route
                route_signal: event_packet, // default: forward the original signal
            };

            let mut initialized = binding.initialized;
            let mut status = ExecStatus::Done;
            let terminated = matches!(signal, Signal::Terminate);

            let caller_vec = set_current_dispatch(dispatch.vector);
            let started_at = pit_tick_count();
            // Phase B.4.4: bracket the native callback in a CR3
            // trampoline.  Currently a no-op when target root == live
            // CR3 (every builtin until ELF loader ships), but the
            // wiring + transition counter is in place.
            let _domain_guard = DomainGuard::enter(dispatch.instance_id);

            if !binding.initialized {
                if let Some(on_init) = binding.vtable.on_init {
                    status = unsafe { on_init(&mut ctx) };
                }
                if status != ExecStatus::Fault {
                    initialized = true;
                }
            }

            if status != ExecStatus::Fault {
                // L.4 — measure executor dispatch in RDTSC cycles.
                let deadline = RUNTIME.lock().deadline_for(dispatch.node_id);
                let t0 = unsafe { core::arch::x86_64::_rdtsc() };
                status = if terminated {
                    if let Some(on_teardown) = binding.vtable.on_teardown {
                        unsafe { on_teardown(&mut ctx) }
                    } else {
                        ExecStatus::Done
                    }
                } else if let Some(on_event) = binding.vtable.on_event {
                    let event = NodeEvent {
                        edge_id: EdgeId::ZERO,
                        source_node: NodeId::ZERO,
                        signal: event_packet,
                    };
                    unsafe { on_event(&mut ctx, &event) }
                } else {
                    ExecStatus::Done
                };
                let t1 = unsafe { core::arch::x86_64::_rdtsc() };
                if deadline > 0 {
                    let observed = t1.wrapping_sub(t0);
                    if observed > deadline {
                        record_deadline_overrun(dispatch.node_id, observed, deadline);
                    }
                }
            }

            drop(_domain_guard);
            restore_current_dispatch(caller_vec);
            charge_dispatch_ticks(dispatch.instance_id, started_at);

            // ── Conditional routing (LangGraph-style) ────────────────────────
            // When on_event returns Route:
            //   1. Look up ctx.route_key in the node's registered route table.
            //   2. Forward ctx.route_signal (default = original signal, but the
            //      node may have overwritten it for signal-transformation cases).
            if status == ExecStatus::Route {
                let route_key = ctx.route_key;
                let forwarded = packet_to_signal(ctx.route_signal);
                let maybe_target = {
                    let runtime = RUNTIME.lock();
                    if let Some(slot) = runtime.node_slot_by_vec(dispatch.vector) {
                        if let Some(record) = runtime.nodes[slot] {
                            let count = record.route_count as usize;
                            record.routes[..count]
                                .iter()
                                .find(|r| r.key == route_key)
                                .map(|r| r.target)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                };
                if let Some(target) = maybe_target {
                    let _ = RUNTIME.lock().post_signal(target, forwarded);
                }
            }

            {
                let mut runtime = RUNTIME.lock();
                runtime.finish_native_invocation(
                    dispatch.slot,
                    status,
                    initialized,
                    terminated,
                    dispatch.vector,
                    caller_vec,
                );
            }

            // Phase E.1: soft preemption.  If the supervisor flagged the
            // instance during this dispatch, re-enqueue it at the ready
            // queue tail so other instances get a turn before it runs
            // again.  Status is reported as Yield even if the callback
            // returned Done, so callers see "still has work to do".
            let preempted = !terminated
                && status != ExecStatus::Fault
                && scheduler_should_preempt(dispatch.instance_id);
            if preempted {
                scheduler_clear_preempt(dispatch.instance_id);
                let _ = RUNTIME.lock().enqueue_ready(dispatch.node_id);
                PREEMPT_COUNT.fetch_add(1, Ordering::Relaxed);
            }

            Ok(match (status, preempted) {
                (_, true) => CellResult::Yield,
                (ExecStatus::Done, _) | (ExecStatus::Route, _) => CellResult::Done,
                (ExecStatus::Yield, _) => CellResult::Yield,
                (ExecStatus::Fault, _) => CellResult::Fault("native executor fault"),
            })
        }
        NodeBinding::Unbound => Err(RuntimeError::NativeExecutorMissing),
    }
}

pub fn activate(target: VectorAddress) -> Result<CellResult, RuntimeError> {
    ACTIVATION_COUNT.fetch_add(1, Ordering::Relaxed);
    let dispatch = {
        let mut runtime = RUNTIME.lock();
        runtime.prepare_activation(target)?
    };

    match dispatch.binding {
        NodeBinding::Legacy(ptr) => {
            let result = {
                let mutex = unsafe { legacy_cell_mutex(ptr) };
                let mut guard = mutex.lock();
                guard.on_activate()
            };

            {
                let mut runtime = RUNTIME.lock();
                runtime.finish_legacy_invocation(dispatch.slot, ptr);
            }

            Ok(result)
        }
        NodeBinding::Native(binding) => {
            let state_ptr = {
                let mut runtime = RUNTIME.lock();
                runtime.node_arena.page_ptr(dispatch.runtime_page)?
            };
            let mut ctx = ExecutorContext {
                abi: &KERNEL_ABI,
                node_id: dispatch.node_id,
                vector: dispatch.vector,
                state_ptr,
                state_len: 4096,
                instance_id: dispatch.instance_id,
                route_key: 0xFF,
                route_signal: signal_to_packet(Signal::Spawn { payload: 0 }),
            };

            let mut initialized = binding.initialized;
            let mut status = ExecStatus::Done;

            let caller_vec = set_current_dispatch(dispatch.vector);
            let started_at = pit_tick_count();
            let _domain_guard = DomainGuard::enter(dispatch.instance_id);

            if !binding.initialized {
                if let Some(on_init) = binding.vtable.on_init {
                    status = unsafe { on_init(&mut ctx) };
                }
                if status != ExecStatus::Fault {
                    initialized = true;
                }
            }

            if status != ExecStatus::Fault {
                // L.4 — measure on_resume dispatch in RDTSC cycles.
                let deadline = RUNTIME.lock().deadline_for(dispatch.node_id);
                let t0 = unsafe { core::arch::x86_64::_rdtsc() };
                status = if let Some(on_resume) = binding.vtable.on_resume {
                    unsafe { on_resume(&mut ctx) }
                } else {
                    ExecStatus::Done
                };
                let t1 = unsafe { core::arch::x86_64::_rdtsc() };
                if deadline > 0 {
                    let observed = t1.wrapping_sub(t0);
                    if observed > deadline {
                        record_deadline_overrun(dispatch.node_id, observed, deadline);
                    }
                }
            }

            drop(_domain_guard);
            restore_current_dispatch(caller_vec);
            charge_dispatch_ticks(dispatch.instance_id, started_at);

            {
                let mut runtime = RUNTIME.lock();
                runtime.finish_native_invocation(
                    dispatch.slot,
                    status,
                    initialized,
                    false,
                    dispatch.vector,
                    caller_vec,
                );
            }

            // Phase E.1: soft preemption mirror of the route_signal path.
            let preempted = status != ExecStatus::Fault
                && scheduler_should_preempt(dispatch.instance_id);
            if preempted {
                scheduler_clear_preempt(dispatch.instance_id);
                let _ = RUNTIME.lock().enqueue_ready(dispatch.node_id);
                PREEMPT_COUNT.fetch_add(1, Ordering::Relaxed);
            }

            Ok(match (status, preempted) {
                (_, true) => CellResult::Yield,
                (ExecStatus::Done, _) | (ExecStatus::Route, _) => CellResult::Done,
                (ExecStatus::Yield, _) => CellResult::Yield,
                (ExecStatus::Fault, _) => CellResult::Fault("native executor fault"),
            })
        }
        NodeBinding::Unbound => Err(RuntimeError::NativeExecutorMissing),
    }
}

pub fn route_edge(edge_id: EdgeId, signal: Signal) -> Result<(), RuntimeError> {
    RUNTIME.lock().route_edge(edge_id, signal)
}

pub fn pump() {
    // Drain hardware IRQ pending bitmap before processing work items.
    // This is lock-free for the IRQ side and ensures every coalesced
    // interrupt gets one signal dispatch per pump pass.
    drain_irq_pending();

    // Hard cap: a tight signal-loop between two nodes can otherwise
    // pin the kernel inside this pump call.  4096 work items per
    // pump pass is generous (the steady-state queue depth is
    // typically <100) but bounds the worst case.  service_system_
    // cycle calls pump repeatedly, so this cap doesn't drop work —
    // it just gives the supervisor a chance to drain faults / apply
    // restart policy between batches.
    enum Dispatch {
        Activate(Result<VectorAddress, RuntimeError>),
        Signal(RuntimeSignal),
    }

    const MAX_WORK_ITEMS_PER_PUMP: u32 = 4096;
    let mut processed: u32 = 0;
    loop {
        // next_work_item() and node_vector() are both pure/non-recursive
        // reads against the same Runtime, so they share one lock
        // acquisition instead of two.
        let dispatch = {
            let mut runtime = RUNTIME.lock();
            match runtime.next_work_item() {
                Some(WorkItem::Ready(node_id)) => {
                    Some(Dispatch::Activate(runtime.node_vector(node_id)))
                }
                Some(WorkItem::Signal(signal)) => Some(Dispatch::Signal(signal)),
                None => None,
            }
        };

        let Some(dispatch) = dispatch else {
            break;
        };

        match dispatch {
            Dispatch::Activate(Ok(vector)) => {
                let _ = activate(vector);
            }
            Dispatch::Activate(Err(_)) => {}
            Dispatch::Signal(signal) => {
                let _ = route_signal(signal.target, signal.signal);
            }
        }
        processed = processed.wrapping_add(1);
        RUNTIME.lock().bump_tick();
        if processed >= MAX_WORK_ITEMS_PER_PUMP {
            break;
        }
    }
}

pub fn snapshot() -> GraphSnapshot {
    RUNTIME.lock().snapshot()
}

pub fn is_stable() -> bool {
    RUNTIME.lock().is_stable()
}

pub fn drain_control_plane() -> Option<ControlPlaneEnvelope> {
    RUNTIME.lock().drain_control_plane()
}

/// Phase J.2 — number of journal entries currently stored.  Stays
/// at the ring capacity (512) once it fills; lifetime_pushed gives
/// the unbounded total.
pub fn journal_len() -> usize {
    RUNTIME.lock().journal_len()
}

/// Phase J.2 — total envelopes the runtime has ever emitted, across
/// ring overwrites.  Useful for diagnostics and for the kernel's
/// `journal` shell command.
pub fn journal_lifetime() -> u64 {
    RUNTIME.lock().journal_lifetime()
}

/// Phase J.2 — read the i-th OLDEST currently-stored journal entry.
pub fn journal_envelope_at(i: usize) -> Option<ControlPlaneEnvelope> {
    RUNTIME.lock().journal_envelope_at(i)
}

/// Phase J.2 — serialize the journal (header + records) into the
/// caller's buffer.  Required size = HEADER_BYTES + len() * ENVELOPE_RECORD_BYTES.
pub fn journal_snapshot_into(out: &mut [u8]) -> Result<usize, gos_journal::JournalError> {
    RUNTIME.lock().journal_snapshot_into(out)
}

pub fn push_envelope(envelope: ControlPlaneEnvelope) {
    RUNTIME.lock().push_envelope(envelope)
}

pub fn current_tick() -> u64 {
    RUNTIME.lock().current_tick()
}

/// Phase H.1.x.4 — append an audited mutation envelope to the
/// audit ring.  The supervisor gate calls this AFTER pushing to the
/// general control-plane queue so subscribers that only care about
/// audited writes (shell `show mutations`, Phase I `k-scene`) don't
/// need to filter every Hello/Metric/NodeUpsert.
pub fn push_audit_envelope(envelope: ControlPlaneEnvelope) {
    AUDIT_RING.lock().push(envelope);
}

/// Snapshot the audit ring in newest-first order.  Returns the number
/// of entries copied into `out` (≤ `out.len()`, ≤ `AUDIT_RING_CAPACITY`).
pub fn snapshot_audit_ring(out: &mut [Option<ControlPlaneEnvelope>]) -> usize {
    AUDIT_RING.lock().snapshot(out)
}

/// Lifetime count of audited mutations pushed since boot (saturating).
pub fn audit_ring_total() -> u64 {
    AUDIT_RING.lock().wrote
}

pub fn last_state_delta(node_id: NodeId) -> Option<StateDelta> {
    RUNTIME.lock().last_state_delta(node_id)
}

pub fn drain_next_fault() -> Option<VectorAddress> {
    RUNTIME.lock().drain_next_fault()
}

/// Audit P1 #3 — drain a fault event with node-granular attribution
/// (callee + caller + terminal status).  Returns None when the queue
/// is empty.  Supervisor code should prefer this over the legacy
/// `drain_next_fault` to take advantage of caller-aware fault policy.
pub fn drain_next_fault_event() -> Option<FaultEvent> {
    RUNTIME.lock().drain_next_fault_event()
}

pub fn plugin_id_for_node(node_id: NodeId) -> Option<PluginId> {
    RUNTIME.lock().plugin_id_for_node(node_id)
}

pub fn edge_from_node(edge_id: EdgeId) -> Option<NodeId> {
    RUNTIME.lock().edge_from_node(edge_id)
}

/// L.12 — iterate every exported capability across all loaded
/// plugins; callback is `fn(plugin_id, plugin_name, &CapabilitySpec)`.
pub fn for_each_exported_capability<F>(f: F)
where
    F: FnMut(PluginId, &'static str, &CapabilitySpec),
{
    RUNTIME.lock().for_each_exported_capability(f)
}

pub fn plugin_id_for_vec(vector: VectorAddress) -> Option<PluginId> {
    RUNTIME.lock().plugin_id_for_vec(vector)
}

pub fn bind_instance(
    vector: VectorAddress,
    instance_id: NodeInstanceId,
) -> Result<(), RuntimeError> {
    RUNTIME.lock().bind_instance(vector, instance_id)
}

pub fn instance_id_for_vec(vector: VectorAddress) -> Option<NodeInstanceId> {
    RUNTIME.lock().instance_id_for_vec(vector)
}

pub fn bind_plugin_instance(plugin_id: PluginId, instance_id: NodeInstanceId) -> usize {
    RUNTIME.lock().bind_plugin_instance(plugin_id, instance_id)
}

pub fn enqueue_ready_for_plugin(plugin_id: PluginId) -> usize {
    RUNTIME.lock().enqueue_ready_for_plugin(plugin_id)
}

pub fn with_runtime<R>(f: impl FnOnce(&mut GraphRuntime) -> R) -> R {
    let mut runtime = RUNTIME.lock();
    f(&mut runtime)
}

/// Process-table page: return up to `N` `NodeProcSummary` entries starting
/// at `offset`, sorted by vector address.  Returns `(total_nodes, filled)`.
pub fn proc_page<const N: usize>(
    offset: usize,
    out: &mut [NodeProcSummary; N],
) -> (usize, usize) {
    RUNTIME.lock().proc_page(offset, out)
}

/// Total number of live nodes (process count).
pub fn proc_count() -> usize {
    RUNTIME.lock().proc_count()
}

/// Return `NodeProcSummary` for the node at `vec`, or `None` if not found.
pub fn proc_stat_for_vector(vec: VectorAddress) -> Option<NodeProcSummary> {
    RUNTIME.lock().proc_stat_for_vector(vec)
}

/// Return the signal trace ring for `vec` — up to `MAX_NODE_TRACE` most recent dispatches,
/// newest first.  Returns `(total_signals, entries_written)`.
pub fn node_trace_page(
    vec: VectorAddress,
    out: &mut [NodeTraceEntry; MAX_NODE_TRACE],
) -> Result<(u32, usize), RuntimeError> {
    RUNTIME.lock().node_trace_page(vec, out)
}

/// V2.25: Return the lifecycle event log for `vec` — up to `MAX_NODE_LOG` most recent
/// lifecycle transitions, newest first.  Returns `(total_events, entries_written)`.
pub fn node_log_page(
    vec: VectorAddress,
    out: &mut [NodeLogEntry; MAX_NODE_LOG],
) -> Result<(usize, usize), RuntimeError> {
    RUNTIME.lock().node_log_page(vec, out)
}

/// V2.26: Clear the lifecycle event log for `vec`.
/// Resets the ring to empty — subsequent node_log_page calls return 0 entries.
pub fn clear_node_log(vec: VectorAddress) -> Result<(), RuntimeError> {
    RUNTIME.lock().clear_node_log_inner(vec)
}

/// V2.27: Clear the signal trace ring for `vec`.
/// Resets the buffered trace history to empty — subsequent node_trace_page calls return 0 entries.
/// The cumulative signal_count used by `proc` is not affected.
pub fn clear_node_trace(vec: VectorAddress) -> Result<(), RuntimeError> {
    RUNTIME.lock().clear_node_trace_inner(vec)
}

/// V2.28: Reset the cumulative signal_count for `vec` to zero.
/// Subsequent `proc` and `stat` commands will show 0 for this node until the next dispatch.
/// The trace ring and lifecycle log are not affected.
pub fn reset_node_stat(vec: VectorAddress) -> Result<(), RuntimeError> {
    RUNTIME.lock().reset_node_stat_inner(vec)
}

/// V2.51: Snapshot the current node state into the structural diff ring.
/// Pushes a `GraphDiffKind::NodeCheckpoint` entry capturing the node's key,
/// signal_count, lifecycle, and edge_out_count.  Graph epoch is NOT bumped.
/// Returns a `NodeProcSummary` of the captured state, or `NodeNotFound`.
pub fn node_checkpoint(vec: VectorAddress) -> Result<NodeProcSummary, RuntimeError> {
    RUNTIME.lock().node_checkpoint_inner(vec)
}

/// V2.55: Set a u32 attribute on the node at `vector`.
/// The attribute slot is keyed by NodeId and stores arbitrary scalars
/// (palette colors, flags, counters).  Idempotent: re-setting overwrites.
/// Returns `Err(NodeNotFound)` if no node is at `vector`,
/// `Err(PropTableFull)` if all MAX_NODE_PROPS_U32 slots are exhausted.
pub fn node_attr_set(vec: VectorAddress, val: u32) -> Result<(), RuntimeError> {
    RUNTIME.lock().node_attr_set_inner(vec, val)
}

/// V2.55: Get the u32 attribute stored on the node at `vector`.
/// Returns `None` when the node does not exist or has no attribute set.
pub fn node_attr_get(vec: VectorAddress) -> Option<u32> {
    RUNTIME.lock().node_attr_get_inner(vec)
}

/// V2.55: Register a u32 attribute directly by NodeId (boot-time use).
/// Returns false when the table is full (MAX_NODE_PROPS_U32 slots).
pub fn register_node_prop_u32(node_id: NodeId, val: u32) -> bool {
    RUNTIME.lock().register_node_prop_u32(node_id, val)
}

/// V2.58: List all nodes that have a u32 attribute set.
/// Returns (vectors, values, count) — at most N entries, in table order.
pub fn node_attr_list<const N: usize>(
    out_vec: &mut [VectorAddress; N],
    out_val: &mut [u32; N],
) -> usize {
    RUNTIME.lock().node_attr_list_inner(out_vec, out_val)
}

/// V2.60: List all nodes that have a u8 attribute set.
/// Returns the number of entries written into `out_vec` / `out_val` (≤ N).
pub fn node_attr_list_u8<const N: usize>(
    out_vec: &mut [VectorAddress; N],
    out_val: &mut [u8; N],
) -> usize {
    RUNTIME.lock().node_attr_list_u8_inner(out_vec, out_val)
}

/// Count registered nodes whose vector address has the given `l4` domain byte.
pub fn node_count_for_l4(l4: u8) -> usize {
    RUNTIME.lock().node_count_for_l4(l4)
}

/// Return a page of `GraphNodeSummary` for nodes in the given l4 domain,
/// sorted by vector address.  Returns `(total_in_domain, filled)`.
pub fn node_page_l4<const N: usize>(
    l4: u8,
    offset: usize,
    out: &mut [GraphNodeSummary; N],
) -> (usize, usize) {
    RUNTIME.lock().node_page_l4(l4, offset, out)
}

/// Count of live nodes currently in the `Faulted` lifecycle state.
pub fn faulted_node_count() -> usize {
    RUNTIME.lock().faulted_node_count()
}

/// How many valid entries are in the structural diff ring (0–`MAX_DIFF_RING`).
pub fn diff_ring_fill() -> usize {
    RUNTIME.lock().diff_ring_fill()
}

/// Return a page of `PluginSummary` in discovery order.
/// Returns `(total_plugins, filled)`.
pub fn plugin_page<const N: usize>(offset: usize, out: &mut [PluginSummary; N]) -> (usize, usize) {
    RUNTIME.lock().plugin_page(offset, out)
}

/// Total number of registered (discovered) plugins.
pub fn plugin_count() -> usize {
    RUNTIME.lock().plugin_count()
}

/// Forcibly fault the node at `vector` — graph-OS `kill -9` for graph nodes.
/// Sets lifecycle to `NodeLifecycle::Faulted`, emits a StateDelta control-plane
/// event, and enqueues the vector on the fault queue for supervisor restart
/// handling.  Returns `Err(NodeNotFound)` when no node has that vector address.
pub fn fault_node(vector: VectorAddress) -> Result<(), RuntimeError> {
    RUNTIME.lock().fault_node(vector)
}

/// Resume a node at `vector` — graph-OS `systemctl restart` for faulted or
/// suspended nodes.  Sets lifecycle to `NodeLifecycle::Ready` and emits a
/// StateDelta control-plane event.  Does not bump `graph_epoch` or touch the
/// fault queue.  Returns `Err(NodeNotFound)` when no node has that vector address.
pub fn resume_node(vector: VectorAddress) -> Result<(), RuntimeError> {
    RUNTIME.lock().resume_node(vector)
}

/// A non-consuming peek at one ready-queue entry.
#[derive(Clone, Copy)]
pub struct ReadyQueueEntry {
    pub node_id: NodeId,
    /// Resolved vector address (zero if node not found).
    pub vector: VectorAddress,
    pub node_key: &'static str,
}

/// A non-consuming peek at one signal-queue entry.
#[derive(Clone, Copy)]
pub struct SignalQueueEntry {
    pub target: VectorAddress,
    /// Human-readable signal type tag.
    pub kind: &'static str,
    pub target_key: &'static str,
    /// True if this entry came from the high-priority control queue.
    pub is_control: bool,
}

/// Peek at up to `out.len()` entries from the ready queue (oldest first).
/// Returns the number written.
pub fn peek_ready_queue(out: &mut [ReadyQueueEntry]) -> usize {
    let runtime = RUNTIME.lock();
    let mut ids = [NodeId::ZERO; MAX_READY_QUEUE];
    let n = runtime.ready_queue.peek(&mut ids[..out.len()]);
    for i in 0..n {
        let node_id = ids[i];
        let (vector, key) = runtime.node_slot_by_id(node_id)
            .and_then(|slot| runtime.nodes[slot])
            .map(|r| (r.vector, r.spec.local_node_key))
            .unwrap_or((VectorAddress::new(0, 0, 0, 0), "?"));
        out[i] = ReadyQueueEntry { node_id, vector, node_key: key };
    }
    n
}

/// Peek at up to `out.len()` entries from the signal queues (control first, then normal).
/// Returns the number written.
pub fn peek_signal_queue(out: &mut [SignalQueueEntry]) -> usize {
    let runtime = RUNTIME.lock();
    let mut signals = [RuntimeSignal {
        target: VectorAddress::new(0, 0, 0, 0),
        signal: Signal::Terminate,
    }; MAX_CONTROL_SIGNAL_QUEUE];

    let mut written = 0usize;
    // Control queue first
    let ctrl_n = runtime.control_signal_queue.peek(&mut signals[..out.len().min(MAX_CONTROL_SIGNAL_QUEUE)]);
    for i in 0..ctrl_n {
        if written >= out.len() { break; }
        let rs = signals[i];
        let key = runtime.node_slot_by_vec(rs.target)
            .and_then(|s| runtime.nodes[s])
            .map(|r| r.spec.local_node_key)
            .unwrap_or("?");
        out[written] = SignalQueueEntry {
            target: rs.target,
            kind: signal_kind_str(rs.signal),
            target_key: key,
            is_control: true,
        };
        written += 1;
    }
    // Normal signal queue
    let mut norm_signals = [RuntimeSignal {
        target: VectorAddress::new(0, 0, 0, 0),
        signal: Signal::Terminate,
    }; MAX_SIGNAL_QUEUE];
    let remain = out.len().saturating_sub(written);
    let norm_n = runtime.signal_queue.peek(&mut norm_signals[..remain.min(MAX_SIGNAL_QUEUE)]);
    for i in 0..norm_n {
        if written >= out.len() { break; }
        let rs = norm_signals[i];
        let key = runtime.node_slot_by_vec(rs.target)
            .and_then(|s| runtime.nodes[s])
            .map(|r| r.spec.local_node_key)
            .unwrap_or("?");
        out[written] = SignalQueueEntry {
            target: rs.target,
            kind: signal_kind_str(rs.signal),
            target_key: key,
            is_control: false,
        };
        written += 1;
    }
    written
}

fn signal_kind_str(s: Signal) -> &'static str {
    match s {
        Signal::Call { .. }      => "Call",
        Signal::Spawn { .. }     => "Spawn",
        Signal::Interrupt { .. } => "Interrupt",
        Signal::Data { .. }      => "Data",
        Signal::Control { .. }   => "Control",
        Signal::Terminate        => "Terminate",
        Signal::Posix { .. }     => "Posix",
    }
}

pub fn bootstrap_context(payload: u64) -> BootContext {
    BootContext::new(payload)
}

/// V2.28: compile-time capacity limits exposed as a typed struct.
/// Analogous to `getrlimit` / `sysctl` on Linux — operators can query
/// the maximum node, edge, and plugin counts without reading source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeCapacity {
    pub max_nodes: usize,
    pub max_edges: usize,
    pub max_plugins: usize,
    pub max_ready_queue: usize,
    pub max_signal_queue: usize,
    pub max_fault_queue: usize,
    pub max_diff_ring: usize,
    pub max_node_trace: usize,
    pub max_node_log: usize,
    pub max_subscribe_pairs: usize,
    pub abi_major: u8,
    pub abi_minor: u8,
    pub abi_patch: u16,
    pub protocol_version: u16,
}

/// Return the compile-time capacity limits of this GOS runtime instance.
/// This is a pure constant read — no lock, no allocation.
pub fn runtime_capacity() -> RuntimeCapacity {
    RuntimeCapacity {
        max_nodes: MAX_NODES,
        max_edges: MAX_EDGES,
        max_plugins: MAX_PLUGINS,
        max_ready_queue: MAX_READY_QUEUE,
        max_signal_queue: MAX_SIGNAL_QUEUE,
        max_fault_queue: MAX_FAULT_QUEUE,
        max_diff_ring: MAX_DIFF_RING,
        max_node_trace: MAX_NODE_TRACE,
        max_node_log: MAX_NODE_LOG,
        max_subscribe_pairs: MAX_SUBSCRIBE_PAIRS,
        abi_major: gos_protocol::GOS_ABI_MAJOR,
        abi_minor: gos_protocol::GOS_ABI_MINOR,
        abi_patch: gos_protocol::GOS_ABI_PATCH,
        protocol_version: CONTROL_PLANE_PROTOCOL_VERSION,
    }
}

// ── Hardware IRQ → Graph routing table (lock-free) ───────────────────────────
//
// Every IRQ vector (0–255) maps to a target VectorAddress in the graph.
// Plugins register their target with `subscribe_irq(vector, node_vec)` at boot
// (before interrupts are enabled).
//
// Design invariants:
//   - At most ONE subscriber per IRQ vector.
//   - Subscriptions are write-once at boot; reads are lock-free.
//   - `post_irq_signal` for Interrupt signals touches zero spinlocks:
//       1. AtomicU64 load of IRQ_TARGETS[vector]  (single cache-line read)
//       2. AtomicU32 fetch_add into IRQ_COUNTS     (single RMW op)
//       3. AtomicU64 fetch_or into IRQ_PENDING     (single RMW op)
//   - Interrupts that arrive before the drain share one dispatch, but none
//     are lost: the node collects the exact number with `take_irq_count`.
//     The bitmap is drained by drain_irq_pending() at the top of every pump().
//   - Non-Interrupt signals fall back to the runtime lock (currently unused
//     in hardware paths but kept for future extensibility).

/// Maximum number of distinct IRQ vectors that may be subscribed.
pub const MAX_IRQ_VECTORS: usize = 256;

// Packed target table.  Stores `target.as_u64()` or 0 (inactive).
// Valid targets always have KERNEL_BASE (0xFFFF_8000_0000_0000) set,
// so 0 is a safe "no subscriber" sentinel.
static IRQ_TARGETS: [AtomicU64; MAX_IRQ_VECTORS] = {
    const ZERO: AtomicU64 = AtomicU64::new(0);
    [ZERO; MAX_IRQ_VECTORS]
};

// 256-bit pending bitmap: bit N = IRQ vector N is pending dispatch.
// 4 × 64-bit words covers all 256 hardware vectors.
static IRQ_PENDING: [AtomicU64; 4] = {
    const ZERO: AtomicU64 = AtomicU64::new(0);
    [ZERO; 4]
};

// Interrupts per vector not yet collected by `take_irq_count`.
static IRQ_COUNTS: [AtomicU32; MAX_IRQ_VECTORS] = [const { AtomicU32::new(0) }; MAX_IRQ_VECTORS];

// Top halves, stored as `fn()` addresses; 0 = none.
static IRQ_TOP_HALVES: [AtomicUsize; MAX_IRQ_VECTORS] =
    [const { AtomicUsize::new(0) }; MAX_IRQ_VECTORS];

/// Total IRQs coalesced (set a bit that was already set = backlog under load).
/// They share a dispatch; the count per vector stays exact.
static IRQ_COALESCED_COUNT: AtomicU64 = AtomicU64::new(0);

pub fn irq_coalesced_count() -> u64 {
    IRQ_COALESCED_COUNT.load(Ordering::Relaxed)
}

// ── V2.1: MutationDispatcher wired to GraphRuntime ───────────────────────────

impl gos_cypher_mut::MutationDispatcher for GraphRuntime {
    fn lookup_node(&self, id: NodeId) -> bool {
        self.node_slot_by_id(id).is_some()
    }

    fn add_edge(
        &mut self,
        from: NodeId,
        to: NodeId,
        kind: gos_cypher_mut::ReceptiveEdgeKind,
    ) -> Result<EdgeId, u32> {
        let (edge_type, edge_key) = match kind {
            gos_cypher_mut::ReceptiveEdgeKind::Mount  => (RuntimeEdgeType::Mount,  "cypher.Mount"),
            gos_cypher_mut::ReceptiveEdgeKind::Use    => (RuntimeEdgeType::Use,    "cypher.Use"),
            gos_cypher_mut::ReceptiveEdgeKind::Depend => (RuntimeEdgeType::Depend, "manifest.depend"),
            gos_cypher_mut::ReceptiveEdgeKind::Link   => (RuntimeEdgeType::Link,   "cypher.Link"),
            gos_cypher_mut::ReceptiveEdgeKind::Call   => (RuntimeEdgeType::Call,   "cypher.Call"),
        };
        let edge_id = gos_protocol::derive_edge_id(from, to, edge_key);
        let spec = EdgeSpec {
            edge_id,
            from_node: from,
            to_node: to,
            edge_type,
            weight: 1.0,
            acl_mask: 0,
            route_policy: RoutePolicy::Direct,
            capability_namespace: None,
            capability_binding: None,
            vector_ref: None,
        };
        self.register_edge(spec).map_err(|_| 1u32)
    }

    fn remove_edge(&mut self, id: EdgeId) -> Result<EdgeId, u32> {
        self.unregister_edge(id).map(|_| id).map_err(|_| 2u32)
    }

    fn rebind_use(&mut self, from: NodeId, new_target: NodeId) -> Result<EdgeId, u32> {
        // Remove the existing exclusive Use edge originating from `from`, if any.
        let old_id = self
            .edges
            .iter()
            .filter_map(|slot| *slot)
            .find(|rec| {
                rec.spec.from_node == from && rec.spec.edge_type == RuntimeEdgeType::Use
            })
            .map(|rec| rec.spec.edge_id);
        if let Some(old_id) = old_id {
            self.unregister_edge(old_id).map_err(|_| 3u32)?;
        }
        let edge_id = gos_protocol::derive_edge_id(from, new_target, "cypher.Use");
        let spec = EdgeSpec {
            edge_id,
            from_node: from,
            to_node: new_target,
            edge_type: RuntimeEdgeType::Use,
            weight: 1.0,
            acl_mask: 0,
            route_policy: RoutePolicy::Direct,
            capability_namespace: None,
            capability_binding: None,
            vector_ref: None,
        };
        self.register_edge(spec).map_err(|_| 4u32)
    }

    fn create_node(
        &mut self,
        node_type: RuntimeNodeType,
        entry_policy: EntryPolicy,
        executor_id: ExecutorId,
    ) -> Result<NodeId, u32> {
        self.create_provisional_node_locked(node_type, entry_policy, executor_id)
            .map(|(id, _vector)| id)
            .map_err(dispatcher_error_for)
    }
}

/// Apply a Cypher mutation against the live runtime graph.
///
/// This is the V2.1 write path: every `CREATE EDGE`, `DELETE EDGE`, and
/// `REBIND USE` issued by the Cypher shell or AI bridge flows through here.
/// The mutation is validated by `gos-cypher-mut::apply_mutation` before
/// any runtime state is touched.
///
/// On success the mutation is wrapped in an `AuditedMutation` (stamped with
/// `source` and the current runtime tick) and emitted as a `MutationAudit`
/// control-plane envelope, making it visible to the journal and the shell's
/// live telemetry stream.  The caller receives the `AuditedMutation` back so
/// it can additionally write it to the journal ring if desired.
///
/// `source` is a 16-byte attestation tag identifying the initiator:
/// `b"K_SHELL\0\0\0\0\0\0\0\0\0"` for direct shell entry,
/// `b"K_AI\0\0\0\0\0\0\0\0\0\0\0\0"` for AI bridge mutations.
pub fn apply_cypher_mutation(
    mutation: gos_cypher_mut::CypherMutation,
    source: [u8; 16],
) -> Result<gos_cypher_mut::AuditedMutation, gos_cypher_mut::MutationError> {
    let mut rt = RUNTIME.lock();
    let tick = rt.tick;
    gos_cypher_mut::apply_mutation(&mut *rt, mutation)?;
    let audited = gos_cypher_mut::AuditedMutation { mutation, source, tick };
    let env = audited.to_envelope();
    rt.emit_control_plane(env.kind, env.subject, env.arg0, env.arg1);
    Ok(audited)
}

/// Emit a `CausalOverflow` control-plane event when the cycle iteration cap
/// is hit.  Called by `gos_supervisor::service_system_cycle` instead of
/// silently truncating.  The shell `where` view and serial logs can surface
/// this to help diagnose deep causal chains or livelock candidates.
pub fn notify_causal_overflow(depth: u32) {
    RUNTIME
        .lock()
        .emit_control_plane(ControlPlaneMessageKind::CausalOverflow, [0u8; 16], depth as u64, 0);
}

/// Emit a `RuleApplied` control-plane event after a rewrite rule fires.
/// `label` identifies the rule (e.g. b"K_REWRITE_RULE0\0"); `rule_idx` is
/// the zero-based index in the `RewriteEngine`; `epoch_after` is the graph
/// epoch immediately after the mutation so the shell can correlate telemetry.
pub fn emit_rule_applied(label: [u8; 16], rule_idx: u32, epoch_after: u64) {
    RUNTIME
        .lock()
        .emit_control_plane(ControlPlaneMessageKind::RuleApplied, label, rule_idx as u64, epoch_after);
}

/// V2.31: BFS shortest-path search from `from` to `to` across the live edge graph.
///
/// Returns `(path, length)` where `path[0..length]` is the ordered hop sequence
/// (both endpoints included).  `length == 0` = no path or a node not found.
/// `length == 1` = trivial self-path (`from == to`).
///
/// Analogous to `traceroute` / `pathping` — exposes graph connectivity through
/// the shell surface without needing a separate query language.
pub fn find_graph_path<const N: usize>(
    from: VectorAddress,
    to: VectorAddress,
) -> ([VectorAddress; N], usize) {
    RUNTIME.lock().find_graph_path_inner(from, to)
}

/// V2.32: Directed cycle detection — finds the first cycle in the live graph via
/// iterative DFS with 3-color marking (WHITE/GRAY/BLACK), analogous to
/// `tsort` detecting circular dependencies or `cargo`'s dependency-cycle error.
///
/// Returns `(path, length)` where `path[0..length]` forms a closed walk:
/// `path[0] == path[length-1]` is the node at which the back edge closes the cycle.
/// `length == 0` means the graph is acyclic (a DAG).
///
/// Cap N at 32 for typical shell use.  The cycle will be truncated to N nodes
/// but detection remains accurate — `is_cyclic()` is the canonical "any cycle?"
/// query and is cheaper to call for that purpose alone.
pub fn find_graph_cycle<const N: usize>() -> ([VectorAddress; N], usize) {
    RUNTIME.lock().find_graph_cycle_inner()
}

/// Returns `true` if the live graph contains at least one directed cycle.
///
/// Cheaper than `find_graph_cycle` when you only need the boolean — it uses
/// a cycle path buffer of length 2 so no extra stack cost beyond the DFS
/// working arrays.  Analogous to `tsort … && echo "dag" || echo "cyclic"`.
pub fn is_cyclic() -> bool {
    RUNTIME.lock().is_cyclic_inner()
}

/// Register a node vector as the handler for a particular IRQ number.
///
/// Must be called before `x86_64::instructions::interrupts::enable()`.
/// Overwrites any existing subscription for that vector (last write wins).
pub fn subscribe_irq(vector: u8, target: VectorAddress) {
    IRQ_TARGETS[vector as usize].store(target.as_u64(), Ordering::Release);
}

/// Attach a top half to an IRQ vector: code that runs inside the interrupt,
/// before the subscribed node is signalled.  Use it only for work that cannot
/// wait for the next pump, such as emptying a one-byte device buffer.
///
/// `handler` interrupts arbitrary kernel code.  It must not take a lock,
/// allocate, or touch node state; it may use atomics and port I/O.  The graph
/// relationship stays with `subscribe_irq`: all interpretation of the data
/// belongs in the subscribed node.
pub fn set_irq_top_half(vector: u8, handler: fn()) {
    IRQ_TOP_HALVES[vector as usize].store(handler as usize, Ordering::Release);
}

/// Called by k-idt in interrupt context, before `post_irq_signal`.
pub fn run_irq_top_half(vector: u8) {
    let raw = IRQ_TOP_HALVES[vector as usize].load(Ordering::Acquire);
    if raw != 0 {
        // SAFETY: only ever written from a `fn()` in `set_irq_top_half`.
        let handler: fn() = unsafe { core::mem::transmute(raw) };
        handler();
    }
}

/// Number of interrupts on `vector` since the last call.  May be 0: an
/// interrupt that lands between the drain and the dispatch is collected early,
/// and its own dispatch then finds nothing left.
pub fn take_irq_count(vector: u8) -> u32 {
    IRQ_COUNTS[vector as usize].swap(0, Ordering::AcqRel)
}

/// Post a hardware IRQ signal into the graph signal queue.
///
/// Called by `gos_trap_normalizer` (in `k-idt`) on every hardware interrupt.
/// For `Signal::Interrupt` (the common case) this is entirely lock-free:
/// one atomic load + two atomic updates.  Dispatch happens in the next
/// `pump()` call via `drain_irq_pending()`.
///
/// If no subscriber is registered for the vector, the signal is silently
/// dropped (the IRQ has been acknowledged at the hardware level already).
pub fn post_irq_signal(vector: u8, signal: Signal) {
    let raw = IRQ_TARGETS[vector as usize].load(Ordering::Acquire);
    if raw == 0 {
        return; // no subscriber
    }

    match signal {
        Signal::Interrupt { .. } => {
            // Lock-free fast path: count it, then set the pending bit.
            IRQ_COUNTS[vector as usize].fetch_add(1, Ordering::AcqRel);
            let word = (vector / 64) as usize;
            let bit = 1u64 << (vector % 64);
            let prev = IRQ_PENDING[word].fetch_or(bit, Ordering::Release);
            if prev & bit != 0 {
                // Bit was already set — another IRQ arrived before drain.
                IRQ_COALESCED_COUNT.fetch_add(1, Ordering::Relaxed);
            }
        }
        _ => {
            // Slow path for non-Interrupt signals (rare / future use).
            let target = VectorAddress::from_u64(raw);
            let _ = RUNTIME.lock().post_signal(target, signal);
        }
    }
}

/// Whether an interrupt is waiting for the next `pump()`.
pub fn irq_pending() -> bool {
    IRQ_PENDING.iter().any(|word| word.load(Ordering::Acquire) != 0)
}

/// Drain all pending IRQ bits and inject them into the runtime signal queue.
///
/// Called at the top of `pump()` so each IRQ gets exactly one dispatch per
/// pump pass, regardless of how many times the hardware fired while the
/// previous pump was running.
fn drain_irq_pending() {
    for word_idx in 0..4usize {
        let word = IRQ_PENDING[word_idx].swap(0, Ordering::AcqRel);
        if word == 0 {
            continue;
        }
        let mut bits = word;
        while bits != 0 {
            let bit_pos = bits.trailing_zeros() as u8;
            bits &= bits.wrapping_sub(1); // clear lowest set bit
            let vector = word_idx as u8 * 64 + bit_pos;
            let raw = IRQ_TARGETS[vector as usize].load(Ordering::Acquire);
            if raw != 0 {
                let target = VectorAddress::from_u64(raw);
                let _ = RUNTIME.lock().post_signal(target, Signal::Interrupt { irq: vector });
            }
        }
    }
}

// ============================================================================
// Phase H.1.x.1 — Cypher mutation primitives wired into the runtime edge
// table.  Exposed as a `MutationDispatcher` impl so the supervisor's
// H.1.x.2 gate can compose on top (degraded-module check, domain
// boundary check, audit envelope stamping).  Callers that don't need
// the supervisor gate (tests, boot-time fixtures) can drive the
// dispatcher directly via `apply_edge_mutation`.
//
// Invariants:
//   * Every successful mutation bumps `GRAPH_GENERATION` exactly once.
//   * EdgeId derivation is deterministic on (from, to, edge_kind), so a
//     subsequent RemoveEdge can re-derive without round-tripping.
//   * register_edge already emits ControlPlaneMessageKind::EdgeUpsert,
//     so subscribers see the change without us double-emitting here.
// ============================================================================

/// Monotonic graph generation; bumped on every successful edge mutation.
/// `k-scene` polls this in its render loop to decide whether to rebuild
/// instance buffers.
pub fn graph_generation() -> u64 {
    GRAPH_GENERATION.load(Ordering::Acquire)
}

fn edge_key_for(kind: ReceptiveEdgeKind) -> &'static str {
    match kind {
        ReceptiveEdgeKind::Mount => MUTATION_MOUNT_EDGE_KEY,
        ReceptiveEdgeKind::Use => MUTATION_USE_EDGE_KEY,
        ReceptiveEdgeKind::Depend => MUTATION_DEPEND_EDGE_KEY,
        ReceptiveEdgeKind::Link => MUTATION_LINK_EDGE_KEY,
        ReceptiveEdgeKind::Call => MUTATION_CALL_EDGE_KEY,
    }
}

fn runtime_edge_type_for(kind: ReceptiveEdgeKind) -> RuntimeEdgeType {
    match kind {
        ReceptiveEdgeKind::Mount => RuntimeEdgeType::Mount,
        ReceptiveEdgeKind::Use => RuntimeEdgeType::Use,
        ReceptiveEdgeKind::Depend => RuntimeEdgeType::Depend,
        ReceptiveEdgeKind::Link => RuntimeEdgeType::Link,
        ReceptiveEdgeKind::Call => RuntimeEdgeType::Call,
    }
}

fn dispatcher_error_for(err: RuntimeError) -> u32 {
    // Stable u32 tags; supervisor surfaces these via
    // MutationError::DispatcherRejected without losing the original
    // classification.
    match err {
        RuntimeError::EdgeTableFull => 1,
        RuntimeError::EdgeNotFound => 2,
        RuntimeError::NodeArenaFull => 3,
        RuntimeError::NodeNotFound => 4,
        RuntimeError::PluginNotFound => 5,
        RuntimeError::PluginTableFull => 6,
        RuntimeError::NodeTableFull => 7,
        RuntimeError::ReadyQueueFull => 8,
        RuntimeError::SignalQueueFull => 9,
        RuntimeError::ControlPlaneQueueFull => 10,
        RuntimeError::LegacyCellMissing => 11,
        RuntimeError::NativeExecutorMissing => 12,
        RuntimeError::Fault(_) => 13,
        RuntimeError::SubscribeTableFull => 14,
        RuntimeError::PropTableFull => 15,
    }
}

/// Zero-size dispatcher that drives the live RUNTIME singleton.  Pass
/// `&mut RuntimeDispatcher` to `gos_cypher_mut::apply_mutation` to
/// execute mutations against the actual runtime edge table.
pub struct RuntimeDispatcher;

impl MutationDispatcher for RuntimeDispatcher {
    fn lookup_node(&self, id: NodeId) -> bool {
        RUNTIME.lock().node_slot_by_id(id).is_some()
    }

    fn add_edge(
        &mut self,
        from: NodeId,
        to: NodeId,
        kind: ReceptiveEdgeKind,
    ) -> Result<EdgeId, u32> {
        // `Use` carries the ADR-001 exclusivity invariant (exactly one Use
        // edge per source node). A Cypher `MERGE ... -[:USE]->` lowers to
        // `add_edge(.., Use)`, which must take the same atomic
        // remove-old/insert-new path as `rebind_use` — a bare `register_edge`
        // here could leave two Use edges from `from`.
        if matches!(kind, ReceptiveEdgeKind::Use) {
            return self.rebind_use(from, to);
        }
        let edge_id = derive_edge_id(from, to, edge_key_for(kind));
        let spec = EdgeSpec {
            edge_id,
            from_node: from,
            to_node: to,
            edge_type: runtime_edge_type_for(kind),
            weight: 1.0,
            acl_mask: u64::MAX,
            route_policy: RoutePolicy::Direct,
            capability_namespace: None,
            capability_binding: None,
            vector_ref: None,
        };
        let id = RUNTIME
            .lock()
            .register_edge(spec)
            .map_err(dispatcher_error_for)?;
        GRAPH_GENERATION.fetch_add(1, Ordering::AcqRel);
        Ok(id)
    }

    fn remove_edge(&mut self, id: EdgeId) -> Result<EdgeId, u32> {
        RUNTIME
            .lock()
            .unregister_edge(id)
            .map_err(dispatcher_error_for)?;
        GRAPH_GENERATION.fetch_add(1, Ordering::AcqRel);
        Ok(id)
    }

    fn rebind_use(&mut self, from: NodeId, new_target: NodeId) -> Result<EdgeId, u32> {
        // Atomic single-epoch rebind (ADR-004 §2.2): removes any existing
        // Use edge sourced at `from` and inserts the new one under one
        // `graph_epoch` bump, so no reader observes `from` holding zero or
        // two Use edges mid-rebind.
        let id = RUNTIME
            .lock()
            .rebind_exclusive_use_keyed(from, new_target, MUTATION_USE_EDGE_KEY)
            .map_err(dispatcher_error_for)?;
        GRAPH_GENERATION.fetch_add(1, Ordering::AcqRel);
        Ok(id)
    }

    /// `CREATE (n:Label {props})` for an unbound node pattern (ADR-005
    /// option A, V2.5e) — allocates a fresh provisional node via
    /// [`create_provisional_node`]. `Label`/`{props}` storage is left for a
    /// follow-up step; the caller gets the new `NodeId` back so a
    /// same-statement edge-add can reference it.
    fn create_node(
        &mut self,
        node_type: RuntimeNodeType,
        entry_policy: EntryPolicy,
        executor_id: ExecutorId,
    ) -> Result<NodeId, u32> {
        create_provisional_node(node_type, entry_policy, executor_id)
            .map(|(id, _vector)| id)
            .map_err(dispatcher_error_for)
    }
}

/// Public convenience entry point: validate + dispatch an edge-scoped
/// `CypherMutation` against the live runtime edge table, returning the
/// affected `EdgeId` directly.  H.1.x.2 supervisor wraps this with policy
/// gating; tests and boot fixtures can call directly.
///
/// Scoped to `AddEdge` / `RemoveEdge` / `RebindUse` — [`CypherMutation::CreateNode`]
/// has no `EdgeId` to return, so it goes through
/// [`gos_cypher_mut::apply_mutation`] directly (see `RuntimeDispatcher::create_node`)
/// rather than this entry point. This duplicates `apply_mutation`'s
/// validate-then-dispatch shape instead of calling it, because
/// `apply_mutation` returns `Option<NodeId>` (to also cover `CreateNode`)
/// and would discard the `EdgeId` this function exists to surface.
pub fn apply_edge_mutation(mutation: CypherMutation) -> Result<EdgeId, MutationError> {
    let mut dispatcher = RuntimeDispatcher;
    gos_cypher_mut::pre_validate(&mutation)?;
    match mutation {
        CypherMutation::AddEdge { from, to, edge_kind } => {
            if !dispatcher.lookup_node(from) {
                return Err(MutationError::UnknownEndpoint(from));
            }
            if !dispatcher.lookup_node(to) {
                return Err(MutationError::UnknownEndpoint(to));
            }
            dispatcher
                .add_edge(from, to, edge_kind)
                .map_err(MutationError::DispatcherRejected)
        }
        CypherMutation::RemoveEdge { edge_id } => dispatcher
            .remove_edge(edge_id)
            .map_err(MutationError::DispatcherRejected),
        CypherMutation::RebindUse { from, new_target } => {
            if !dispatcher.lookup_node(from) {
                return Err(MutationError::UnknownEndpoint(from));
            }
            if !dispatcher.lookup_node(new_target) {
                return Err(MutationError::UnknownEndpoint(new_target));
            }
            dispatcher
                .rebind_use(from, new_target)
                .map_err(MutationError::DispatcherRejected)
        }
        CypherMutation::CreateNode { .. } => Err(MutationError::UnsupportedMutation),
    }
}
