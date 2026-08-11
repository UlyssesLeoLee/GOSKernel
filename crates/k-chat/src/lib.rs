//! k-chat — AI Chat Bridge Plugin
//!
//! Provides an interactive AI chat session accessible from the GOS shell.
//! User messages are sent over COM2 (0x2F8) to a host-side bridge process
//! (`tools/chat-bridge.py`) which forwards them to a configured AI API.
//! Responses stream back over the same serial link and are rendered to VGA.
//!
//! ## Bridge Protocol (COM2, 115200 8N1)
//!
//! | Direction          | Frame              | Meaning                              |
//! |--------------------|--------------------|------------------------------------- |
//! | Kernel → Bridge    | `GCHAT:<msg>\n`    | Send user message                    |
//! | Bridge → Kernel    | `GRESP:<text>\n`   | One line of AI response text         |
//! | Bridge → Kernel    | `GTOOL:<t>:<a>\n`  | Request kernel tool execution        |
//! | Bridge → Kernel    | `GDONE:\n`         | End of AI turn                       |
//! | Kernel → Bridge    | `GRSLT:<res>\n`    | Tool execution result                |
//!
//! ## Supported Tools
//!
//! | Tool frame          | Action                                |
//! |---------------------|---------------------------------------|
//! | `GTOOL:ping:<ip>`   | Emit `NET_CONTROL_PING` to k-net      |
//! | `GTOOL:net:status`  | Emit `NET_CONTROL_REPORT` to k-net    |
//! | `GTOOL:clear`       | Clear the VGA canvas                  |
//!
// ============================================================
// GOS KERNEL TOPOLOGY — k-chat
//
// MERGE (p:Plugin {id: "K_CHAT", name: "k-chat"})
// SET p.executor = "k_chat::EXECUTOR_ID", p.node_type = "PluginEntry"
// SET p.state_schema = "0x2010"
//
// MERGE (dep_K_VGA:Plugin {id: "K_VGA"})
// MERGE (p)-[:DEPENDS_ON]->(dep_K_VGA)
// MERGE (dep_K_NET:Plugin {id: "K_NET"})
// MERGE (p)-[:DEPENDS_ON]->(dep_K_NET)
//
// MERGE (cap_chat_bridge:Capability {namespace: "chat", name: "bridge"})
// MERGE (p)-[:EXPORTS]->(cap_chat_bridge)
//
// MERGE (cap_console_write:Capability {namespace: "console", name: "write"})
// MERGE (p)-[:IMPORTS]->(cap_console_write)
// MERGE (cap_net_uplink:Capability {namespace: "net", name: "uplink"})
// MERGE (p)-[:IMPORTS]->(cap_net_uplink)
// ============================================================

#![no_std]

mod pre;
mod proc;
mod post;

use core::cell::UnsafeCell;
use core::hint::spin_loop;

use gos_protocol::{
    derive_node_id, signal_to_packet,
    ExecStatus, ExecutorContext, ExecutorId,
    KernelAbi, NodeEvent, NodeExecutorVTable, PluginId,
    Signal, VectorAddress,
    NET_CONTROL_PING, NET_CONTROL_REPORT,
};

// ── Public plugin identity ─────────────────────────────────────────────────────

pub const NODE_VEC: VectorAddress = gos_protocol::vectors::SVC_CHAT;
pub const EXECUTOR_ID: ExecutorId = ExecutorId::from_ascii("native.chat");
pub const EXECUTOR_VTABLE: NodeExecutorVTable = NodeExecutorVTable {
    executor_id: EXECUTOR_ID,
    on_init:     Some(chat_on_init),
    on_event:    Some(chat_on_event),
    on_suspend:  Some(chat_on_suspend),
    on_resume:   None,
    on_teardown: None,
    on_telemetry: None,
};

// ── Plugin constants ───────────────────────────────────────────────────────────

const CHAT_PLUGIN_ID: PluginId = PluginId::from_ascii("K_CHAT");
const CHAT_NODE_ID: gos_protocol::NodeId = derive_node_id(CHAT_PLUGIN_ID, "chat.bridge");

const VGA_VEC: VectorAddress = VectorAddress::new(1, 1, 0, 0);

/// COM2 base I/O port.
const COM2: u16 = 0x2F8;
/// Per-iteration cost of the spin loops below, *empirically measured* via
/// RDTSC straddling a `com2_probe()` call under this project's actual run
/// config (WHPX-accelerated QEMU): 1,000,000 iterations cost 23,664,792,694
/// cycles ⇒ at the ~3 GHz TSC this codebase assumes elsewhere (see
/// `main.rs`'s `/ 3_000` ⇒ µs conversion), that's ≈ 7.9 µs/iteration —
/// roughly 80x slower than a bare `pause` because each `in8`/`out8` on these
/// emulated UART ports takes a VM-exit round trip, not a few cycles. BOTH
/// the pre-PR#2 values (tuned as if ~100 ns/iter ⇒ hung 200+ s with no
/// bridge attached) and PR#2's shrunk values (also tuned as if ~100 ns/iter,
/// just smaller ⇒ ~20-200 µs, far too short to survive a real handshake)
/// were sized against that same wrong assumption. The constants below are
/// derived from the measured ~7.9 µs/iter rate (≈ 23,665 cycles/iter) against
/// sensible wall-clock targets — do not rescale them by guesswork; if the
/// spin body changes, recalibrate with RDTSC rather than assuming a
/// per-iteration cost.
///
/// Bridge detection probe timeout: ~300_000 iters × 7.9 µs ≈ 2.4 s. One-shot
/// check in chat_on_init (no per-frame cost, doesn't affect FPS) — long
/// enough for a host-side Python process to wake from its serial-port read,
/// parse `GHELO:`, and reply `GOKAY:` even under normal OS-scheduling
/// jitter (the exact failure PR #2 review flagged: "the similarly tiny
/// probe window can also miss GOKAY during normal host scheduling"), short
/// enough that booting with no bridge attached isn't painfully delayed.
const PROBE_TIMEOUT: usize = 300_000;
/// Per-line read timeout: ~650_000 iters × 7.9 µs ≈ 5.1 s. Must comfortably
/// outlast real AI-backend latency: collect_bridge_response() calls this
/// right after sending GCHAT, and the Python bridge only emits
/// GRESP:/GDONE: once the AI/backend call completes — milliseconds to
/// seconds later, not µs. Too short here makes the kernel mistake "still
/// thinking" for "end of turn" and silently return with no reply (do not
/// shrink this to "optimize" spin overhead — it bounds wall-clock wait on a
/// slow external process, not CPU-bound work; PR #2 review caught this
/// exact regression — see the calibration note above for why naive
/// iteration-count guesses keep getting this wrong in both directions).
const LINE_TIMEOUT: usize = 650_000;
/// Maximum message buffer (user input).
pub const MSG_BUF_SIZE: usize = 512;
/// Response accumulator size.
pub const RESP_BUF_SIZE: usize = 4096;
/// API key storage.
pub const API_KEY_BUF: usize = 256;

// ── State ──────────────────────────────────────────────────────────────────────

/// API backend selector.
pub const API_OLLAMA:    u8 = 0;
pub const API_OPENAI:    u8 = 1;
pub const API_ANTHROPIC: u8 = 2;

/// All runtime state for the chat plugin.
#[repr(C)]
pub struct ChatState {
    /// VGA console target vector (resolved at init).
    pub console_target: u64,
    /// k-net node vector (resolved at init, used for tool dispatch).
    pub net_target: u64,
    /// Whether COM2 probe succeeded.
    pub com2_ready: u8,
    /// Current user input buffer.
    pub input_buf: [u8; MSG_BUF_SIZE],
    pub input_len: usize,
    /// AI response staging buffer (filled by `collect_bridge_response`).
    pub resp_buf: [u8; RESP_BUF_SIZE],
    pub resp_len: usize,
    /// Stored API key (passed to bridge on each call if non-empty).
    pub api_key: [u8; API_KEY_BUF],
    pub api_key_len: u8,
    // ── Direct HTTP mode (bypasses the COM2 Python bridge) ───────────────────
    /// 0 = COM2 bridge (default), 1 = direct TCP/HTTP via e1000
    pub http_mode: u8,
    /// API backend: 0=ollama, 1=openai, 2=anthropic
    pub api_type: u8,
    /// Model name for direct-HTTP mode.
    pub model: [u8; 64],
    pub model_len: u8,
    /// Destination IP for direct HTTP (default: QEMU gateway 10.0.2.2).
    pub http_host_ip: [u8; 4],
    /// Destination port for direct HTTP (default: 11434 for Ollama).
    pub http_port: u16,
    // ── Streaming mode ────────────────────────────────────────────────────────
    /// 0=none, 1=streaming api_key, 2=streaming model name.
    pub streaming_mode: u8,
}

/// DMA-safe static wrapper (same pattern as k-net).
struct ChatCell<T>(UnsafeCell<T>);
// SAFETY: uniprocessor cooperative kernel — no concurrent access.
unsafe impl<T> Sync for ChatCell<T> {}

static CHAT_STATE: ChatCell<ChatState> = ChatCell(UnsafeCell::new(ChatState {
    console_target: 0,
    net_target: 0,
    com2_ready: 0,
    input_buf: [0u8; MSG_BUF_SIZE],
    input_len: 0,
    resp_buf: [0u8; RESP_BUF_SIZE],
    resp_len: 0,
    api_key: [0u8; API_KEY_BUF],
    api_key_len: 0,
    http_mode: 0,
    api_type: API_OLLAMA,
    model: [0u8; 64],
    model_len: 0,
    http_host_ip: [10, 0, 2, 2], // QEMU SLIRP gateway = host 127.0.0.1
    http_port: 11434,
    streaming_mode: 0,
}));

// ── State accessors ────────────────────────────────────────────────────────────

pub(crate) unsafe fn state_mut(_ctx: *mut ExecutorContext) -> &'static mut ChatState {
    unsafe { &mut *CHAT_STATE.0.get() }
}

// ── Console helpers ────────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
pub(crate) struct ConsoleSink {
    target: u64,
    from:   u64,
    abi:    &'static KernelAbi,
}

pub(crate) fn sink_from_ctx(ctx: *mut ExecutorContext) -> ConsoleSink {
    let ctx_ref = unsafe { &*ctx };
    let abi     = unsafe { &*ctx_ref.abi };
    let state   = unsafe { &*CHAT_STATE.0.get() };
    ConsoleSink {
        target: if state.console_target != 0 { state.console_target } else { VGA_VEC.as_u64() },
        from:   ctx_ref.vector.as_u64(),
        abi,
    }
}

pub(crate) fn print_byte(sink: &ConsoleSink, byte: u8) {
    if let Some(emit) = sink.abi.emit_signal {
        let pkt = signal_to_packet(Signal::Data { from: sink.from, byte });
        unsafe { let _ = emit(sink.target, pkt); }
    }
}

pub(crate) fn print_str(sink: &ConsoleSink, s: &str) {
    for b in s.bytes() { print_byte(sink, b); }
}

pub(crate) fn print_bytes(sink: &ConsoleSink, bytes: &[u8]) {
    for &b in bytes { print_byte(sink, b); }
}

pub(crate) fn set_color(sink: &ConsoleSink, fg: u8, bg: u8) {
    if let Some(emit) = sink.abi.emit_signal {
        unsafe {
            let _ = emit(sink.target, signal_to_packet(Signal::Control { cmd: 1, val: fg }));
            let _ = emit(sink.target, signal_to_packet(Signal::Control { cmd: 2, val: bg }));
        }
    }
}

pub(crate) fn clear_canvas(sink: &ConsoleSink) {
    if let Some(emit) = sink.abi.emit_signal {
        unsafe { let _ = emit(sink.target, signal_to_packet(Signal::Control { cmd: 7, val: 0 })); }
    }
}

fn emit_to(abi: &KernelAbi, target: u64, signal: Signal) {
    if target == 0 { return; }
    if let Some(emit) = abi.emit_signal {
        unsafe { let _ = emit(target, signal_to_packet(signal)); }
    }
}

// ── COM2 low-level I/O ─────────────────────────────────────────────────────────

#[inline(always)]
unsafe fn out8(port: u16, val: u8) {
    unsafe {
        core::arch::asm!(
            "out dx, al",
            in("dx") port, in("al") val,
            options(nostack, preserves_flags)
        );
    }
}

#[inline(always)]
unsafe fn in8(port: u16) -> u8 {
    let v: u8;
    unsafe {
        core::arch::asm!(
            "in al, dx",
            out("al") v, in("dx") port,
            options(nostack, preserves_flags)
        );
    }
    v
}

/// Initialise COM2 at 115200 8N1 with FIFOs enabled.
fn com2_init() {
    unsafe {
        out8(COM2 + 1, 0x00); // disable interrupts
        out8(COM2 + 3, 0x80); // enable DLAB
        out8(COM2, 0x01); // divisor LSB → 115200 baud
        out8(COM2 + 1, 0x00); // divisor MSB
        out8(COM2 + 3, 0x03); // 8-N-1
        out8(COM2 + 2, 0xC7); // enable + clear FIFOs, 14-byte threshold
        out8(COM2 + 4, 0x0B); // RTS + DTR + OUT2
    }
}

/// Returns `true` if a byte is waiting in the RX FIFO.
#[inline(always)]
fn com2_rx_ready() -> bool {
    unsafe { in8(COM2 + 5) & 0x01 != 0 }
}

/// Returns `true` if the TX holding register is empty (ready to send).
#[inline(always)]
fn com2_tx_ready() -> bool {
    unsafe { in8(COM2 + 5) & 0x20 != 0 }
}

/// Blocking single-byte write to COM2.
fn com2_write_byte(b: u8) {
    let mut spins = 0usize;
    while !com2_tx_ready() {
        spin_loop();
        spins += 1;
        // ~100_000 iters x 7.9 us/iter (see PROBE_TIMEOUT's calibration note)
        // ~= 0.8 s. THR empties in microseconds on real/emulated UARTs alike,
        // so this only ever spins on a genuinely wedged line — give up well
        // before that becomes a user-visible multi-second hang.
        if spins > 100_000 { return; } // TX stuck — give up
    }
    unsafe { out8(COM2, b); }
}

/// Write `prefix` + `msg` + `\n` to COM2.
/// Strips embedded newlines from `msg` to keep frames single-line.
pub(crate) fn com2_write_line(prefix: &[u8], msg: &[u8]) {
    for &b in prefix { com2_write_byte(b); }
    for &b in msg {
        if b != b'\n' && b != b'\r' { com2_write_byte(b); }
    }
    com2_write_byte(b'\n');
}

/// Read one byte with a per-iteration spin budget.
/// Returns `None` on timeout.
/// Budget is decremented on every iteration so a floating bus (LSR=0xFF,
/// DR=1 always) cannot produce an infinite loop.
fn com2_read_byte_timed(budget: &mut usize) -> Option<u8> {
    loop {
        if *budget == 0 { return None; }
        *budget -= 1;
        if com2_rx_ready() {
            return Some(unsafe { in8(COM2) });
        }
        spin_loop();
    }
}

/// Read one complete `\n`-terminated line from COM2 into `dst`.
/// Returns the number of bytes written (0 on timeout before any data).
fn com2_read_line(dst: &mut [u8]) -> usize {
    let mut len = 0usize;
    let mut budget = LINE_TIMEOUT;
    loop {
        match com2_read_byte_timed(&mut budget) {
            Some(b'\n') => return len,
            Some(b'\r') => {}
            Some(b) => {
                if len < dst.len() { dst[len] = b; len += 1; }
            }
            None => return len,
        }
    }
}

/// Probe COM2 by sending a `GHELO:\n` and waiting for `GOKAY:\n`.
/// Returns `true` if the bridge acknowledges within `PROBE_TIMEOUT` polls.
fn com2_probe() -> bool {
    com2_write_line(b"GHELO:", b"gos-kernel");
    let mut line = [0u8; 64];
    let mut budget = PROBE_TIMEOUT;
    loop {
        if com2_rx_ready() {
            let len = com2_read_line(&mut line);
            if len >= 6 && &line[..6] == b"GOKAY:" {
                return true;
            }
            // Any other response: bridge is alive but speaking different version
            return false;
        }
        if budget == 0 { return false; }
        budget -= 1;
        spin_loop();
    }
}

// ── Bridge response collection ─────────────────────────────────────────────────

/// Process `GTOOL:<tool>:<arg>` frames inline, emitting kernel signals.
/// Sends a `GRSLT:<result>\n` back to the bridge after each tool.
fn execute_tool(state: &ChatState, abi: &KernelAbi, sink: &ConsoleSink, tool: &[u8]) {
    if tool.starts_with(b"ping:") {
        let ip = &tool[5..];
        set_color(sink, 13, 0); // magenta for tool label
        print_str(sink, "\n[TOOL] ping ");
        print_bytes(sink, ip);
        print_str(sink, " →");
        set_color(sink, 7, 0);
        emit_to(abi, state.net_target, Signal::Control { cmd: NET_CONTROL_PING, val: 0 });
        print_str(sink, " dispatched\n");
        com2_write_line(b"GRSLT:", b"ping dispatched to k-net; reply will appear in console");
    } else if tool == b"net:status" || tool == b"net" {
        set_color(sink, 13, 0);
        print_str(sink, "\n[TOOL] net status\n");
        set_color(sink, 7, 0);
        emit_to(abi, state.net_target, Signal::Control { cmd: NET_CONTROL_REPORT, val: 0 });
        com2_write_line(b"GRSLT:", b"net status dispatched to k-net");
    } else if tool == b"clear" {
        clear_canvas(sink);
        draw_chat_banner(sink);
        com2_write_line(b"GRSLT:", b"screen cleared");
    } else {
        set_color(sink, 12, 0);
        print_str(sink, "\n[TOOL] unknown: ");
        print_bytes(sink, tool);
        print_byte(sink, b'\n');
        set_color(sink, 7, 0);
        com2_write_line(b"GRSLT:", b"unknown tool");
    }
}

// ── ADR-017 §选项A — k-chat as LlmBackend transport ────────────────────────
//
// The reversal: k-chat no longer *is* the chat session. `send_via_ai_bridge`
// (called from proc.rs's `Send` arm) builds an `LlmRequest` and calls
// `gos_ai_bridge::ask()`; `ask()` calls back into `llm_backend_query` (the
// `LlmBackend` k-chat registers in `chat_on_init`), which does the COM2
// round-trip and assembles a typed `LlmResponse`. Tool frames (`GTOOL:`)
// stay a side-effecting inline dispatch exactly as before — they aren't
// part of the typed suggestion surface `gos_ai_bridge` gates.
//
// `GMUT:` frames (ADR-017 §1.2) are parsed via `gos_ai_bridge::wire` — a
// single unparseable `GMUT:` line rejects the whole turn (`rc = 2`) rather
// than silently dropping it, matching `ask()`'s existing
// invalid-suggestion-rejects-everything behavior for the same reason: never
// let a partially-applied, partially-hallucinated turn reach the gate.

/// Append `text` to `response.text`, inserting a `\n` separator (mirrors
/// the pre-reversal `resp_buf` accumulation exactly). Returns `false` if
/// `text` had to be truncated to fit — non-fatal, matches prior behavior.
fn append_response_text(response: &mut gos_ai_bridge::LlmResponse, text: &[u8]) -> bool {
    let start = response.text_len as usize;
    let remaining = gos_ai_bridge::MAX_RESPONSE_BYTES - start;
    let to_copy = text.len().min(remaining.saturating_sub(1));
    response.text[start..start + to_copy].copy_from_slice(&text[..to_copy]);
    response.text_len += to_copy as u16;
    if (response.text_len as usize) < gos_ai_bridge::MAX_RESPONSE_BYTES {
        response.text[response.text_len as usize] = b'\n';
        response.text_len += 1;
    }
    to_copy == text.len()
}

/// The `LlmBackend::query` implementation registered with `gos_ai_bridge` in
/// `chat_on_init`. Sends `GCHAT:<prompt>` (context isn't transmitted this
/// slice — no wire encoding for it is gated by ADR-017), then reads frames
/// until `GDONE:`, same line-budget timeout discipline as before (see
/// `LINE_TIMEOUT`'s calibration note — this real-world-latency bound is
/// retained unchanged; ADR-017's own gate requires *recording*, not fixing,
/// this debt for this slice).
///
/// Return codes: `0` success, `1` timed out before `GDONE:`, `2` an
/// unparseable `GMUT:` frame (whole turn rejected).
unsafe extern "C" fn llm_backend_query(
    prompt: *const u8,
    prompt_len: u32,
    _context: *const u8,
    _context_len: u32,
    out_response: *mut gos_ai_bridge::LlmResponse,
) -> i32 {
    let prompt = unsafe { core::slice::from_raw_parts(prompt, prompt_len as usize) };
    com2_write_line(b"GCHAT:", prompt);

    let abi = abi_cache_load().map(|p| unsafe { &*p });
    let state_ref = unsafe { &*CHAT_STATE.0.get() };
    let sink = abi.map(|abi: &KernelAbi| ConsoleSink {
        target: if state_ref.console_target != 0 { state_ref.console_target } else { VGA_VEC.as_u64() },
        from:   NODE_VEC.as_u64(),
        abi,
    });

    let mut response = gos_ai_bridge::LlmResponse::empty();
    let mut line = [0u8; 512];

    loop {
        let len = com2_read_line(&mut line);
        if len == 0 {
            return 1; // timed out before GDONE
        }
        let frame = &line[..len];

        if let Some(text) = frame.strip_prefix(b"GRESP:") {
            let _ = append_response_text(&mut response, text);
        } else if let Some(tool) = frame.strip_prefix(b"GTOOL:") {
            if let (Some(abi), Some(sink)) = (abi, sink.as_ref()) {
                execute_tool(state_ref, abi, sink, tool);
            }
        } else if let Some(mutation_line) = frame.strip_prefix(b"GMUT:") {
            match gos_ai_bridge::wire::parse_gmut_line(mutation_line) {
                Some(mutation) => {
                    let idx = response.mutation_count as usize;
                    if idx < gos_ai_bridge::MAX_SUGGESTED_MUTATIONS {
                        response.mutations[idx] = Some(mutation);
                        response.mutation_count += 1;
                    }
                    // Beyond MAX_SUGGESTED_MUTATIONS: capped, not an error —
                    // matches LlmResponse's own bounded-array contract.
                }
                None => return 2, // one bad GMUT line -> reject the whole turn
            }
        } else if frame == b"GDONE:" {
            break;
        }
        // Unknown frame prefix — silently ignore and keep reading (unchanged).
    }

    while response.text_len > 0 && response.text[response.text_len as usize - 1] == b'\n' {
        response.text_len -= 1;
    }

    unsafe { *out_response = response; }
    0
}

/// `proc::process`'s `Send` arm for the COM2-bridge path (direct-HTTP mode
/// bypasses this entirely — see `chat_direct_http`, unchanged by ADR-017:
/// Ollama's raw-text response has no mutation-suggestion surface to gate).
///
/// This is the reversed control flow itself (ADR-017 §1.1): builds an
/// `LlmRequest` and calls `gos_ai_bridge::ask()` — which round-trips through
/// `llm_backend_query` above — then stages any suggested mutations in the
/// gate for later `chat approve`/`chat reject`.
pub(crate) fn send_via_ai_bridge(state: &mut ChatState) {
    if state.com2_ready == 0 {
        // Lazy bridge probe (was dead code pre-ADR-017: `com2_ready` was
        // initialized to 0 and never subsequently set anywhere, so this
        // branch always failed even with a live bridge attached — see
        // ADR-017 landed-status notes).
        if com2_probe() {
            state.com2_ready = 1;
        } else {
            let err = b"[CHAT] COM2 bridge not ready. Start chat-bridge.py on the host.";
            let n = err.len().min(RESP_BUF_SIZE);
            state.resp_buf[..n].copy_from_slice(&err[..n]);
            state.resp_len = n;
            return;
        }
    }

    let prompt_len = state.input_len.min(gos_ai_bridge::MAX_PROMPT_BYTES);
    let req = gos_ai_bridge::LlmRequest {
        prompt: &state.input_buf[..prompt_len],
        context: &[],
        mode: gos_ai_bridge::AcceptanceMode::Confirmed,
    };

    match gos_ai_bridge::ask(&req) {
        Ok(response) => {
            let text = response.text_bytes();
            let n = text.len().min(RESP_BUF_SIZE);
            state.resp_buf[..n].copy_from_slice(&text[..n]);
            state.resp_len = n;

            let staged = gos_ai_bridge::gate_enqueue(&response, req.mode);
            if staged > 0 {
                let suffix = b"\n[CHAT] mutation(s) pending -- run `chat pending`";
                let remaining = RESP_BUF_SIZE.saturating_sub(state.resp_len);
                let to_copy = suffix.len().min(remaining);
                state.resp_buf[state.resp_len..state.resp_len + to_copy]
                    .copy_from_slice(&suffix[..to_copy]);
                state.resp_len += to_copy;
            }
        }
        Err(e) => {
            let msg: &[u8] = match e {
                gos_ai_bridge::BridgeError::BackendUnavailable => b"[CHAT] AI backend unavailable.",
                gos_ai_bridge::BridgeError::BackendError(1) => b"[CHAT] AI turn incomplete (timed out before GDONE).",
                gos_ai_bridge::BridgeError::BackendError(2) => b"[CHAT] AI suggested an unparseable mutation frame -- entire turn rejected.",
                gos_ai_bridge::BridgeError::BackendError(_) => b"[CHAT] AI backend returned an error.",
                gos_ai_bridge::BridgeError::InvalidSuggestion(_) => b"[CHAT] AI suggested an invalid mutation -- entire turn rejected.",
                gos_ai_bridge::BridgeError::PayloadTooLarge => b"[CHAT] message too large for the AI bridge.",
            };
            let n = msg.len().min(RESP_BUF_SIZE);
            state.resp_buf[..n].copy_from_slice(&msg[..n]);
            state.resp_len = n;
        }
    }
}

/// Append a byte slice into `resp_buf`, bounds-checked. Shared by the three
/// `ai_*` control handlers below.
fn resp_append(state: &mut ChatState, bytes: &[u8]) {
    let remaining = RESP_BUF_SIZE.saturating_sub(state.resp_len);
    let to_copy = bytes.len().min(remaining);
    state.resp_buf[state.resp_len..state.resp_len + to_copy].copy_from_slice(&bytes[..to_copy]);
    state.resp_len += to_copy;
}

fn format_mutation_kind(m: &gos_cypher_mut::CypherMutation) -> &'static str {
    use gos_cypher_mut::{CypherMutation, ReceptiveEdgeKind};
    match m {
        CypherMutation::AddEdge { edge_kind: ReceptiveEdgeKind::Mount, .. } => "AddEdge{Mount}",
        CypherMutation::AddEdge { edge_kind: ReceptiveEdgeKind::Use, .. } => "AddEdge{Use}",
        CypherMutation::AddEdge { edge_kind: ReceptiveEdgeKind::Depend, .. } => "AddEdge{Depend}",
        CypherMutation::AddEdge { edge_kind: ReceptiveEdgeKind::Link, .. } => "AddEdge{Link}",
        CypherMutation::AddEdge { edge_kind: ReceptiveEdgeKind::Call, .. } => "AddEdge{Call}",
        CypherMutation::RemoveEdge { .. } => "RemoveEdge",
        CypherMutation::RebindUse { .. } => "RebindUse",
        CypherMutation::CreateNode { .. } => "CreateNode",
    }
}

/// `chat pending` — render the gate's current contents into `resp_buf`.
pub(crate) fn ai_render_pending(state: &mut ChatState) {
    let mut pending = [None; gos_ai_bridge::MAX_SUGGESTED_MUTATIONS];
    let n = gos_ai_bridge::gate_pending_snapshot(&mut pending);
    state.resp_len = 0;
    if n == 0 {
        resp_append(state, b"no pending AI mutations");
        return;
    }
    resp_append(state, b"pending AI mutations:\n");
    for (i, slot) in pending[..n].iter().enumerate() {
        let Some(m) = slot else { continue };
        resp_append(state, b"  ");
        let mut idx_buf = [0u8; 3];
        let mut idx_len = 0usize;
        buf_append_u32(&mut idx_buf, &mut idx_len, i as u32);
        resp_append(state, &idx_buf[..idx_len]);
        resp_append(state, b": ");
        resp_append(state, format_mutation_kind(m).as_bytes());
        resp_append(state, b"\n");
    }
    while state.resp_len > 0 && state.resp_buf[state.resp_len - 1] == b'\n' {
        state.resp_len -= 1;
    }
}

/// Apply the mutation at gate index `idx` through the standard mutation
/// gate, stamped `b"K_AI"` (`AuditedMutation::source` doc, gos-cypher-mut
/// lib.rs:105-109). `CreateNode` routes to `apply_cypher_create_node`
/// instead of `apply_cypher_mutation` -- the latter is edge-scoped and has
/// no `CreateNode` arm (see gos-supervisor lib.rs:3401-3421) -- but both
/// paths are audited (ADR-019 slice 0).
pub(crate) fn ai_approve(state: &mut ChatState, idx: u8) {
    const AI_SOURCE: [u8; 16] = *b"K_AI\0\0\0\0\0\0\0\0\0\0\0\0";
    let outcome = gos_ai_bridge::gate_accept_index(idx as usize).map(|mutation| {
        match mutation {
            gos_cypher_mut::CypherMutation::CreateNode {
                node_type,
                entry_policy,
                executor_id,
            } => gos_supervisor::apply_cypher_create_node(
                node_type,
                entry_policy,
                executor_id,
                AI_SOURCE,
            )
            .is_ok(),
            _ => gos_supervisor::apply_cypher_mutation(mutation, AI_SOURCE).is_ok(),
        }
    });
    state.resp_len = 0;
    match outcome {
        Some(true) => resp_append(state, b"approved and applied"),
        Some(false) => resp_append(state, b"approved mutation failed to apply"),
        None => resp_append(state, b"no pending mutation at that index"),
    }
}

/// `chat reject <i>` — drop the mutation at gate index `idx` unapplied.
pub(crate) fn ai_reject(state: &mut ChatState, idx: u8) {
    let ok = gos_ai_bridge::gate_reject_index(idx as usize);
    state.resp_len = 0;
    if ok {
        resp_append(state, b"rejected");
    } else {
        resp_append(state, b"no pending mutation at that index");
    }
}

// ── ABI cache (stored during on_event so COM2 tool dispatch can reach it) ──────

/// Stashed pointer to the KernelAbi for the duration of an on_event call.
/// SAFETY: Only written at the start of on_event, only read within the same
/// synchronous call. Uniprocessor cooperative kernel — no concurrent access.
/// Wrapped in ChatCell to satisfy the graph-governance `static mut` ban.
struct AbiCacheCell(UnsafeCell<Option<*const KernelAbi>>);
unsafe impl Sync for AbiCacheCell {}

static ABI_CACHE: AbiCacheCell = AbiCacheCell(UnsafeCell::new(None));

#[inline(always)]
fn abi_cache_store(val: Option<*const KernelAbi>) {
    unsafe { *ABI_CACHE.0.get() = val; }
}

#[inline(always)]
fn abi_cache_load() -> Option<*const KernelAbi> {
    unsafe { *ABI_CACHE.0.get() }
}

// ── Direct HTTP mode ───────────────────────────────────────────────────────────

/// Scratch buffer for building the HTTP request in direct-HTTP mode.
/// 2048 bytes: headers (~300) + JSON body (message ≤512 + model + overhead).
const HTTP_REQ_BUF: usize = 2048;
/// HTTP response scratch buffer.
const HTTP_RESP_BUF: usize = 8192;

struct HttpReqCell(UnsafeCell<[u8; HTTP_REQ_BUF]>);
unsafe impl Sync for HttpReqCell {}
static HTTP_REQ: HttpReqCell = HttpReqCell(UnsafeCell::new([0u8; HTTP_REQ_BUF]));

struct HttpRespCell(UnsafeCell<[u8; HTTP_RESP_BUF]>);
unsafe impl Sync for HttpRespCell {}
static HTTP_RESP: HttpRespCell = HttpRespCell(UnsafeCell::new([0u8; HTTP_RESP_BUF]));

/// Append a byte slice into `buf[*pos..]`, advancing `*pos`.
/// Returns false if the buffer is too small.
fn buf_append(buf: &mut [u8], pos: &mut usize, data: &[u8]) -> bool {
    if *pos + data.len() > buf.len() { return false; }
    buf[*pos..*pos + data.len()].copy_from_slice(data);
    *pos += data.len();
    true
}

/// Append a decimal u32 into `buf`.
fn buf_append_u32(buf: &mut [u8], pos: &mut usize, mut val: u32) -> bool {
    let mut tmp = [0u8; 10];
    let mut len = 0usize;
    if val == 0 {
        tmp[0] = b'0'; len = 1;
    } else {
        while val > 0 {
            tmp[len] = b'0' + (val % 10) as u8;
            val /= 10; len += 1;
        }
    }
    // Reverse
    let mut out = [0u8; 10];
    for i in 0..len { out[i] = tmp[len - 1 - i]; }
    buf_append(buf, pos, &out[..len])
}

/// Append a JSON-escaped string into `buf`.
fn buf_append_json_str(buf: &mut [u8], pos: &mut usize, s: &[u8]) -> bool {
    for &b in s {
        let ok = match b {
            b'"'  => buf_append(buf, pos, b"\\\""),
            b'\\' => buf_append(buf, pos, b"\\\\"),
            b'\n' => buf_append(buf, pos, b"\\n"),
            b'\r' => buf_append(buf, pos, b"\\r"),
            b'\t' => buf_append(buf, pos, b"\\t"),
            other => {
                if *pos < buf.len() { buf[*pos] = other; *pos += 1; true }
                else { false }
            }
        };
        if !ok { return false; }
    }
    true
}

/// Build an Ollama `/api/chat` JSON body into `body_buf`.
/// Returns the body length or 0 on overflow.
fn build_ollama_body(
    body_buf:  &mut [u8],
    model:     &[u8],
    user_msg:  &[u8],
) -> usize {
    let mut p = 0usize;
    if !buf_append(body_buf, &mut p, b"{\"model\":\"") { return 0; }
    if !buf_append_json_str(body_buf, &mut p, model)   { return 0; }
    if !buf_append(body_buf, &mut p, b"\",\"messages\":[{\"role\":\"system\",\"content\":\"") { return 0; }
    if !buf_append_json_str(body_buf, &mut p, b"You are a helpful AI assistant embedded in the GOS bare-metal kernel. Reply concisely in plain prose, no markdown.") { return 0; }
    if !buf_append(body_buf, &mut p, b"\"},{\"role\":\"user\",\"content\":\"") { return 0; }
    if !buf_append_json_str(body_buf, &mut p, user_msg) { return 0; }
    if !buf_append(body_buf, &mut p, b"\"}],\"stream\":false}") { return 0; }
    p
}

/// Build a full HTTP/1.0 POST request into `req_buf`.
/// Returns the request length or 0 on overflow.
fn build_http_request(
    req_buf:    &mut [u8],
    path:       &[u8],
    host_ip:    [u8; 4],
    host_port:  u16,
    extra_hdr:  &[u8],  // e.g. "Authorization: Bearer <key>\r\n"
    body:       &[u8],
) -> usize {
    let mut p = 0usize;
    // Request line
    if !buf_append(req_buf, &mut p, b"POST ") { return 0; }
    if !buf_append(req_buf, &mut p, path)      { return 0; }
    if !buf_append(req_buf, &mut p, b" HTTP/1.0\r\nHost: ") { return 0; }
    // Host: <ip>:<port>
    for (i, &octet) in host_ip.iter().enumerate() {
        if i > 0 { req_buf[p] = b'.'; p += 1; }
        buf_append_u32(req_buf, &mut p, octet as u32);
    }
    req_buf[p] = b':'; p += 1;
    buf_append_u32(req_buf, &mut p, host_port as u32);
    if !buf_append(req_buf, &mut p, b"\r\nContent-Type: application/json\r\n") { return 0; }
    if !extra_hdr.is_empty() && !buf_append(req_buf, &mut p, extra_hdr) { return 0; }
    if !buf_append(req_buf, &mut p, b"Content-Length: ") { return 0; }
    if !buf_append_u32(req_buf, &mut p, body.len() as u32) { return 0; }
    if !buf_append(req_buf, &mut p, b"\r\n\r\n") { return 0; }
    if !buf_append(req_buf, &mut p, body) { return 0; }
    p
}

/// Find the first occurrence of `needle` in `haystack`.
fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() { return Some(0); }
    'outer: for i in 0..haystack.len().saturating_sub(needle.len() - 1) {
        for j in 0..needle.len() {
            if haystack[i + j] != needle[j] { continue 'outer; }
        }
        return Some(i);
    }
    None
}

/// Extract the value of a JSON string field named `key` from `json`.
/// Looks for `"key":"<value>"` and returns a slice of `json` for `<value>`.
/// Handles basic `\"` escape sequences (skips escaped quotes).
fn extract_json_str<'a>(json: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    // Build the search pattern  "key":"
    // We search for `key` (with surrounding quotes) followed by `":`
    // then skip the opening `"` to find the value.
    let mut search = [0u8; 128];
    let mut sp = 0usize;
    search[sp] = b'"'; sp += 1;
    for &b in key { if sp < search.len() { search[sp] = b; sp += 1; } }
    if sp + 3 > search.len() { return None; }
    search[sp] = b'"'; sp += 1;
    search[sp] = b':'; sp += 1;
    search[sp] = b'"'; sp += 1;

    let pattern = &search[..sp];
    let start = find_bytes(json, pattern)? + sp;
    // Read until unescaped `"`
    let mut end = start;
    while end < json.len() {
        if json[end] == b'\\' {
            end += 2; // skip escaped character
        } else if json[end] == b'"' {
            return Some(&json[start..end]);
        } else {
            end += 1;
        }
    }
    None
}

/// Perform a direct HTTP POST to Ollama and populate `state.resp_buf`.
pub(crate) unsafe fn chat_direct_http(state: &mut ChatState) {
    state.resp_len = 0;

    // Pick model: use state.model if set, else default "qwen2.5:7b"
    let model: &[u8] = if state.model_len > 0 {
        &state.model[..state.model_len as usize]
    } else {
        b"qwen2.5:7b"
    };

    let user_msg = &state.input_buf[..state.input_len];

    // Build JSON body into a temporary slice inside HTTP_REQ (first half)
    let req_buf  = unsafe { &mut *HTTP_REQ.0.get() };
    let resp_raw = unsafe { &mut *HTTP_RESP.0.get() };

    // Body into second half of req_buf as scratch space
    let body_start = HTTP_REQ_BUF / 2;
    let body_len = build_ollama_body(&mut req_buf[body_start..], model, user_msg);
    if body_len == 0 {
        let err = b"[chat] request too large for direct HTTP";
        let n = err.len().min(RESP_BUF_SIZE);
        state.resp_buf[..n].copy_from_slice(&err[..n]);
        state.resp_len = n;
        return;
    }

    // Copy body into a local scratch to avoid aliasing
    let mut body = [0u8; 1024];
    let body_len = body_len.min(body.len());
    body[..body_len].copy_from_slice(&req_buf[body_start..body_start + body_len]);

    // Build HTTP request
    let req_len = build_http_request(
        req_buf,
        b"/api/chat",
        state.http_host_ip,
        state.http_port,
        b"",
        &body[..body_len],
    );
    if req_len == 0 {
        let err = b"[chat] HTTP request overflow";
        let n = err.len().min(RESP_BUF_SIZE);
        state.resp_buf[..n].copy_from_slice(&err[..n]);
        state.resp_len = n;
        return;
    }

    // Send via k-net TCP
    let result = unsafe {
        k_net::net_http_post_sync(
            state.http_host_ip,
            state.http_port,
            &req_buf[..req_len],
            resp_raw,
        )
    };

    match result {
        None => {
            let err = b"[chat] TCP connection failed (NIC not ready or timeout)";
            let n = err.len().min(RESP_BUF_SIZE);
            state.resp_buf[..n].copy_from_slice(&err[..n]);
            state.resp_len = n;
        }
        Some(raw_len) => {
            let raw = &resp_raw[..raw_len];
            // Skip HTTP headers (find \r\n\r\n)
            let body_off = find_bytes(raw, b"\r\n\r\n")
                .map(|o| o + 4)
                .unwrap_or(0);
            let json = &raw[body_off..];
            // Extract "content" field from Ollama response JSON
            if let Some(content) = extract_json_str(json, b"content") {
                let n = content.len().min(RESP_BUF_SIZE);
                state.resp_buf[..n].copy_from_slice(&content[..n]);
                state.resp_len = n;
            } else {
                // Fallback: return raw body
                let n = json.len().min(RESP_BUF_SIZE);
                state.resp_buf[..n].copy_from_slice(&json[..n]);
                state.resp_len = n;
            }
        }
    }
}

// ── Chat UI helpers ────────────────────────────────────────────────────────────

/// Draw the chat mode banner (top of screen).
pub(crate) fn draw_chat_banner(sink: &ConsoleSink) {
    set_color(sink, 0, 11);  // black on cyan
    print_str(sink, "  GOS CHAT — AI Bridge                                                          ");
    set_color(sink, 8, 0);
    print_str(sink, "  Type your message and press Enter. 'exit' returns to shell.                   \n");
    set_color(sink, 7, 0);
    print_str(sink, "\n");
}

// ── Node lifecycle callbacks ───────────────────────────────────────────────────

unsafe extern "C" fn chat_on_init(ctx: *mut ExecutorContext) -> ExecStatus {
    let ctx_ref = unsafe { &*ctx };
    let abi     = unsafe { &*ctx_ref.abi };

    // Resolve console (VGA) capability
    let console_target = if let Some(resolve) = abi.resolve_capability {
        unsafe { resolve(b"console".as_ptr(), 7, b"write".as_ptr(), 5) }
    } else {
        VGA_VEC.as_u64()
    };

    // Resolve net uplink capability
    let net_target = if let Some(resolve) = abi.resolve_capability {
        unsafe { resolve(b"net".as_ptr(), 3, b"uplink".as_ptr(), 6) }
    } else {
        0
    };

    // Initialise COM2 UART
    com2_init();

    // ADR-017 §选项A — register k-chat's COM2 round-trip as the
    // gos_ai_bridge LlmBackend. Idempotent (re-registering on re-init just
    // overwrites the same function pointer).
    gos_ai_bridge::install_backend(gos_ai_bridge::LlmBackend { query: llm_backend_query });

    // Populate state; com2_ready starts false and is detected lazily on
    // first chat message to avoid a multi-second blocking probe during boot.
    let state = unsafe { &mut *CHAT_STATE.0.get() };
    state.console_target = console_target;
    state.net_target     = net_target;
    state.com2_ready     = 0u8;

    ExecStatus::Done
}

unsafe extern "C" fn chat_on_event(
    ctx: *mut ExecutorContext,
    event: *const NodeEvent,
) -> ExecStatus {
    // Cache the ABI pointer for the duration of this call
    let abi_ptr = unsafe { (*ctx).abi };
    abi_cache_store(Some(abi_ptr));

    let result = (|| {
        let Some(input) = pre::prepare(event) else { return ExecStatus::Done; };
        let Some(output) = (unsafe { proc::process(ctx, input) }) else { return ExecStatus::Done; };
        unsafe { post::emit(ctx, output) }
    })();

    abi_cache_store(None);
    result
}

unsafe extern "C" fn chat_on_suspend(_ctx: *mut ExecutorContext) -> ExecStatus {
    ExecStatus::Done
}

// ── Graph metadata (for `show` command in k-shell) ────────────────────────────

pub const CHAT_PLUGIN_ID_PUB: PluginId = CHAT_PLUGIN_ID;
pub const CHAT_NODE_ID_PUB: gos_protocol::NodeId = CHAT_NODE_ID;
