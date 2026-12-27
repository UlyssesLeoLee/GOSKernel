#![no_std]

#[cfg(feature = "analytics")]
mod analytics;
#[cfg(not(feature = "analytics"))]
mod analytics {
    use super::{print_str, ConsoleSink};

    pub(super) fn dispatch(_sink: &ConsoleSink, _cmd: &str) -> bool {
        false
    }

    pub(super) fn print_help(sink: &ConsoleSink) {
        print_str(sink, "  (graph metrics are not in this build: --features analytics)\n");
    }
}
mod panels;
mod pre;
mod proc;
mod post;
mod reports;

use panels::*;
use reports::*;

// ============================================================
// GOS KERNEL TOPOLOGY — k-shell
// This Cypher script documents the plugin's place in the kernel graph.
//
// MERGE (p:Plugin {id: "K_SHELL", name: "k-shell"})
// SET p.executor = "k_shell::EXECUTOR_ID", p.node_type = "PluginEntry", p.state_schema = "0x200E"
//
// -- Dependencies
// MERGE (dep_K_VGA:Plugin {id: "K_VGA"})
// MERGE (p)-[:DEPENDS_ON]->(dep_K_VGA)
// MERGE (dep_K_PS2:Plugin {id: "K_PS2"})
// MERGE (p)-[:DEPENDS_ON]->(dep_K_PS2)
// MERGE (dep_K_HEAP:Plugin {id: "K_HEAP"})
// MERGE (p)-[:DEPENDS_ON]->(dep_K_HEAP)
// MERGE (dep_K_IME:Plugin {id: "K_IME"})
// MERGE (p)-[:DEPENDS_ON]->(dep_K_IME)
// MERGE (dep_K_NET:Plugin {id: "K_NET"})
// MERGE (p)-[:DEPENDS_ON]->(dep_K_NET)
// MERGE (dep_K_CYPHER:Plugin {id: "K_CYPHER"})
// MERGE (p)-[:DEPENDS_ON]->(dep_K_CYPHER)
// MERGE (dep_K_CUDA:Plugin {id: "K_CUDA"})
// MERGE (p)-[:DEPENDS_ON]->(dep_K_CUDA)
//
// -- Hardware Resources
//
// -- Exported Capabilities (APIs)
// MERGE (cap_shell_input:Capability {namespace: "shell", name: "input"})
// MERGE (p)-[:EXPORTS]->(cap_shell_input)
//
// -- Imported Capabilities (Dependencies)
// MERGE (cap_console_write:Capability {namespace: "console", name: "write"})
// MERGE (p)-[:IMPORTS]->(cap_console_write)
// MERGE (cap_ime_control:Capability {namespace: "ime", name: "control"})
// MERGE (p)-[:IMPORTS]->(cap_ime_control)
// MERGE (cap_ai_supervisor:Capability {namespace: "ai", name: "supervisor"})
// MERGE (p)-[:IMPORTS]->(cap_ai_supervisor)
// MERGE (cap_cypher_query:Capability {namespace: "cypher", name: "query"})
// MERGE (p)-[:IMPORTS]->(cap_cypher_query)
// MERGE (cap_net_uplink:Capability {namespace: "net", name: "uplink"})
// MERGE (p)-[:IMPORTS]->(cap_net_uplink)
// MERGE (cap_cuda_bridge:Capability {namespace: "cuda", name: "bridge"})
// MERGE (p)-[:IMPORTS]->(cap_cuda_bridge)
// ============================================================

use core::sync::atomic::{AtomicU64, AtomicU8, AtomicUsize, Ordering};

use gos_protocol::{
    derive_edge_id, derive_node_id, packet_to_signal, signal_to_packet,
    AI_CONTROL_API_BEGIN, AI_CONTROL_API_COMMIT,
    CHAT_CONTROL_EXIT, CHAT_CONTROL_SEND,
    CLIPBOARD_DATA_BEGIN, CLIPBOARD_DATA_CLEAR,
    CLIPBOARD_DATA_COMMIT, CUDA_CONTROL_JOB_BEGIN, CUDA_CONTROL_JOB_COMMIT,
    CYPHER_CONTROL_QUERY_BEGIN,
    CYPHER_CONTROL_QUERY_COMMIT, DISPLAY_THEME_SHOJI,
    DISPLAY_THEME_WABI, EdgeSpec, EdgeVector, ExecStatus, ExecutorContext,
    ExecutorId, GraphDiffKind, GraphEdgeDirection, GraphEdgeSummary, GraphNodeSummary,
    IME_CONTROL_SET_MODE, IME_MODE_ASCII, IME_MODE_ZH_PINYIN, INPUT_KEY_DOWN,
    INPUT_KEY_PAGE_DOWN, INPUT_KEY_PAGE_UP, INPUT_KEY_UP, KernelAbi,
    NodeEvent,
    NodeExecutorVTable, PluginId, RoutePolicy, RuntimeEdgeType, Signal,
    VectorAddress,
};

pub const NODE_VEC: VectorAddress = VectorAddress::new(6, 1, 0, 0);
pub const THEME_WABI_NODE_VEC: VectorAddress = VectorAddress::new(6, 1, 1, 0);
pub const THEME_SHOJI_NODE_VEC: VectorAddress = VectorAddress::new(6, 1, 2, 0);
pub const THEME_CURRENT_NODE_VEC: VectorAddress = VectorAddress::new(6, 1, 3, 0);
pub const CLIPBOARD_NODE_VEC: VectorAddress = VectorAddress::new(6, 1, 4, 0);
pub const PALETTE_CYAN_NODE_VEC: VectorAddress = VectorAddress::new(6, 1, 5, 0); // V2.62
pub const PALETTE_GOLD_NODE_VEC: VectorAddress = VectorAddress::new(6, 1, 6, 0); // V2.62
/// ADR-016 option A — the conventional mount anchor `gpm install` hangs
/// each package's provisional node off of, so installed packages are
/// discoverable as one hub's `Mount` out-edges instead of scattered
/// unconnected nodes. Purely a graph anchor point (mirrors
/// `PALETTE_EXECUTOR_VTABLE`'s all-`None` shape below) — it runs no code
/// of its own.
pub const PACKAGES_ROOT_NODE_VEC: VectorAddress = VectorAddress::new(6, 1, 7, 0); // V3.1 ADR-016
const VGA_VEC: VectorAddress = VectorAddress::new(1, 1, 0, 0);
pub const EXECUTOR_ID: ExecutorId = ExecutorId::from_ascii("native.shell");
pub const THEME_EXECUTOR_ID: ExecutorId = ExecutorId::from_ascii("native.theme");
pub const CLIPBOARD_EXECUTOR_ID: ExecutorId = ExecutorId::from_ascii("native.clip");
pub const PALETTE_EXECUTOR_ID: ExecutorId = ExecutorId::from_ascii("native.pal"); // V2.62
pub const PACKAGES_EXECUTOR_ID: ExecutorId = ExecutorId::from_ascii("native.pkg"); // V3.1 ADR-016
pub const EXECUTOR_VTABLE: NodeExecutorVTable = NodeExecutorVTable {
    executor_id: EXECUTOR_ID,
    on_init: Some(shell_on_init),
    on_event: Some(shell_on_event),
    on_suspend: Some(shell_on_suspend),
    on_resume: None,
    on_teardown: None,
    on_telemetry: None,
};
pub const THEME_EXECUTOR_VTABLE: NodeExecutorVTable = NodeExecutorVTable {
    executor_id: THEME_EXECUTOR_ID,
    on_init: None,
    on_event: None,
    on_suspend: Some(shell_on_suspend),
    on_resume: Some(theme_on_resume),
    on_teardown: None,
    on_telemetry: None,
};
pub const CLIPBOARD_EXECUTOR_VTABLE: NodeExecutorVTable = NodeExecutorVTable {
    executor_id: CLIPBOARD_EXECUTOR_ID,
    on_init: Some(clipboard_on_init),
    on_event: Some(clipboard_on_event),
    on_suspend: Some(shell_on_suspend),
    on_resume: None,
    on_teardown: None,
    on_telemetry: None,
};
// V2.62: passive data-store executor for CYAN/GOLD palette nodes — no event handlers needed.
pub const PALETTE_EXECUTOR_VTABLE: NodeExecutorVTable = NodeExecutorVTable {
    executor_id: PALETTE_EXECUTOR_ID,
    on_init: None,
    on_event: None,
    on_suspend: None,
    on_resume: None,
    on_teardown: None,
    on_telemetry: None,
};
pub const PACKAGES_EXECUTOR_VTABLE: NodeExecutorVTable = NodeExecutorVTable {
    executor_id: PACKAGES_EXECUTOR_ID,
    on_init: None,
    on_event: None,
    on_suspend: None,
    on_resume: None,
    on_teardown: None,
    on_telemetry: None,
};

const SCREEN_WIDTH: usize = 80;
const STAGE_COUNT: usize = 5;
const PULSE_COUNT: usize = 3;
const FRAME_COUNT: usize = STAGE_COUNT * PULSE_COUNT;
const EVENT_LINES: usize = 4;
const LIVE_SIGIL_FRAMES: usize = 12;
/// Heartbeat ticks (120 Hz) between watch command replays ≈ 2 seconds.
pub const WATCH_INTERVAL_TICKS: u8 = 240;
const COMMAND_DECK_TOP: usize = 2;
const COMMAND_DECK_LEFT: usize = 2;
const COMMAND_DECK_WIDTH: usize = 47;
const COMMAND_DECK_HEIGHT: usize = 10;
const AI_PANEL_TOP: usize = 2;
const AI_PANEL_LEFT: usize = 52;
const AI_PANEL_WIDTH: usize = 26;
const AI_PANEL_HEIGHT: usize = 12;
const AI_PANEL_LINES: usize = 4;
const AI_PANEL_LINE_WIDTH: usize = 22;
const LIVE_SIGIL_TOP: usize = 5;
const LIVE_SIGIL_LEFT: usize = 50;
const LIVE_SIGIL_WIDTH: usize = 3;
const LIVE_SIGIL_HEIGHT: usize = 5;
const GRAPH_PAGE_ITEMS: usize = 6;
const GRAPH_OVERVIEW_ITEMS: usize = 3;
const GRAPH_VIEW_TITLE_ROW: usize = COMMAND_SCROLL_TOP;
const GRAPH_VIEW_FIRST_ITEM_ROW: usize = COMMAND_SCROLL_TOP + 1;
const GRAPH_VIEW_FOOT_ROW: usize = COMMAND_SCROLL_BOTTOM;
const COMMAND_SCROLL_TOP: usize = 14;
const COMMAND_SCROLL_BOTTOM: usize = 21;
const FOOTER_SHORTCUT_ROW: usize = 22;
const FOOTER_STATUS_ROW: usize = 23;
const FOOTER_INPUT_ROW: usize = 24;
const MENU_MODE_COMMAND: u8 = 0;
const MENU_MODE_AI_API: u8 = 1;
const GRAPH_MODE_NONE: u8 = 0;
const GRAPH_MODE_OVERVIEW: u8 = 1;
const GRAPH_MODE_NODE_LIST: u8 = 2;
const GRAPH_MODE_EDGE_LIST: u8 = 3;
const GRAPH_MODE_NODE_DETAIL: u8 = 4;
const GRAPH_MODE_EDGE_DETAIL: u8 = 5;
const GRAPH_MODE_INFO: u8 = 6;
const GRAPH_CTX_NONE: u8 = 0;
const GRAPH_CTX_OVERVIEW: u8 = 1;
const GRAPH_CTX_NODE: u8 = 2;
const GRAPH_CTX_EDGE: u8 = 3;
const GRAPH_CTX_METRICS: u8 = 4;
const MAX_IME_PREVIEW: usize = 24;
const GRAPH_NAV_DEPTH: usize = 8;
const COMMAND_HISTORY_ITEMS: usize = 16;

const CP437_LIGHT: u8 = 176;
const CP437_MEDIUM: u8 = 177;
const CP437_DARK: u8 = 178;
const CP437_BLOCK: u8 = 219;
const CP437_HLINE: u8 = 205;
const CP437_VLINE: u8 = 186;
const CP437_TL: u8 = 201;
const CP437_TR: u8 = 187;
const CP437_BL: u8 = 200;
const CP437_BR: u8 = 188;

const WABI_INK: u8 = 0;
const WABI_INDIGO: u8 = 1;
const WABI_MOSS: u8 = 2;
const WABI_STONE: u8 = 8;
const WABI_PAPER: u8 = 7;
const WABI_MOON: u8 = 15;
const WABI_TEA: u8 = 6;
const WABI_SAGE: u8 = 10;
const CLIPBOARD_EDGE_KEY: &str = "clipboard.mount";
const THEME_NAME_WABI: &str = "wabi";
const THEME_NAME_SHOJI: &str = "shoji";
const THEME_KIND_WABI: u8 = DISPLAY_THEME_WABI;
const THEME_KIND_SHOJI: u8 = DISPLAY_THEME_SHOJI;
pub const CLIPBOARD_MAX_BYTES: usize = 224;

const SHELL_PLUGIN_ID: PluginId = PluginId::from_ascii("K_SHELL");
const THEME_WABI_NODE_ID: gos_protocol::NodeId = derive_node_id(SHELL_PLUGIN_ID, "theme.wabi");
const THEME_SHOJI_NODE_ID: gos_protocol::NodeId = derive_node_id(SHELL_PLUGIN_ID, "theme.shoji");
const THEME_CURRENT_NODE_ID: gos_protocol::NodeId = derive_node_id(SHELL_PLUGIN_ID, "theme.current");
const CLIPBOARD_NODE_ID: gos_protocol::NodeId = derive_node_id(SHELL_PLUGIN_ID, "clipboard.mount");
const PALETTE_CYAN_NODE_ID: gos_protocol::NodeId = derive_node_id(SHELL_PLUGIN_ID, "palette.cyan"); // V2.62
const PALETTE_GOLD_NODE_ID: gos_protocol::NodeId = derive_node_id(SHELL_PLUGIN_ID, "palette.gold"); // V2.62

static ACTIVE_THEME: AtomicU8 = AtomicU8::new(THEME_KIND_WABI);
static CLIPBOARD_BYTES: AtomicUsize = AtomicUsize::new(0);
static CLIPBOARD_COMMITS: AtomicUsize = AtomicUsize::new(0);

/// How often the clipboard node's contents have been replaced since boot.
pub fn clipboard_commits() -> usize {
    CLIPBOARD_COMMITS.load(Ordering::SeqCst)
}
/// Resolved vector address of the k-chat node (0 = not available).
static CHAT_TARGET: AtomicU64 = AtomicU64::new(0);
/// 0 = normal shell, 1 = chat mode.
static CHAT_MODE: AtomicU8 = AtomicU8::new(0);
/// 0 = COM2 bridge mode, 1 = direct TCP/HTTP mode.
static CHAT_HTTP_MODE: AtomicU8 = AtomicU8::new(0);
/// Resolved vector address of the k-nim node (0 = not available).
static NIM_TARGET: AtomicU64 = AtomicU64::new(0);
/// 0 = normal shell, 1 = NIM inference mode.
static NIM_MODE: AtomicU8 = AtomicU8::new(0);
/// Resolved vector address of the k-virtio-gpu node (0 = not available).
/// ADR-013 §选项A discovery skeleton — see `gpu status`.
static GPU_TARGET: AtomicU64 = AtomicU64::new(0);
/// Pinned graph epoch for `graph diff` — 0 means "since boot", any other value
/// means "since epoch N was pinned via `graph diff pin`".
pub(crate) static GRAPH_DIFF_PIN_EPOCH: AtomicU64 = AtomicU64::new(0);
/// 0 = normal VECTOR DECK view, 1 = live proc watch mode (like `watch -n1 proc`).
pub(crate) static WATCH_PROC_MODE: AtomicU8 = AtomicU8::new(0);

const BOOT_PHASES: [&str; STAGE_COUNT] = [
    "DISCOVER",
    "DEPEND",
    "ARENA",
    "SYNC",
    "HANDOFF",
];

const BOOT_COPY: [&str; STAGE_COUNT] = [
    "manifest mesh entering sensor range",
    "capability routes and plugin edges are locking in",
    "stable node identity mapped onto page-aligned arenas",
    "control-plane mirror is absorbing graph deltas",
    "shell focus granted to the live command surface",
];

const BOOT_EVENTS: [[&str; EVENT_LINES]; STAGE_COUNT] = [
    ["bundle sweep live", "abi gate green", "entry nodes armed", "graph census warm"],
    ["depend edges fused", "imports resolved", "legacy sync active", "permits authorized"],
    ["arena pages carved", "stable ids rebound", "adjacency mesh wide", "registry map locked"],
    ["delta mirror live", "snapshot telemetry", "policy gate intact", "advice stays soft"],
    ["shell node focused", "command deck live", "startup mesh calm", "awaiting operator"],
];

const STARFIELD: [(usize, usize); 28] = [
    (1, 3), (1, 18), (1, 32), (1, 47), (1, 63), (1, 75),
    (3, 6), (4, 74), (5, 22), (6, 52), (7, 11), (7, 70),
    (9, 4), (10, 34), (11, 19), (12, 49), (13, 8), (13, 72),
    (15, 26), (16, 68), (18, 12), (19, 57), (20, 7), (20, 73),
    (22, 17), (22, 41), (23, 5), (23, 70),
];

const ORBIT_POINTS: [(usize, usize); 14] = [
    (4, 37), (4, 43), (5, 48), (7, 52), (10, 52), (13, 48), (14, 43),
    (14, 36), (13, 31), (10, 28), (7, 28), (5, 31), (8, 50), (9, 30),
];

const LIVE_SIGIL_ROWS: [[u8; 1]; 1] = [[b'G']];

const LIVE_SHAKE_X: [i8; LIVE_SIGIL_FRAMES] = [0, 0, 1, 0, -1, 0, 1, 0, -1, 0, 0, 0];
const LIVE_SHAKE_Y: [i8; LIVE_SIGIL_FRAMES] = [0, -1, 0, 1, 0, -1, 0, 1, 0, -1, 0, 1];
const LIVE_SPARKS: [[(i8, i8); 4]; LIVE_SIGIL_FRAMES] = [
    [(-1, -1), (0, 1), (1, -1), (2, 0)],
    [(-1, 0), (0, 1), (1, 1), (2, 0)],
    [(-1, 1), (0, 0), (1, 1), (2, -1)],
    [(0, 1), (1, -1), (2, 0), (1, 1)],
    [(1, 1), (2, 0), (1, -1), (0, -1)],
    [(2, 0), (1, -1), (0, 0), (-1, -1)],
    [(1, -1), (0, -1), (-1, 0), (0, 1)],
    [(0, -1), (-1, 0), (0, 1), (1, 1)],
    [(-1, 0), (0, 1), (1, 0), (2, 1)],
    [(0, 1), (1, 0), (2, -1), (1, -1)],
    [(1, 0), (2, -1), (1, -1), (0, 0)],
    [(0, -1), (1, -1), (2, 0), (1, 1)],
];
const BOOT_WOBBLE_X: [i32; LIVE_SIGIL_FRAMES] = [0, 1, -1, 2, -2, 1, -1, 0, 1, -1, 0, 0];
const BOOT_WOBBLE_Y: [i32; LIVE_SIGIL_FRAMES] = [0, 0, 1, -1, 1, -1, 0, 1, -1, 0, 0, 0];

#[derive(Clone, Copy, PartialEq, Eq)]
struct GraphNavState {
    selected_node: Option<VectorAddress>,
    selected_edge: Option<EdgeVector>,
    graph_mode: u8,
    graph_context: u8,
    graph_offset: usize,
    graph_total: usize,
}

impl GraphNavState {
    const EMPTY: Self = Self {
        selected_node: None,
        selected_edge: None,
        graph_mode: GRAPH_MODE_NONE,
        graph_context: GRAPH_CTX_NONE,
        graph_offset: 0,
        graph_total: 0,
    };
}

#[repr(C)]
struct ShellState {
    buffer: [u8; 128],
    len: usize,
    command_history: [[u8; 128]; COMMAND_HISTORY_ITEMS],
    command_history_lens: [usize; COMMAND_HISTORY_ITEMS],
    command_history_len: usize,
    command_history_cursor: usize,
    command_history_active: u8,
    command_history_draft: [u8; 128],
    command_history_draft_len: usize,
    selected_node: Option<VectorAddress>,
    selected_edge: Option<EdgeVector>,
    graph_mode: u8,
    graph_context: u8,
    graph_offset: usize,
    graph_total: usize,
    graph_nav: [GraphNavState; GRAPH_NAV_DEPTH],
    graph_nav_len: usize,
    ai_lines: [[u8; AI_PANEL_LINE_WIDTH]; AI_PANEL_LINES],
    ai_line_lens: [u8; AI_PANEL_LINES],
    ai_stream: [u8; AI_PANEL_LINE_WIDTH],
    ai_stream_len: u8,
    ime_preview: [u8; MAX_IME_PREVIEW],
    ime_preview_len: usize,
    ime_utf8_tail: u8,
    api_buffer: [u8; 128],
    api_edit_len: usize,
    api_len: usize,
    console_target: u64,
    ime_target: u64,
    ai_target: u64,
    cypher_target: u64,
    net_target: u64,
    cuda_target: u64,
    clipboard_target: u64,
    /// graph_epoch at the last draw_command_deck_panel call; enables the
    /// V2.3 epoch-diff idle skip (zero unnecessary panel repaints).
    last_rendered_epoch: u64,
    console_live: u8,
    sigil_frame: u8,
    heartbeat_divider: u8,
    menu_mode: u8,
    input_lang: u8,
    api_configured: u8,
    /// Non-zero when `watch` mode is active.
    watch_active: u8,
    /// Heartbeat ticks since last watch re-run (resets at WATCH_INTERVAL_TICKS).
    watch_tick: u8,
    /// Length of the command stored in watch_buf.
    watch_buf_len: u8,
    /// The command to re-run in watch mode (NUL-padded).
    watch_buf: [u8; 64],
}

#[repr(C)]
struct ClipboardState {
    bytes: [u8; CLIPBOARD_MAX_BYTES],
    len: usize,
    capture_from: u64,
    capture_len: usize,
    capture_active: u8,
}

#[derive(Clone, Copy)]
struct ConsoleSink {
    target: u64,
    from: u64,
    abi: &'static KernelAbi,
}

impl ConsoleSink {
    fn emit(&self, signal: Signal) {
        if let Some(emit_signal) = self.abi.emit_signal {
            unsafe {
                let _ = emit_signal(self.target, signal_to_packet(signal));
            }
        }
    }
}

struct LineBuf<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> LineBuf<N> {
    fn new() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }

    fn push_byte(&mut self, byte: u8) {
        if self.len < N {
            self.bytes[self.len] = byte;
            self.len += 1;
        }
    }

    fn push_str(&mut self, text: &str) {
        for byte in text.bytes() {
            self.push_byte(byte);
        }
    }

    fn push_slice(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.push_byte(*byte);
        }
    }

    fn push_dec(&mut self, mut value: u64) {
        let mut buf = [0u8; 20];
        let mut len = 0usize;
        if value == 0 {
            self.push_byte(b'0');
            return;
        }
        while value > 0 {
            buf[len] = b'0' + (value % 10) as u8;
            value /= 10;
            len += 1;
        }
        while len > 0 {
            len -= 1;
            self.push_byte(buf[len]);
        }
    }

    fn push_hex(&mut self, mut value: u64) {
        let mut buf = [0u8; 16];
        let mut len = 0usize;
        if value == 0 {
            self.push_byte(b'0');
            return;
        }
        while value > 0 {
            let nibble = (value & 0xF) as u8;
            buf[len] = if nibble < 10 {
                b'0' + nibble
            } else {
                b'a' + (nibble - 10)
            };
            value >>= 4;
            len += 1;
        }
        while len > 0 {
            len -= 1;
            self.push_byte(buf[len]);
        }
    }

    fn push_fixed_ascii(&mut self, bytes: &[u8; 16]) {
        let mut len = 0usize;
        while len < bytes.len() && bytes[len] != 0 {
            len += 1;
        }
        self.push_slice(&bytes[..len]);
    }

    fn push_vector(&mut self, vector: VectorAddress) {
        self.push_dec(vector.l4 as u64);
        self.push_byte(b'.');
        self.push_dec(vector.l3 as u64);
        self.push_byte(b'.');
        self.push_dec(vector.l2 as u64);
        self.push_byte(b'.');
        self.push_dec(vector.offset as u64);
    }

    fn push_edge_vector(&mut self, vector: EdgeVector) {
        self.push_str("e:");
        self.push_dec(vector.l4 as u64);
        self.push_byte(b'.');
        self.push_dec(vector.l3 as u64);
        self.push_byte(b'.');
        self.push_dec(vector.l2 as u64);
        self.push_byte(b'.');
        self.push_dec(vector.offset as u64);
    }

    fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

unsafe fn state_mut(ctx: *mut ExecutorContext) -> &'static mut ShellState {
    let ctx = unsafe { &mut *ctx };
    unsafe { &mut *(ctx.state_ptr as *mut ShellState) }
}

fn sink_from_ctx(ctx: *mut ExecutorContext) -> ConsoleSink {
    let ctx_ref = unsafe { &*ctx };
    let abi = unsafe { &*ctx_ref.abi };
    let state = unsafe { state_mut(ctx) };
    ConsoleSink {
        target: if state.console_target == 0 {
            VGA_VEC.as_u64()
        } else {
            state.console_target
        },
        from: ctx_ref.vector.as_u64(),
        abi,
    }
}

fn emit_vga(sink: &ConsoleSink, signal: Signal) {
    sink.emit(signal);
}

fn send_ctrl(sink: &ConsoleSink, cmd: u8, val: u8) {
    emit_vga(sink, Signal::Control { cmd, val });
}

fn goto(sink: &ConsoleSink, row: usize, col: usize) {
    send_ctrl(sink, 5, row as u8);
    send_ctrl(sink, 6, col as u8);
}

fn clear_canvas(sink: &ConsoleSink) {
    send_ctrl(sink, 7, 0);
}

fn save_cursor(sink: &ConsoleSink, slot: u8) {
    send_ctrl(sink, 9, slot);
}

fn restore_cursor(sink: &ConsoleSink, slot: u8) {
    send_ctrl(sink, 10, slot);
}

fn set_scroll_top(sink: &ConsoleSink, row: usize) {
    send_ctrl(sink, 11, row as u8);
}

fn set_scroll_bottom(sink: &ConsoleSink, row: usize) {
    send_ctrl(sink, 12, row as u8);
}

fn print_byte(sink: &ConsoleSink, byte: u8) {
    emit_vga(sink, Signal::Data { from: sink.from, byte });
}

fn print_str(sink: &ConsoleSink, s: &str) {
    for byte in s.bytes() {
        print_byte(sink, byte);
    }
}

fn emit_target_signal(sink: &ConsoleSink, target: u64, signal: Signal) -> bool {
    emit_target_signal_raw(sink.abi, target, signal)
}

fn emit_target_signal_raw(abi: &KernelAbi, target: u64, signal: Signal) -> bool {
    if target == 0 {
        return false;
    }
    if let Some(emit_signal) = abi.emit_signal {
        unsafe { emit_signal(target, signal_to_packet(signal)) == 0 }
    } else {
        false
    }
}

fn theme_name(theme: u8) -> &'static str {
    match theme {
        THEME_KIND_SHOJI => THEME_NAME_SHOJI,
        _ => THEME_NAME_WABI,
    }
}

fn current_theme() -> u8 {
    ACTIVE_THEME.load(Ordering::SeqCst)
}

fn is_theme_vector(vector: VectorAddress) -> bool {
    vector == THEME_CURRENT_NODE_VEC || vector == THEME_WABI_NODE_VEC || vector == THEME_SHOJI_NODE_VEC
}

fn theme_kind_for_vector(vector: VectorAddress) -> Option<u8> {
    if vector == THEME_WABI_NODE_VEC {
        Some(THEME_KIND_WABI)
    } else if vector == THEME_SHOJI_NODE_VEC {
        Some(THEME_KIND_SHOJI)
    } else {
        None
    }
}

fn theme_vector(theme: u8) -> VectorAddress {
    match theme {
        THEME_KIND_SHOJI => THEME_SHOJI_NODE_VEC,
        _ => THEME_WABI_NODE_VEC,
    }
}

fn theme_node_id(theme: u8) -> gos_protocol::NodeId {
    match theme {
        THEME_KIND_SHOJI => THEME_SHOJI_NODE_ID,
        _ => THEME_WABI_NODE_ID,
    }
}

fn linked_theme_kind() -> Option<u8> {
    let mut edges = [GraphEdgeSummary::EMPTY; 4];
    let Ok((_total, returned)) = gos_runtime::edge_page_for_node(THEME_CURRENT_NODE_VEC, 0, &mut edges) else {
        return None;
    };

    for summary in edges.iter().take(returned) {
        if summary.edge_type != RuntimeEdgeType::Use || summary.from_vector != THEME_CURRENT_NODE_VEC {
            continue;
        }
        if let Some(theme) = theme_kind_for_vector(summary.to_vector) {
            return Some(theme);
        }
    }

    None
}

fn selected_theme() -> u8 {
    linked_theme_kind().unwrap_or_else(current_theme)
}

fn clipboard_len() -> usize {
    CLIPBOARD_BYTES.load(Ordering::SeqCst)
}

fn node_has_mount_edge(source: VectorAddress, target: VectorAddress) -> bool {
    let mut edges = [GraphEdgeSummary::EMPTY; 12];
    let Ok((_total, returned)) = gos_runtime::edge_page_for_node(source, 0, &mut edges) else {
        return false;
    };

    for summary in edges.iter().take(returned) {
        if summary.edge_type == RuntimeEdgeType::Mount
            && summary.from_vector == source
            && summary.to_vector == target
        {
            return true;
        }
    }

    false
}

fn clipboard_mounted(source: VectorAddress) -> bool {
    node_has_mount_edge(source, CLIPBOARD_NODE_VEC)
}

fn sync_clipboard_mount_for_vector(source: VectorAddress, mounted: bool) -> bool {
    let Some(source_node) = gos_runtime::node_id_for_vec(source) else {
        return false;
    };

    let edge_id = derive_edge_id(source_node, CLIPBOARD_NODE_ID, CLIPBOARD_EDGE_KEY);
    if !mounted {
        return gos_runtime::unregister_edge(edge_id).is_ok()
            || !node_has_mount_edge(source, CLIPBOARD_NODE_VEC);
    }

    gos_runtime::register_edge(EdgeSpec {
        edge_id,
        from_node: source_node,
        to_node: CLIPBOARD_NODE_ID,
        edge_type: RuntimeEdgeType::Mount,
        weight: 1.0,
        acl_mask: u64::MAX,
        route_policy: RoutePolicy::Direct,
        capability_namespace: Some("clipboard"),
        capability_binding: Some("buffer"),
        vector_ref: None,
    })
    .is_ok()
}

fn clipboard_clear(sink: &ConsoleSink, target: u64) -> bool {
    if !clipboard_mounted(VectorAddress::from_u64(sink.from)) {
        return false;
    }
    emit_target_signal(
        sink,
        target,
        Signal::Data {
            from: sink.from,
            byte: CLIPBOARD_DATA_CLEAR,
        },
    )
}

fn clipboard_store(sink: &ConsoleSink, target: u64, bytes: &[u8]) -> bool {
    if !clipboard_mounted(VectorAddress::from_u64(sink.from)) {
        return false;
    }
    if !emit_target_signal(
        sink,
        target,
        Signal::Data {
            from: sink.from,
            byte: CLIPBOARD_DATA_BEGIN,
        },
    ) {
        return false;
    }

    for byte in bytes.iter().copied() {
        if !emit_target_signal(sink, target, Signal::Data { from: sink.from, byte }) {
            return false;
        }
    }

    emit_target_signal(
        sink,
        target,
        Signal::Data {
            from: sink.from,
            byte: CLIPBOARD_DATA_COMMIT,
        },
    )
}

fn clipboard_request_paste(sink: &ConsoleSink, target: u64) -> bool {
    if !clipboard_mounted(VectorAddress::from_u64(sink.from)) {
        return false;
    }
    emit_target_signal(sink, target, Signal::Call { from: sink.from })
}

fn active_input_len(state: &ShellState) -> usize {
    if state.menu_mode == MENU_MODE_AI_API {
        state.api_edit_len
    } else {
        state.len
    }
}

fn clipboard_copy_active_input(sink: &ConsoleSink, state: &mut ShellState) -> bool {
    if state.clipboard_target == 0 || !clipboard_mounted(NODE_VEC) {
        return false;
    }

    let active_len = active_input_len(state);
    if state.menu_mode == MENU_MODE_AI_API {
        clipboard_store(sink, state.clipboard_target, &state.api_buffer[..active_len])
    } else {
        clipboard_store(sink, state.clipboard_target, &state.buffer[..active_len])
    }
}

fn clipboard_cut_active_input(sink: &ConsoleSink, state: &mut ShellState) -> bool {
    if !clipboard_copy_active_input(sink, state) {
        return false;
    }

    if state.menu_mode == MENU_MODE_AI_API {
        state.api_buffer = [0; 128];
        state.api_edit_len = 0;
    } else {
        state.buffer = [0; 128];
        state.len = 0;
        state.ime_utf8_tail = 0;
        clear_ime_preview(state);
    }
    reset_command_history_cursor(state);
    redraw_footer(sink, state, false);
    focus_footer_input(sink, state);
    true
}

fn clipboard_paste_active_input(sink: &ConsoleSink, state: &mut ShellState) -> bool {
    if state.clipboard_target == 0 || !clipboard_mounted(NODE_VEC) {
        return false;
    }
    clipboard_request_paste(sink, state.clipboard_target)
}

fn append_api_edit_byte(state: &mut ShellState, byte: u8) {
    if state.api_edit_len < state.api_buffer.len() {
        state.api_buffer[state.api_edit_len] = byte;
        state.api_edit_len += 1;
    }
    reset_command_history_cursor(state);
}

fn append_clipboard_byte(sink: &ConsoleSink, state: &mut ShellState, byte: u8) {
    if state.menu_mode == MENU_MODE_AI_API {
        append_api_edit_byte(state, byte);
        redraw_footer(sink, state, false);
        return;
    }

    if state.ime_preview_len > 0 {
        clear_ime_preview(state);
    }
    append_command_byte(sink, state, byte, false);
}

/// Repoint `theme.current`'s exclusive `Use` edge to the chosen theme.
///
/// Uses the atomic single-epoch `rebind_use` (ADR-004 §2.2): it removes any
/// existing `Use` edge sourced at `theme.current` and inserts the new one under
/// **one** `graph_epoch` bump, so no reader (e.g. the desktop renderer) ever
/// observes `theme.current` holding zero `Use` edges mid-switch. This replaces
/// the former `unregister`×2 + `register` dance, which bumped the epoch three
/// times with zero-`Use` windows in between. Edge identity is now the unified
/// `"use"` key (the rebind scans by source+type to remove, so it also cleans up
/// any pre-rebind `"theme.use"`-keyed edge seeded before this change).
fn sync_theme_use_edges(theme: u8) -> bool {
    gos_runtime::rebind_use(THEME_CURRENT_NODE_ID, theme_node_id(theme)).is_ok()
}

fn apply_theme_choice_raw(_abi: &KernelAbi, from: u64, _console_target: u64, theme: u8) -> bool {
    // V2.15: sync_theme_use_edges triggers fire_subscribers → Subscribe signal
    // delivered to k-vga automatically; explicit DISPLAY_CONTROL_THEME removed.
    let graph_ok = sync_theme_use_edges(theme);
    ACTIVE_THEME.store(theme, Ordering::SeqCst);
    if from != 0 && from != NODE_VEC.as_u64() {
        let _ = gos_runtime::post_signal(NODE_VEC, Signal::Interrupt { irq: 32 });
    }
    graph_ok
}

fn apply_theme_choice(sink: &ConsoleSink, theme: u8) -> bool {
    apply_theme_choice_raw(sink.abi, sink.from, sink.target, theme)
}

/// ADR-016 option A — `gpm install <name>`: mint a provisional node
/// representing the package (`CypherMutation::CreateNode`, ADR-005 option
/// A) and `Mount` it under [`PACKAGES_ROOT_NODE_VEC`], so installed
/// packages are discoverable as one hub's `Mount` out-edges. Both the
/// CreateNode and the Mount edge are stamped `b"K_GPM"` and go through
/// the audited supervisor gate (`apply_cypher_create_node` /
/// `apply_cypher_mutation`) a human (`b"K_SHELL"`) or AI (`b"K_AI"`)
/// mutation uses — `gpm` isn't a second privileged path (V3 Parity
/// invariant; ADR-019 slice 0 closed the CreateNode half of this gap).
///
/// `manifest.cypher v0`'s capability declarations (`IMPORTS`/`EXPORTS`/
/// `DEPENDS_ON`) are explicitly **not** wired here — they stay `//`-style
/// prose (same convention as `k-net`'s own header comment) until a future
/// option-B slice extends `ReceptiveEdgeKind` to cover them (ADR-016 §二
/// option B). `name` itself isn't stored anywhere yet either (`CreateNode`
/// doesn't carry a `{props}` payload — V2.5e's own documented limitation)
/// — this v0 proves the graph shape, not a full package registry.
///
/// Returns the new package node's id on success.
pub fn gpm_install_raw(_name: &str) -> Option<gos_protocol::NodeId> {
    const GPM_SOURCE: [u8; 16] = *b"K_GPM\0\0\0\0\0\0\0\0\0\0\0";

    // ADR-019 slice 0: CreateNode now goes through the same audited gate
    // as the Mount edge below (gos_supervisor::apply_cypher_create_node),
    // closing the Parity Invariant gap this function used to carry.
    let pkg_id = gos_supervisor::apply_cypher_create_node(
        gos_protocol::RuntimeNodeType::Vector,
        gos_protocol::EntryPolicy::Manual,
        gos_protocol::ExecutorId::ZERO,
        GPM_SOURCE,
    )
    .ok()?;

    let root_id = gos_runtime::node_id_for_vec(PACKAGES_ROOT_NODE_VEC)?;
    gos_supervisor::apply_cypher_mutation(
        gos_cypher_mut::CypherMutation::AddEdge {
            from: pkg_id,
            to: root_id,
            edge_kind: gos_cypher_mut::ReceptiveEdgeKind::Mount,
        },
        GPM_SOURCE,
    )
    .ok()?;
    Some(pkg_id)
}

/// ADR-016 option A — `gpm list`: walk [`PACKAGES_ROOT_NODE_VEC`]'s `Mount`
/// out-edges. Read-only, not a mutation, so it doesn't go through the
/// cypher-mut gate — mirrors how `theme`/`clipboard status` are plain
/// reads over `edge_page_for_node`.
pub fn gpm_list_raw(out: &mut [gos_protocol::GraphEdgeSummary]) -> usize {
    let mut buf = [gos_protocol::GraphEdgeSummary::EMPTY; 64];
    let (_total, returned) = match gos_runtime::edge_page_for_node::<64>(PACKAGES_ROOT_NODE_VEC, 0, &mut buf) {
        Ok(r) => r,
        Err(_) => return 0,
    };
    let n = returned.min(out.len());
    out[..n].copy_from_slice(&buf[..n]);
    n
}

fn parse_theme_selector(cmd: &str) -> Option<u8> {
    match cmd.trim() {
        THEME_NAME_WABI | "sabi" | "theme.wabi" | "6.1.1.0" => Some(THEME_KIND_WABI),
        THEME_NAME_SHOJI | "miyabi" | "theme.shoji" | "6.1.2.0" => Some(THEME_KIND_SHOJI),
        _ => None,
    }
}

fn parse_clipboard_vector(cmd: &str) -> Option<VectorAddress> {
    VectorAddress::parse(cmd.trim())
}

fn set_command_buffer(state: &mut ShellState, bytes: &[u8]) {
    state.buffer = [0; 128];
    let len = bytes.len().min(state.buffer.len());
    if len > 0 {
        state.buffer[..len].copy_from_slice(&bytes[..len]);
    }
    state.len = len;
    state.ime_utf8_tail = 0;
    clear_ime_preview(state);
}

fn reset_command_history_cursor(state: &mut ShellState) {
    state.command_history_active = 0;
    state.command_history_cursor = state.command_history_len;
    state.command_history_draft = [0; 128];
    state.command_history_draft_len = 0;
}

fn command_history_prev(state: &mut ShellState) -> bool {
    if state.command_history_len == 0 {
        return false;
    }

    if state.command_history_active == 0 {
        state.command_history_draft = [0; 128];
        state.command_history_draft[..state.len].copy_from_slice(&state.buffer[..state.len]);
        state.command_history_draft_len = state.len;
        state.command_history_cursor = state.command_history_len;
        state.command_history_active = 1;
    }

    if state.command_history_cursor == 0 {
        return true;
    }

    state.command_history_cursor -= 1;
    let idx = state.command_history_cursor;
    let len = state.command_history_lens[idx].min(state.command_history[idx].len());
    let entry = state.command_history[idx];
    set_command_buffer(state, &entry[..len]);
    true
}

fn command_history_next(state: &mut ShellState) -> bool {
    if state.command_history_active == 0 {
        return false;
    }

    if state.command_history_cursor + 1 < state.command_history_len {
        state.command_history_cursor += 1;
        let idx = state.command_history_cursor;
        let len = state.command_history_lens[idx].min(state.command_history[idx].len());
        let entry = state.command_history[idx];
        set_command_buffer(state, &entry[..len]);
    } else {
        let draft_len = state.command_history_draft_len.min(state.command_history_draft.len());
        let draft = state.command_history_draft;
        set_command_buffer(state, &draft[..draft_len]);
        reset_command_history_cursor(state);
    }

    true
}

fn record_command_history(state: &mut ShellState) {
    if state.len == 0 {
        reset_command_history_cursor(state);
        return;
    }

    if state.command_history_len > 0 {
        let last_idx = state.command_history_len - 1;
        let last_len = state.command_history_lens[last_idx];
        if last_len == state.len
            && state.command_history[last_idx][..last_len] == state.buffer[..state.len]
        {
            reset_command_history_cursor(state);
            return;
        }
    }

    if state.command_history_len == COMMAND_HISTORY_ITEMS {
        let mut idx = 1usize;
        while idx < COMMAND_HISTORY_ITEMS {
            state.command_history[idx - 1] = state.command_history[idx];
            state.command_history_lens[idx - 1] = state.command_history_lens[idx];
            idx += 1;
        }
        state.command_history_len = COMMAND_HISTORY_ITEMS - 1;
    }

    let slot = state.command_history_len;
    state.command_history[slot] = [0; 128];
    state.command_history[slot][..state.len].copy_from_slice(&state.buffer[..state.len]);
    state.command_history_lens[slot] = state.len;
    state.command_history_len += 1;
    reset_command_history_cursor(state);
}

fn command_pop_scalar(state: &mut ShellState) -> bool {
    if state.len == 0 {
        return false;
    }

    let mut idx = state.len - 1;
    while idx > 0 && (state.buffer[idx] & 0xC0) == 0x80 {
        idx -= 1;
    }
    state.len = idx;
    true
}

fn utf8_tail_len(byte: u8) -> u8 {
    if (byte & 0xE0) == 0xC0 {
        1
    } else if (byte & 0xF0) == 0xE0 {
        2
    } else if (byte & 0xF8) == 0xF0 {
        3
    } else {
        0
    }
}

fn append_command_byte(sink: &ConsoleSink, state: &mut ShellState, byte: u8, from_ime: bool) {
    reset_command_history_cursor(state);
    if state.len < state.buffer.len() {
        state.buffer[state.len] = byte;
        state.len += 1;
    }

    state.ime_utf8_tail = if from_ime && !byte.is_ascii() {
        if (byte & 0xC0) == 0x80 {
            state.ime_utf8_tail.saturating_sub(1)
        } else {
            utf8_tail_len(byte)
        }
    } else {
        0
    };
    redraw_footer(sink, state, false);
    focus_footer_input(sink, state);
}

fn clear_ime_preview(state: &mut ShellState) {
    state.ime_preview = [0; MAX_IME_PREVIEW];
    state.ime_preview_len = 0;
}

fn clear_ai_panel(state: &mut ShellState) {
    state.ai_lines = [[0; AI_PANEL_LINE_WIDTH]; AI_PANEL_LINES];
    state.ai_line_lens = [0; AI_PANEL_LINES];
    state.ai_stream = [0; AI_PANEL_LINE_WIDTH];
    state.ai_stream_len = 0;
}

fn clear_graph_nav(state: &mut ShellState) {
    state.graph_nav = [GraphNavState::EMPTY; GRAPH_NAV_DEPTH];
    state.graph_nav_len = 0;
}

fn current_graph_nav_state(state: &ShellState) -> GraphNavState {
    GraphNavState {
        selected_node: state.selected_node,
        selected_edge: state.selected_edge,
        graph_mode: state.graph_mode,
        graph_context: state.graph_context,
        graph_offset: state.graph_offset,
        graph_total: state.graph_total,
    }
}

fn push_graph_nav_state(state: &mut ShellState) {
    let snapshot = current_graph_nav_state(state);
    if state.graph_nav_len > 0 && state.graph_nav[state.graph_nav_len - 1] == snapshot {
        return;
    }
    if state.graph_nav_len == GRAPH_NAV_DEPTH {
        for idx in 1..GRAPH_NAV_DEPTH {
            state.graph_nav[idx - 1] = state.graph_nav[idx];
        }
        state.graph_nav_len = GRAPH_NAV_DEPTH - 1;
        state.graph_nav[state.graph_nav_len] = GraphNavState::EMPTY;
    }
    state.graph_nav[state.graph_nav_len] = snapshot;
    state.graph_nav_len += 1;
}

fn pop_graph_nav_state(state: &mut ShellState) -> Option<GraphNavState> {
    if state.graph_nav_len == 0 {
        return None;
    }
    state.graph_nav_len -= 1;
    let snapshot = state.graph_nav[state.graph_nav_len];
    state.graph_nav[state.graph_nav_len] = GraphNavState::EMPTY;
    Some(snapshot)
}

fn clear_graph_selection(state: &mut ShellState) {
    state.selected_node = None;
    state.selected_edge = None;
    state.graph_mode = GRAPH_MODE_NONE;
    state.graph_context = GRAPH_CTX_NONE;
    state.graph_offset = 0;
    state.graph_total = 0;
    clear_graph_nav(state);
}

fn node_type_label(node_type: gos_protocol::RuntimeNodeType) -> &'static str {
    match node_type {
        gos_protocol::RuntimeNodeType::Hardware => "hw",
        gos_protocol::RuntimeNodeType::Driver => "drv",
        gos_protocol::RuntimeNodeType::Service => "svc",
        gos_protocol::RuntimeNodeType::PluginEntry => "entry",
        gos_protocol::RuntimeNodeType::Compute => "compute",
        gos_protocol::RuntimeNodeType::Router => "router",
        gos_protocol::RuntimeNodeType::Aggregator => "agg",
        gos_protocol::RuntimeNodeType::Vector => "vector",
    }
}

fn lifecycle_label(state: gos_protocol::NodeLifecycle) -> &'static str {
    match state {
        gos_protocol::NodeLifecycle::Discovered => "discover",
        gos_protocol::NodeLifecycle::Loaded => "loaded",
        gos_protocol::NodeLifecycle::Registered => "register",
        gos_protocol::NodeLifecycle::Allocated => "alloc",
        gos_protocol::NodeLifecycle::Ready => "ready",
        gos_protocol::NodeLifecycle::Running => "run",
        gos_protocol::NodeLifecycle::Waiting => "wait",
        gos_protocol::NodeLifecycle::Suspended => "suspend",
        gos_protocol::NodeLifecycle::Terminated => "term",
        gos_protocol::NodeLifecycle::Faulted => "fault",
    }
}

/// Parse a decimal string into a u64 epoch number, no_std-compatible.
/// Returns None if the input is empty or contains any non-ASCII-digit character.
pub(crate) fn parse_epoch_decimal(s: &str) -> Option<u64> {
    if s.is_empty() { return None; }
    let mut val: u64 = 0;
    for b in s.bytes() {
        if b < b'0' || b > b'9' { return None; }
        val = val.saturating_mul(10).saturating_add((b - b'0') as u64);
    }
    Some(val)
}

/// Parse an edge-type filter word from the `edges <type>` command.
fn parse_edge_type_filter(s: &str) -> Option<RuntimeEdgeType> {
    match s.trim() {
        "call"   => Some(RuntimeEdgeType::Call),
        "spawn"  => Some(RuntimeEdgeType::Spawn),
        "depend" => Some(RuntimeEdgeType::Depend),
        "signal" => Some(RuntimeEdgeType::Signal),
        "return" => Some(RuntimeEdgeType::Return),
        "mount"  => Some(RuntimeEdgeType::Mount),
        "sync"   => Some(RuntimeEdgeType::Sync),
        "stream" => Some(RuntimeEdgeType::Stream),
        "use"    => Some(RuntimeEdgeType::Use),
        _ => None,
    }
}

fn node_lifecycle_label(lc: gos_protocol::NodeLifecycle) -> &'static str {
    match lc {
        gos_protocol::NodeLifecycle::Discovered  => "discovered",
        gos_protocol::NodeLifecycle::Loaded      => "loaded",
        gos_protocol::NodeLifecycle::Registered  => "registered",
        gos_protocol::NodeLifecycle::Allocated   => "allocated",
        gos_protocol::NodeLifecycle::Ready       => "ready",
        gos_protocol::NodeLifecycle::Running     => "running",
        gos_protocol::NodeLifecycle::Waiting     => "waiting",
        gos_protocol::NodeLifecycle::Suspended   => "suspended",
        gos_protocol::NodeLifecycle::Faulted     => "faulted",
        gos_protocol::NodeLifecycle::Terminated  => "terminated",
    }
}

fn module_lifecycle_label(state: gos_protocol::ModuleLifecycle) -> &'static str {
    match state {
        gos_protocol::ModuleLifecycle::Installed => "installed",
        gos_protocol::ModuleLifecycle::Validated => "validated",
        gos_protocol::ModuleLifecycle::Mapped => "mapped",
        gos_protocol::ModuleLifecycle::Instantiated => "instantiated",
        gos_protocol::ModuleLifecycle::Running => "running",
        gos_protocol::ModuleLifecycle::Quiescing => "quiescing",
        gos_protocol::ModuleLifecycle::Stopped => "stopped",
        gos_protocol::ModuleLifecycle::Faulted => "faulted",
    }
}

fn module_fault_policy_label(policy: gos_protocol::ModuleFaultPolicy) -> &'static str {
    match policy {
        gos_protocol::ModuleFaultPolicy::FaultKernelDegraded => "kernel-degrade",
        gos_protocol::ModuleFaultPolicy::Restart => "restart",
        gos_protocol::ModuleFaultPolicy::RestartAlways => "restart-always",
        gos_protocol::ModuleFaultPolicy::Manual => "manual",
    }
}

fn instance_lifecycle_label(state: gos_protocol::NodeInstanceLifecycle) -> &'static str {
    match state {
        gos_protocol::NodeInstanceLifecycle::Allocated => "allocated",
        gos_protocol::NodeInstanceLifecycle::Ready => "ready",
        gos_protocol::NodeInstanceLifecycle::Running => "running",
        gos_protocol::NodeInstanceLifecycle::WaitingClaim => "waiting-claim",
        gos_protocol::NodeInstanceLifecycle::Suspended => "suspended",
        gos_protocol::NodeInstanceLifecycle::Stopped => "stopped",
        gos_protocol::NodeInstanceLifecycle::Faulted => "faulted",
    }
}

fn entry_policy_label(policy: gos_protocol::EntryPolicy) -> &'static str {
    match policy {
        gos_protocol::EntryPolicy::Manual => "manual",
        gos_protocol::EntryPolicy::Bootstrap => "bootstrap",
        gos_protocol::EntryPolicy::OnDemand => "ondemand",
        gos_protocol::EntryPolicy::Background => "bg",
    }
}

fn edge_type_label(edge_type: gos_protocol::RuntimeEdgeType) -> &'static str {
    match edge_type {
        gos_protocol::RuntimeEdgeType::Call => "call",
        gos_protocol::RuntimeEdgeType::Spawn => "spawn",
        gos_protocol::RuntimeEdgeType::Depend => "depend",
        gos_protocol::RuntimeEdgeType::Signal => "signal",
        gos_protocol::RuntimeEdgeType::Return => "return",
        gos_protocol::RuntimeEdgeType::Mount => "mount",
        gos_protocol::RuntimeEdgeType::Sync => "sync",
        gos_protocol::RuntimeEdgeType::Stream => "stream",
        gos_protocol::RuntimeEdgeType::Use => "use",
        gos_protocol::RuntimeEdgeType::Link => "link",
    }
}

fn edge_direction_label(direction: GraphEdgeDirection) -> &'static str {
    match direction {
        GraphEdgeDirection::Outbound => "OUT",
        GraphEdgeDirection::Inbound => "IN ",
    }
}

fn graph_mode_label(mode: u8) -> &'static str {
    match mode {
        GRAPH_MODE_OVERVIEW => "overview",
        GRAPH_MODE_NODE_LIST => "nodes",
        GRAPH_MODE_EDGE_LIST => "edges",
        GRAPH_MODE_NODE_DETAIL => "node",
        GRAPH_MODE_EDGE_DETAIL => "edge",
        GRAPH_MODE_INFO => "graph",
        _ => "command",
    }
}

fn graph_context_label(context: u8) -> &'static str {
    match context {
        GRAPH_CTX_OVERVIEW => "overview",
        GRAPH_CTX_NODE => "node",
        GRAPH_CTX_EDGE => "edge",
        GRAPH_CTX_METRICS => "metrics",
        _ => "none",
    }
}

fn ai_panel_byte(byte: u8) -> u8 {
    if byte.is_ascii_graphic() || byte == b' ' {
        byte
    } else if byte >= 0x80 {
        b'#'
    } else {
        b' '
    }
}

fn push_ai_line(state: &mut ShellState, bytes: &[u8]) {
    for idx in 1..AI_PANEL_LINES {
        state.ai_lines[idx - 1] = state.ai_lines[idx];
        state.ai_line_lens[idx - 1] = state.ai_line_lens[idx];
    }

    let mut line = [0u8; AI_PANEL_LINE_WIDTH];
    let mut len = 0usize;
    for byte in bytes.iter().copied().take(AI_PANEL_LINE_WIDTH) {
        line[len] = ai_panel_byte(byte);
        len += 1;
    }

    state.ai_lines[AI_PANEL_LINES - 1] = line;
    state.ai_line_lens[AI_PANEL_LINES - 1] = len as u8;
}

fn push_ai_text(state: &mut ShellState, text: &str) {
    push_ai_line(state, text.as_bytes());
}

fn flush_ai_stream(state: &mut ShellState) {
    let len = state.ai_stream_len as usize;
    if len == 0 {
        return;
    }

    let mut line = [0u8; AI_PANEL_LINE_WIDTH];
    for (idx, byte) in state.ai_stream[..len].iter().enumerate() {
        line[idx] = *byte;
    }
    push_ai_line(state, &line[..len]);
    state.ai_stream = [0; AI_PANEL_LINE_WIDTH];
    state.ai_stream_len = 0;
}

fn append_ai_stream_byte(state: &mut ShellState, byte: u8) {
    if byte == b'\r' {
        return;
    }
    if byte == b'\n' {
        flush_ai_stream(state);
        return;
    }

    let len = state.ai_stream_len as usize;
    if len < AI_PANEL_LINE_WIDTH {
        state.ai_stream[len] = ai_panel_byte(byte);
        state.ai_stream_len += 1;
    }
}

fn seed_ai_panel(state: &mut ShellState) {
    clear_ai_panel(state);
    push_ai_text(state, "sys> ai control online");
    push_ai_text(state, "sys> ask <text> to steer");
    push_ai_text(state, "sys> ^A adds api key");
}

fn ime_mode_label(lang: u8) -> &'static str {
    if lang == IME_MODE_ZH_PINYIN {
        "zh-py"
    } else {
        "en-us"
    }
}

fn sync_input_lang(sink: &ConsoleSink, state: &mut ShellState, lang: u8) -> bool {
    if !emit_target_signal(
        sink,
        state.ime_target,
        Signal::Control {
            cmd: IME_CONTROL_SET_MODE,
            val: lang,
        },
    ) {
        return false;
    }

    state.input_lang = lang;
    clear_ime_preview(state);
    true
}

fn commit_ime_preview(sink: &ConsoleSink, state: &mut ShellState, selector: u8) {
    if state.ime_preview_len == 0 {
        return;
    }
    let _ = emit_target_signal(
        sink,
        state.ime_target,
        Signal::Data {
            from: sink.from,
            byte: selector,
        },
    );
    clear_ime_preview(state);
}

fn is_ascii_punctuation(byte: u8) -> bool {
    matches!(
        byte,
        b'.' | b',' | b';' | b':' | b'!' | b'?' | b'(' | b')' | b'[' | b']' | b'{' | b'}'
            | b'"' | b'\'' | b'-' | b'_' | b'/' | b'\\' | b'@' | b'#' | b'$' | b'%'
            | b'^' | b'&' | b'*' | b'+' | b'='
    )
}

fn set_color(sink: &ConsoleSink, fg: u8, bg: u8) {
    send_ctrl(sink, 1, fg);
    send_ctrl(sink, 2, bg);
}

fn command_display_bytes(state: &ShellState, out: &mut [u8; 128]) -> usize {
    let mut written = 0usize;
    let mut idx = 0usize;
    while idx < state.len && idx < state.buffer.len() && written < out.len() {
        let byte = state.buffer[idx];
        if byte.is_ascii() {
            if byte >= 0x20 {
                out[written] = byte;
                written += 1;
            }
            idx += 1;
            continue;
        }

        if (byte & 0xC0) != 0x80 {
            out[written] = b'#';
            written += 1;
        }
        idx += 1;
    }
    written
}

fn restore_graph_nav_state(sink: &ConsoleSink, state: &mut ShellState, snapshot: GraphNavState) {
    state.selected_node = snapshot.selected_node;
    state.selected_edge = snapshot.selected_edge;
    state.graph_mode = snapshot.graph_mode;
    state.graph_context = snapshot.graph_context;
    state.graph_offset = snapshot.graph_offset;
    state.graph_total = snapshot.graph_total;

    match snapshot.graph_mode {
        GRAPH_MODE_NONE => {
            clear_command_area(sink);
            redraw_footer(sink, state, false);
            focus_footer_input(sink, state);
        }
        GRAPH_MODE_OVERVIEW => render_graph_overview(sink, state, snapshot.graph_offset),
        GRAPH_MODE_NODE_LIST => render_node_list(sink, state, snapshot.graph_offset),
        GRAPH_MODE_EDGE_LIST => render_edge_list(sink, state, snapshot.graph_offset),
        GRAPH_MODE_NODE_DETAIL => {
            if snapshot.selected_edge.is_some() && snapshot.graph_total == 2 {
                render_nodes_for_selected_edge(sink, state);
            } else if let Some(vector) = snapshot.selected_node {
                render_node_detail(sink, state, vector);
            } else {
                render_graph_overview(sink, state, 0);
            }
        }
        GRAPH_MODE_EDGE_DETAIL => {
            if let Some(vector) = snapshot.selected_edge {
                render_edge_detail(sink, state, vector);
            } else {
                render_graph_overview(sink, state, 0);
            }
        }
        GRAPH_MODE_INFO => {
            if state.graph_context == GRAPH_CTX_METRICS {
                render_metrics(sink, state);
            } else {
                render_where(sink, state);
            }
        }
        _ => {}
    }
}

fn begin_graph_command(sink: &ConsoleSink, state: &mut ShellState) {
    state.len = 0;
    clear_command_area(sink);
}

fn parse_node_command(cmd: &str) -> Option<VectorAddress> {
    let trimmed = cmd.trim();
    let payload = trimmed.strip_prefix("node ")?;
    VectorAddress::parse(payload.trim())
}

fn is_vector_wrapper_char(ch: char) -> bool {
    matches!(ch, '\'' | '"' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';')
}

fn parse_edge_vector_payload(payload: &str) -> Option<EdgeVector> {
    for raw in payload.split_ascii_whitespace() {
        let token = raw.trim_matches(is_vector_wrapper_char);
        let token = token
            .strip_prefix("vector=")
            .or_else(|| token.strip_prefix("vector:"))
            .or_else(|| token.strip_prefix("vec="))
            .or_else(|| token.strip_prefix("vec:"))
            .unwrap_or(token);
        let token = token.trim_matches(is_vector_wrapper_char);
        let token = token.strip_prefix("e:").unwrap_or(token);
        if let Some(vector) = EdgeVector::parse(token.trim_matches(is_vector_wrapper_char)) {
            return Some(vector);
        }
    }
    None
}

fn parse_edge_command(cmd: &str) -> Option<EdgeVector> {
    let trimmed = cmd.trim();
    let payload = trimmed.strip_prefix("edge ")?;
    parse_edge_vector_payload(payload.trim())
}

fn graph_page_stride(state: &ShellState) -> usize {
    match state.graph_mode {
        GRAPH_MODE_OVERVIEW => GRAPH_OVERVIEW_ITEMS,
        GRAPH_MODE_NODE_LIST | GRAPH_MODE_EDGE_LIST => GRAPH_PAGE_ITEMS,
        _ => GRAPH_PAGE_ITEMS,
    }
}

fn graph_page_offset_for_next(state: &ShellState) -> usize {
    normalize_page_offset(state.graph_offset + graph_page_stride(state), state.graph_total)
}

fn graph_page_offset_for_prev(state: &ShellState) -> usize {
    state.graph_offset.saturating_sub(graph_page_stride(state))
}

fn show_by_context(sink: &ConsoleSink, state: &mut ShellState, reset_offset: bool) {
    let offset = if reset_offset { 0 } else { state.graph_offset };
    match state.graph_context {
        GRAPH_CTX_NODE => render_edge_list(sink, state, offset),
        GRAPH_CTX_EDGE => render_nodes_for_selected_edge(sink, state),
        _ => render_graph_overview(sink, state, offset),
    }
}

fn handle_graph_page_key(sink: &ConsoleSink, state: &mut ShellState, byte: u8) -> bool {
    if state.menu_mode != MENU_MODE_COMMAND {
        return false;
    }
    match byte {
        INPUT_KEY_PAGE_UP => {
            if matches!(state.graph_mode, GRAPH_MODE_OVERVIEW | GRAPH_MODE_NODE_LIST | GRAPH_MODE_EDGE_LIST) {
                begin_graph_command(sink, state);
                render_graph_prev_page(sink, state);
                return true;
            }
        }
        INPUT_KEY_PAGE_DOWN => {
            if matches!(state.graph_mode, GRAPH_MODE_OVERVIEW | GRAPH_MODE_NODE_LIST | GRAPH_MODE_EDGE_LIST) {
                begin_graph_command(sink, state);
                render_graph_next_page(sink, state);
                return true;
            }
        }
        _ => {}
    }
    false
}

fn handle_command_history_key(sink: &ConsoleSink, state: &mut ShellState, byte: u8) -> bool {
    if state.menu_mode != MENU_MODE_COMMAND {
        return false;
    }

    let changed = match byte {
        INPUT_KEY_UP => command_history_prev(state),
        INPUT_KEY_DOWN => command_history_next(state),
        _ => false,
    };

    if changed {
        redraw_footer(sink, state, false);
        focus_footer_input(sink, state);
    }

    changed
}

fn handle_graph_command(sink: &ConsoleSink, state: &mut ShellState, cmd: &str) -> bool {
    if cmd == "back" {
        if state.graph_mode == GRAPH_MODE_NONE {
            return false;
        }
        begin_graph_command(sink, state);
        if let Some(snapshot) = pop_graph_nav_state(state) {
            restore_graph_nav_state(sink, state, snapshot);
        } else {
            render_graph_notice(sink, state, "GRAPH BACK", "no previous graph view", "", 12);
        }
        return true;
    }
    if cmd == "show" {
        begin_graph_command(sink, state);
        push_graph_nav_state(state);
        show_by_context(sink, state, true);
        return true;
    }
    if cmd == "show next" {
        begin_graph_command(sink, state);
        if state.graph_mode == GRAPH_MODE_NONE {
            push_graph_nav_state(state);
            render_graph_overview(sink, state, GRAPH_OVERVIEW_ITEMS);
        } else {
            render_graph_next_page(sink, state);
        }
        return true;
    }
    if cmd == "show prev" {
        begin_graph_command(sink, state);
        if state.graph_mode == GRAPH_MODE_NONE {
            push_graph_nav_state(state);
            render_graph_overview(sink, state, 0);
        } else {
            render_graph_prev_page(sink, state);
        }
        return true;
    }
    if cmd == "show mutations" {
        begin_graph_command(sink, state);
        push_graph_nav_state(state);
        render_mutations_overview(sink, state);
        return true;
    }
    if cmd == "node" {
        begin_graph_command(sink, state);
        if let Some(vector) = state.selected_node {
            push_graph_nav_state(state);
            render_node_detail(sink, state, vector);
        } else {
            render_graph_notice(sink, state, "NODE DETAIL", "no node selected", "use node <vector> first", 12);
        }
        return true;
    }
    if cmd == "edge" {
        begin_graph_command(sink, state);
        if let Some(vector) = state.selected_edge {
            push_graph_nav_state(state);
            render_edge_detail(sink, state, vector);
        } else {
            render_graph_notice(sink, state, "EDGE DETAIL", "no edge selected", "use edge <vector> or show from node", 12);
        }
        return true;
    }
    if cmd == "edge next" {
        begin_graph_command(sink, state);
        if state.graph_mode == GRAPH_MODE_EDGE_LIST {
            render_graph_next_page(sink, state);
        } else {
            if state.selected_node.is_some() {
                push_graph_nav_state(state);
            }
            render_edge_list(sink, state, GRAPH_PAGE_ITEMS);
        }
        return true;
    }
    if cmd == "edge prev" {
        begin_graph_command(sink, state);
        if state.graph_mode == GRAPH_MODE_EDGE_LIST {
            render_graph_prev_page(sink, state);
        } else {
            if state.selected_node.is_some() {
                push_graph_nav_state(state);
            }
            render_edge_list(sink, state, 0);
        }
        return true;
    }
    if cmd == "where" {
        begin_graph_command(sink, state);
        push_graph_nav_state(state);
        render_where(sink, state);
        return true;
    }
    if cmd == "metrics" {
        begin_graph_command(sink, state);
        push_graph_nav_state(state);
        render_metrics(sink, state);
        return true;
    }
    if cmd == "select clear" {
        clear_graph_selection(state);
        clear_command_area(sink);
        redraw_footer(sink, state, false);
        focus_footer_input(sink, state);
        return true;
    }
    if cmd == "activate" {
        begin_graph_command(sink, state);
        if let Some(vector) = state.selected_node {
            match gos_runtime::activate(vector) {
                Ok(_) => {
                    if is_theme_vector(vector) {
                        let theme = selected_theme();
                        let mut detail = LineBuf::<48>::new();
                        detail.push_str("theme.current -> ");
                        detail.push_vector(theme_vector(theme));
                        let message = core::str::from_utf8(detail.as_slice()).unwrap_or("theme link applied");
                        render_graph_notice(sink, state, "ACTIVATE", "theme relation applied", message, 10);
                    } else {
                        render_graph_notice(sink, state, "ACTIVATE", "node activation completed", "run node or show to refresh summaries", 10);
                    }
                }
                Err(_) => render_graph_notice(sink, state, "ACTIVATE", "node activation failed", "selected node is not activatable", 12),
            }
        } else {
            render_graph_notice(sink, state, "ACTIVATE", "no node selected", "use node <vector> first", 12);
        }
        return true;
    }
    if cmd == "spawn" {
        begin_graph_command(sink, state);
        if let Some(vector) = state.selected_node {
            match gos_runtime::post_signal(vector, Signal::Spawn { payload: 0 }) {
                Ok(_) => {
                    gos_runtime::pump();
                    render_graph_notice(sink, state, "SPAWN", "spawn signal dispatched", "run node or show to refresh summaries", 10);
                }
                Err(_) => render_graph_notice(sink, state, "SPAWN", "spawn dispatch failed", "selected node rejected the signal", 12),
            }
        } else {
            render_graph_notice(sink, state, "SPAWN", "no node selected", "use node <vector> first", 12);
        }
        return true;
    }
    if cmd == "vk" {
        begin_graph_command(sink, state);
        match gos_runtime::post_signal(
            gos_protocol::vectors::SVC_VK,
            Signal::Control { cmd: gos_protocol::VK_CONTROL_REPORT, val: 0 },
        ) {
            Ok(_) => {
                gos_runtime::pump();
                render_graph_notice(sink, state, "VK", "live graph frame dispatched", "run tools/gfx-bridge.py to view the graph surface", 10);
            }
            Err(_) => render_graph_notice(sink, state, "VK", "visual bridge unavailable", "k-vk-host did not accept the frame", 12),
        }
        return true;
    }
    if let Some(edge_vector) = parse_edge_command(cmd) {
        begin_graph_command(sink, state);
        push_graph_nav_state(state);
        render_edge_detail(sink, state, edge_vector);
        return true;
    }
    if let Some(vector) = parse_node_command(cmd) {
        begin_graph_command(sink, state);
        push_graph_nav_state(state);
        render_node_detail(sink, state, vector);
        return true;
    }
    false
}

fn starts_with_ci(text: &str, needle: &str) -> bool {
    let text = text.as_bytes();
    let needle = needle.as_bytes();
    if needle.len() > text.len() {
        return false;
    }
    for idx in 0..needle.len() {
        if !text[idx].eq_ignore_ascii_case(&needle[idx]) {
            return false;
        }
    }
    true
}

fn looks_like_cypher_query(cmd: &str) -> bool {
    let trimmed = cmd.trim_start();
    starts_with_ci(trimmed, "match ")
        || starts_with_ci(trimmed, "match(")
        || trimmed.eq_ignore_ascii_case("match")
}

fn dispatch_cypher_query(sink: &ConsoleSink, state: &mut ShellState, query: &str) -> bool {
    if state.cypher_target == 0 {
        set_color(sink, 12, 0);
        print_str(sink, " cypher node unresolved\n");
        return false;
    }

    if !emit_target_signal(
        sink,
        state.cypher_target,
        Signal::Control {
            cmd: CYPHER_CONTROL_QUERY_BEGIN,
            val: 0,
        },
    ) {
        set_color(sink, 12, 0);
        print_str(sink, " cypher lane refused query begin\n");
        return false;
    }

    for byte in query.bytes() {
        if !emit_target_signal(
            sink,
            state.cypher_target,
            Signal::Data {
                from: sink.from,
                byte,
            },
        ) {
            set_color(sink, 12, 0);
            print_str(sink, " cypher lane dropped query payload\n");
            return false;
        }
    }

    if !emit_target_signal(
        sink,
        state.cypher_target,
        Signal::Control {
            cmd: CYPHER_CONTROL_QUERY_COMMIT,
            val: 0,
        },
    ) {
        set_color(sink, 12, 0);
        print_str(sink, " cypher lane refused query commit\n");
        return false;
    }

    gos_runtime::pump();
    true
}

fn dispatch_cuda_submit(sink: &ConsoleSink, state: &mut ShellState, job: &str) -> bool {
    if state.cuda_target == 0 {
        set_color(sink, 12, 0);
        print_str(sink, " cuda bridge unresolved\n");
        return false;
    }

    if !emit_target_signal(
        sink,
        state.cuda_target,
        Signal::Control {
            cmd: CUDA_CONTROL_JOB_BEGIN,
            val: 0,
        },
    ) {
        set_color(sink, 12, 0);
        print_str(sink, " cuda bridge refused job begin\n");
        return false;
    }

    for byte in job.bytes() {
        if !emit_target_signal(
            sink,
            state.cuda_target,
            Signal::Data {
                from: sink.from,
                byte,
            },
        ) {
            set_color(sink, 12, 0);
            print_str(sink, " cuda bridge dropped job payload\n");
            return false;
        }
    }

    if !emit_target_signal(
        sink,
        state.cuda_target,
        Signal::Control {
            cmd: CUDA_CONTROL_JOB_COMMIT,
            val: 0,
        },
    ) {
        set_color(sink, 12, 0);
        print_str(sink, " cuda bridge refused job commit\n");
        return false;
    }

    gos_runtime::pump();
    true
}

fn focus_footer_input(sink: &ConsoleSink, state: &ShellState) {
    let col = if state.menu_mode == MENU_MODE_AI_API {
        let visible_width = SCREEN_WIDTH.saturating_sub(22);
        let visible_len = state.api_edit_len.min(visible_width);
        if state.api_edit_len > visible_width {
            23 + visible_len
        } else {
            20 + visible_len
        }
    } else {
        let mut visible = [0u8; 128];
        let visible_len = command_display_bytes(state, &mut visible);
        let available = SCREEN_WIDTH.saturating_sub(9);
        let shown_len = visible_len.min(available);
        8 + shown_len
    };
    goto(sink, FOOTER_INPUT_ROW, col.min(SCREEN_WIDTH - 1));
    set_color(sink, WABI_MOON, WABI_INK);
}

fn restore_output_cursor(sink: &ConsoleSink) {
    restore_cursor(sink, 1);
}

fn save_output_cursor(sink: &ConsoleSink) {
    save_cursor(sink, 1);
}

fn echo_command_line(sink: &ConsoleSink, state: &ShellState) {
    if state.len == 0 {
        return;
    }

    let mut visible = [0u8; 128];
    let visible_len = command_display_bytes(state, &mut visible);
    set_color(sink, WABI_TEA, WABI_INK);
    print_str(sink, "> ");
    set_color(sink, WABI_MOON, WABI_INK);
    if visible_len > 0 {
        let text = core::str::from_utf8(&visible[..visible_len]).unwrap_or("");
        print_str(sink, text);
    }
    print_str(sink, "\n");
}

fn enter_ai_api_mode(sink: &ConsoleSink, state: &mut ShellState) {
    state.menu_mode = MENU_MODE_AI_API;
    state.api_buffer = [0; 128];
    state.api_edit_len = 0;
    state.len = 0;
    redraw_footer(sink, state, false);
}

fn exit_ai_api_mode(sink: &ConsoleSink, state: &mut ShellState, message: &str, fg: u8) {
    state.menu_mode = MENU_MODE_COMMAND;
    restore_cursor(sink, 1);
    print_str(sink, "\n");
    set_color(sink, fg, 0);
    print_str(sink, message);
    print_str(sink, "\n");
    save_cursor(sink, 1);
    redraw_ai_panel(sink, state, true);
    redraw_footer(sink, state, false);
    focus_footer_input(sink, state);
}

fn commit_ai_api(sink: &ConsoleSink, state: &mut ShellState) -> bool {
    if !emit_target_signal(sink, state.ai_target, Signal::Control { cmd: AI_CONTROL_API_BEGIN, val: 0 }) {
        return false;
    }

    for byte in &state.api_buffer[..state.api_edit_len] {
        if !emit_target_signal(sink, state.ai_target, Signal::Data { from: sink.from, byte: *byte }) {
            return false;
        }
    }

    if !emit_target_signal(sink, state.ai_target, Signal::Control { cmd: AI_CONTROL_API_COMMIT, val: 0 }) {
        return false;
    }

    state.api_len = state.api_edit_len;
    state.api_configured = u8::from(state.api_len > 0);
    if state.api_configured != 0 {
        push_ai_text(state, "sys> api key armed");
    }
    true
}

fn print_num_inline(sink: &ConsoleSink, mut value: usize) {
    let mut buf = [0u8; 20];
    let mut len = 0usize;
    if value == 0 {
        buf[0] = b'0';
        len = 1;
    } else {
        while value > 0 {
            buf[len] = b'0' + (value % 10) as u8;
            value /= 10;
            len += 1;
        }
    }

    while len > 0 {
        len -= 1;
        print_byte(sink, buf[len]);
    }
}

fn print_hex32_inline(sink: &ConsoleSink, value: u32) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let bytes = value.to_be_bytes();
    for b in bytes {
        print_byte(sink, HEX[(b >> 4) as usize]);
        print_byte(sink, HEX[(b & 0xF) as usize]);
    }
}

fn resolve_capability_target(
    ctx: *mut ExecutorContext,
    namespace: &'static [u8],
    capability: &'static [u8],
) -> u64 {
    let ctx_ref = unsafe { &*ctx };
    let abi = unsafe { &*ctx_ref.abi };
    if let Some(resolve_capability) = abi.resolve_capability {
        unsafe {
            resolve_capability(
                namespace.as_ptr(),
                namespace.len(),
                capability.as_ptr(),
                capability.len(),
            )
        }
    } else {
        0
    }
}

unsafe fn clipboard_state_mut(ctx: *mut ExecutorContext) -> &'static mut ClipboardState {
    let ctx = unsafe { &mut *ctx };
    unsafe { &mut *(ctx.state_ptr as *mut ClipboardState) }
}

fn clipboard_request_allowed(from: u64) -> bool {
    if from == 0 {
        return false;
    }
    clipboard_mounted(VectorAddress::from_u64(from))
}

unsafe extern "C" fn clipboard_on_init(ctx: *mut ExecutorContext) -> ExecStatus {
    unsafe {
        core::ptr::write(
            (*ctx).state_ptr as *mut ClipboardState,
            ClipboardState {
                bytes: [0; CLIPBOARD_MAX_BYTES],
                len: 0,
                capture_from: 0,
                capture_len: 0,
                capture_active: 0,
            },
        );
    }
    CLIPBOARD_BYTES.store(0, Ordering::SeqCst);
    ExecStatus::Done
}

unsafe extern "C" fn clipboard_on_event(
    ctx: *mut ExecutorContext,
    event: *const NodeEvent,
) -> ExecStatus {
    let state = unsafe { clipboard_state_mut(ctx) };
    let signal = packet_to_signal(unsafe { (*event).signal });

    match signal {
        Signal::Call { from } => {
            if !clipboard_request_allowed(from) {
                return ExecStatus::Done;
            }

            let target = VectorAddress::from_u64(from);
            let mut idx = 0usize;
            while idx < state.len {
                let _ = gos_runtime::post_signal(
                    target,
                    Signal::Data {
                        from: CLIPBOARD_NODE_VEC.as_u64(),
                        byte: state.bytes[idx],
                    },
                );
                idx += 1;
            }
            ExecStatus::Done
        }
        Signal::Data { from, byte } => {
            if !clipboard_request_allowed(from) {
                return ExecStatus::Done;
            }

            match byte {
                CLIPBOARD_DATA_BEGIN => {
                    state.capture_from = from;
                    state.capture_len = 0;
                    state.capture_active = 1;
                }
                CLIPBOARD_DATA_COMMIT => {
                    if state.capture_active != 0 && state.capture_from == from {
                        state.len = state.capture_len.min(state.bytes.len());
                        CLIPBOARD_BYTES.store(state.len, Ordering::SeqCst);
                        CLIPBOARD_COMMITS.fetch_add(1, Ordering::SeqCst);
                    }
                    state.capture_active = 0;
                    state.capture_from = 0;
                    state.capture_len = 0;
                }
                CLIPBOARD_DATA_CLEAR => {
                    state.bytes = [0; CLIPBOARD_MAX_BYTES];
                    state.len = 0;
                    state.capture_active = 0;
                    state.capture_from = 0;
                    state.capture_len = 0;
                    CLIPBOARD_BYTES.store(0, Ordering::SeqCst);
                }
                _ => {
                    if state.capture_active != 0
                        && state.capture_from == from
                        && state.capture_len < state.bytes.len()
                    {
                        state.bytes[state.capture_len] = byte;
                        state.capture_len += 1;
                    }
                }
            }
            ExecStatus::Done
        }
        _ => ExecStatus::Done,
    }
}

unsafe extern "C" fn theme_on_resume(ctx: *mut ExecutorContext) -> ExecStatus {
    let vector = unsafe { (*ctx).vector };
    let theme = if vector == THEME_CURRENT_NODE_VEC {
        selected_theme()
    } else if let Some(theme) = theme_kind_for_vector(vector) {
        theme
    } else {
        return ExecStatus::Done;
    };
    let console_target = resolve_capability_target(ctx, b"console", b"write");
    let ctx_ref = unsafe { &*ctx };
    let abi = unsafe { &*ctx_ref.abi };
    let _ = apply_theme_choice_raw(abi, vector.as_u64(), console_target, theme);
    ExecStatus::Done
}

unsafe extern "C" fn shell_on_init(ctx: *mut ExecutorContext) -> ExecStatus {
    let console_target = {
        let ctx_ref = unsafe { &*ctx };
        let abi = unsafe { &*ctx_ref.abi };
        if let Some(resolve_capability) = abi.resolve_capability {
            unsafe {
                resolve_capability(
                    b"console".as_ptr(),
                    b"console".len(),
                    b"write".as_ptr(),
                    b"write".len(),
                )
            }
        } else {
            0
        }
    };

    let ai_target = {
        let ctx_ref = unsafe { &*ctx };
        let abi = unsafe { &*ctx_ref.abi };
        if let Some(resolve_capability) = abi.resolve_capability {
            unsafe {
                resolve_capability(
                    b"ai".as_ptr(),
                    b"ai".len(),
                    b"supervisor".as_ptr(),
                    b"supervisor".len(),
                )
            }
        } else {
            0
        }
    };

    let cypher_target = {
        let ctx_ref = unsafe { &*ctx };
        let abi = unsafe { &*ctx_ref.abi };
        if let Some(resolve_capability) = abi.resolve_capability {
            unsafe {
                resolve_capability(
                    b"cypher".as_ptr(),
                    b"cypher".len(),
                    b"query".as_ptr(),
                    b"query".len(),
                )
            }
        } else {
            0
        }
    };

    let ime_target = {
        let ctx_ref = unsafe { &*ctx };
        let abi = unsafe { &*ctx_ref.abi };
        if let Some(resolve_capability) = abi.resolve_capability {
            unsafe {
                resolve_capability(
                    b"ime".as_ptr(),
                    b"ime".len(),
                    b"control".as_ptr(),
                    b"control".len(),
                )
            }
        } else {
            0
        }
    };

    let net_target = {
        let ctx_ref = unsafe { &*ctx };
        let abi = unsafe { &*ctx_ref.abi };
        if let Some(resolve_capability) = abi.resolve_capability {
            unsafe {
                resolve_capability(
                    b"net".as_ptr(),
                    b"net".len(),
                    b"uplink".as_ptr(),
                    b"uplink".len(),
                )
            }
        } else {
            0
        }
    };

    let cuda_target = {
        let ctx_ref = unsafe { &*ctx };
        let abi = unsafe { &*ctx_ref.abi };
        if let Some(resolve_capability) = abi.resolve_capability {
            unsafe {
                resolve_capability(
                    b"cuda".as_ptr(),
                    b"cuda".len(),
                    b"bridge".as_ptr(),
                    b"bridge".len(),
                )
            }
        } else {
            0
        }
    };

    let clipboard_target = {
        let ctx_ref = unsafe { &*ctx };
        let abi = unsafe { &*ctx_ref.abi };
        if let Some(resolve_capability) = abi.resolve_capability {
            unsafe {
                resolve_capability(
                    b"clipboard".as_ptr(),
                    b"clipboard".len(),
                    b"buffer".as_ptr(),
                    b"buffer".len(),
                )
            }
        } else {
            0
        }
    };

    // Resolve k-chat capability
    let chat_target = {
        let ctx_ref = unsafe { &*ctx };
        let abi = unsafe { &*ctx_ref.abi };
        if let Some(resolve_capability) = abi.resolve_capability {
            unsafe {
                resolve_capability(
                    b"chat".as_ptr(),
                    b"chat".len(),
                    b"bridge".as_ptr(),
                    b"bridge".len(),
                )
            }
        } else {
            0
        }
    };
    CHAT_TARGET.store(chat_target, Ordering::SeqCst);
    CHAT_MODE.store(0, Ordering::SeqCst);

    // Resolve k-nim capability
    let nim_target = {
        let ctx_ref = unsafe { &*ctx };
        let abi = unsafe { &*ctx_ref.abi };
        if let Some(resolve_capability) = abi.resolve_capability {
            unsafe {
                resolve_capability(
                    b"nim".as_ptr(),
                    b"nim".len(),
                    b"inference".as_ptr(),
                    b"inference".len(),
                )
            }
        } else {
            0
        }
    };
    NIM_TARGET.store(nim_target, Ordering::SeqCst);
    NIM_MODE.store(0, Ordering::SeqCst);

    // Resolve k-virtio-gpu capability (ADR-013 discovery skeleton)
    let gpu_target = {
        let ctx_ref = unsafe { &*ctx };
        let abi = unsafe { &*ctx_ref.abi };
        if let Some(resolve_capability) = abi.resolve_capability {
            unsafe {
                resolve_capability(
                    b"gpu".as_ptr(),
                    b"gpu".len(),
                    b"status".as_ptr(),
                    b"status".len(),
                )
            }
        } else {
            0
        }
    };
    GPU_TARGET.store(gpu_target, Ordering::SeqCst);

    unsafe {
        core::ptr::write(
            (*ctx).state_ptr as *mut ShellState,
            ShellState {
                buffer: [0; 128],
                len: 0,
                selected_node: None,
                selected_edge: None,
                graph_mode: GRAPH_MODE_NONE,
                graph_context: GRAPH_CTX_NONE,
                graph_offset: 0,
                graph_total: 0,
                graph_nav: [GraphNavState::EMPTY; GRAPH_NAV_DEPTH],
                graph_nav_len: 0,
                ai_lines: [[0; AI_PANEL_LINE_WIDTH]; AI_PANEL_LINES],
                ai_line_lens: [0; AI_PANEL_LINES],
                ai_stream: [0; AI_PANEL_LINE_WIDTH],
                ai_stream_len: 0,
                ime_preview: [0; MAX_IME_PREVIEW],
                ime_preview_len: 0,
                ime_utf8_tail: 0,
                command_history: [[0; 128]; COMMAND_HISTORY_ITEMS],
                command_history_lens: [0; COMMAND_HISTORY_ITEMS],
                command_history_len: 0,
                command_history_cursor: 0,
                command_history_active: 0,
                command_history_draft: [0; 128],
                command_history_draft_len: 0,
                api_buffer: [0; 128],
                api_edit_len: 0,
                api_len: 0,
                console_target: if console_target == 0 {
                    VGA_VEC.as_u64()
                } else {
                    console_target
                },
                ime_target,
                ai_target,
                cypher_target,
                net_target,
                cuda_target,
                clipboard_target: if clipboard_target == 0 {
                    CLIPBOARD_NODE_VEC.as_u64()
                } else {
                    clipboard_target
                },
                last_rendered_epoch: 0,
                console_live: 0,
                sigil_frame: 0,
                heartbeat_divider: 0,
                menu_mode: MENU_MODE_COMMAND,
                input_lang: IME_MODE_ASCII,
                api_configured: 0,
                watch_active: 0,
                watch_tick: 0,
                watch_buf_len: 0,
                watch_buf: [0; 64],
            },
        );
    }
    // V2.15: register reactive node props so fire_subscribers encodes the active
    // theme index in DISPLAY_CONTROL_SUBSCRIBE_TRIGGERED signal val.
    let _ = gos_runtime::register_node_prop_u8(THEME_WABI_NODE_ID, DISPLAY_THEME_WABI);
    let _ = gos_runtime::register_node_prop_u8(THEME_SHOJI_NODE_ID, DISPLAY_THEME_SHOJI);
    // V2.56: bind each theme node's primary palette color so the renderer can
    // call node_attr_get(theme_vec) instead of indexing the hardcoded PAL_U32 array.
    // PAL_U32[DISPLAY_THEME_WABI=0]=0x00DB_1C21 (RED), [1]=0x00ED_EDF2 (WHITE).
    let _ = gos_runtime::register_node_prop_u32(THEME_WABI_NODE_ID, 0x00DB_1C21);
    let _ = gos_runtime::register_node_prop_u32(THEME_SHOJI_NODE_ID, 0x00ED_EDF2);
    // V2.62: bind CYAN and GOLD to dedicated palette nodes — all 4 palette entries
    // are now graph-native.  PAL_U32[2]=0x0000_CCFF (CYAN), [3]=0x00FF_CC44 (GOLD).
    let _ = gos_runtime::register_node_prop_u32(PALETTE_CYAN_NODE_ID, 0x0000_CCFF);
    let _ = gos_runtime::register_node_prop_u32(PALETTE_GOLD_NODE_ID, 0x00FF_CC44);
    // Subscribe: k-vga auto-repaints when theme.current Use-edge changes.
    let k_vga_node_id = derive_node_id(PluginId::from_ascii("K_VGA"), "vga.entry");
    let _ = gos_runtime::register_subscribe(THEME_CURRENT_NODE_ID, k_vga_node_id);

    let sink = sink_from_ctx(ctx);
    let _ = apply_theme_choice(&sink, THEME_KIND_WABI);
    seed_ai_panel(unsafe { state_mut(ctx) });
    ExecStatus::Done
}

unsafe extern "C" fn shell_on_event(ctx: *mut ExecutorContext, event: *const NodeEvent) -> ExecStatus {
    // ── Pre-processing: decode signal, classify by source ────────────────────────────
    let Some(input) = (unsafe { pre::prepare(ctx, event) }) else {
        return ExecStatus::Done;
    };
    // ── Main processing: run shell state machine ────────────────────────────────────
    let Some(output) = (unsafe { proc::process(ctx, input) }) else {
        return ExecStatus::Done;
    };
    // ── Post-processing: return ExecStatus to scheduler ─────────────────────────────
    post::emit(output)
}

unsafe extern "C" fn shell_on_suspend(_ctx: *mut ExecutorContext) -> ExecStatus {
    ExecStatus::Done
}

#[cfg(test)]
mod tests {
    use super::{parse_edge_command, parse_edge_vector_payload};
    use gos_protocol::EdgeVector;

    #[test]
    fn parse_edge_command_accepts_plain_vector() {
        assert_eq!(
            parse_edge_command("edge e:17.34.51.68"),
            Some(EdgeVector::new(17, 34, 51, 68))
        );
    }

    #[test]
    fn parse_edge_command_accepts_vector_embedded_in_edge_row_text() {
        assert_eq!(
            parse_edge_command("edge out e:17.34.51.68 call 6.1.0.0 -> 6.1.0.1"),
            Some(EdgeVector::new(17, 34, 51, 68))
        );
    }

    #[test]
    fn parse_edge_payload_accepts_vector_field_wrappers() {
        assert_eq!(
            parse_edge_vector_payload("vector:'e:17.34.51.68'"),
            Some(EdgeVector::new(17, 34, 51, 68))
        );
    }
}
