#![no_std]

//! GOS Protocol — Universal Node Graph Charter
//!
//! This crate defines the cross-plugin ABI, graph descriptors, and the
//! legacy compatibility layer used during the v0.2 runtime migration.

pub mod block;
pub mod edge_algebra;
pub mod keys;
pub use edge_algebra::{Cardinality, EdgeAttrs, EdgeBits, EdgeForm, Region, Subscribe};
pub mod socket;
pub mod stem;
pub use stem::*;
pub mod theme;
pub use theme::{palette_for_theme, Palette, PALETTE_SHOJI, PALETTE_WABI};

pub mod trap;
pub use trap::{TrapFrame, TrapVector, TrapClass, HardwareEvent};

pub mod vectors;

pub const KERNEL_BASE: u64 = 0xFFFF_8000_0000_0000;

// ── ABI semver (Phase D.5) ──────────────────────────────────────────────────
//
// `GOS_ABI_VERSION` is a u32 that semantically packs (major, minor, patch):
//   bits [31..24] = major  -> bumped on breaking changes
//   bits [23..16] = minor  -> bumped on additive changes
//   bits [15..0]  = patch  -> bumped on no-ABI changes
//
// The historical pre-D.5 value was `2` (raw u32).  After D.5, that becomes
// (major=2, minor=0, patch=0) — encoded as 0x0200_0000.  Every plugin/
// module manifest that wrote `abi_version: GOS_ABI_VERSION` automatically
// adopts the new encoding without code change.  Manifests that hard-coded
// the integer literal `2` would now read as (major=0, minor=0, patch=2)
// and be rejected by `abi_compatible` — by design.
pub const GOS_ABI_MAJOR: u8 = 2;
pub const GOS_ABI_MINOR: u8 = 0;
pub const GOS_ABI_PATCH: u16 = 0;

pub const fn encode_abi(major: u8, minor: u8, patch: u16) -> u32 {
    ((major as u32) << 24) | ((minor as u32) << 16) | (patch as u32)
}

pub const fn abi_major(v: u32) -> u8 {
    (v >> 24) as u8
}

pub const fn abi_minor(v: u32) -> u8 {
    (v >> 16) as u8
}

pub const fn abi_patch(v: u32) -> u16 {
    (v & 0xFFFF) as u16
}

/// True when a plugin compiled against `plugin_v` can be loaded by a host
/// that exposes `host_v`.  Rule: major must match exactly; the host's minor
/// must be greater than or equal to the plugin's minor (host knows
/// strictly more or the same set of additive features).  Patch is
/// observational only.
///
/// # What counts as a minor bump (ADR-015 §二)
///
/// `GOS_ABI_MINOR`/the module-vtable ABI's minor field exist so that
/// `abi_compatible`'s `<=` rule can actually reject something — that only
/// works if "additive" changes are bumped and "breaking" ones aren't
/// silently folded into a minor bump too. Neither `GOS_ABI_VERSION` nor
/// `MODULE_ABI_VERSION` has moved its minor field since Phase D.5, even
/// though several changes since then meet the definition below — bumping
/// them retroactively would be pure churn (no external observer exists yet:
/// every `k-*`/`gos-*` crate is compiled in the same workspace, so
/// `abi_compatible(2.0.0, 2.0.0)` is trivially true regardless). This
/// checklist exists so the *first* external consumer (V3.1 `gos-sdk`'s
/// externally-compiled `.gosmod` modules) has a rule to build against, not
/// a retroactive audit of what should have bumped before it existed:
///
/// - Adding a new variant to a `#[repr(u8)]` enum consumed across the ABI
///   boundary (`PermissionKind`, `RoutePolicy`, `RuntimeEdgeType`, ...) —
///   pure addition, doesn't renumber existing discriminants — is a
///   **minor bump**. An old plugin (unaware of the new variant) still
///   loads on a new host; a new plugin (using the new variant) is
///   correctly rejected by an old host via the `<=` check.
/// - Adding a new **trailing** field to an ABI-boundary struct
///   (`PluginManifest`, `NodeSpec`, `EdgeSpec`, `ModuleDescriptor`, ...)
///   with a defined default is a **minor bump**, same reasoning.
/// - Changing the meaning of an existing field or discriminant, or
///   removing either, is a **major bump** — `abi_compatible`'s `==` on
///   major makes this bidirectionally incompatible, which is correct: there
///   is no safe direction to load across that change.
///
/// (ADR-012's proposed `PermissionKind::FastPathSnapshot` would be the
/// first real instance of the first bullet, once/if it lands — it doesn't
/// need to force a `GOS_ABI_VERSION` bump today for the same "no external
/// observer yet" reason above, but the rule is what it would exercise.)
pub const fn abi_compatible(plugin_v: u32, host_v: u32) -> bool {
    abi_major(plugin_v) == abi_major(host_v) && abi_minor(plugin_v) <= abi_minor(host_v)
}

pub const GOS_ABI_VERSION: u32 = encode_abi(GOS_ABI_MAJOR, GOS_ABI_MINOR, GOS_ABI_PATCH);
pub const CONTROL_PLANE_PROTOCOL_VERSION: u16 = 1;

/// A 48-bit canonical vector address decomposed into graph coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VectorAddress {
    pub l4: u8,
    pub l3: u16,
    pub l2: u16,
    pub offset: u16,
}

impl VectorAddress {
    pub const fn new(l4: u8, l3: u16, l2: u16, offset: u16) -> Self {
        Self { l4, l3, l2, offset }
    }

    pub const fn from_u64(addr: u64) -> Self {
        Self {
            l4: ((addr >> 36) & 0xFF) as u8,
            l3: ((addr >> 24) & 0x0FFF) as u16,
            l2: ((addr >> 12) & 0x0FFF) as u16,
            offset: (addr & 0x0FFF) as u16,
        }
    }

    pub const fn as_u64(&self) -> u64 {
        KERNEL_BASE
            | ((self.l4 as u64) << 36)
            | ((self.l3 as u64) << 24)
            | ((self.l2 as u64) << 12)
            | (self.offset as u64)
    }

    pub fn as_ptr<T>(&self) -> *mut T {
        self.as_u64() as *mut T
    }

    pub fn parse(text: &str) -> Option<Self> {
        parse_vector_components(text).map(|(l4, l3, l2, offset)| Self::new(l4, l3, l2, offset))
    }
}

/// A stable synthetic vector for edges. It uses the same 48-bit canonical shape
/// as node vectors, but remains a distinct protocol type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EdgeVector {
    pub l4: u8,
    pub l3: u16,
    pub l2: u16,
    pub offset: u16,
}

impl EdgeVector {
    pub const ZERO: Self = Self::new(0, 0, 0, 0);

    pub const fn new(l4: u8, l3: u16, l2: u16, offset: u16) -> Self {
        Self { l4, l3, l2, offset }
    }

    pub const fn from_u64(addr: u64) -> Self {
        Self {
            l4: ((addr >> 36) & 0xFF) as u8,
            l3: ((addr >> 24) & 0x0FFF) as u16,
            l2: ((addr >> 12) & 0x0FFF) as u16,
            offset: (addr & 0x0FFF) as u16,
        }
    }

    pub const fn as_u64(&self) -> u64 {
        KERNEL_BASE
            | ((self.l4 as u64) << 36)
            | ((self.l3 as u64) << 24)
            | ((self.l2 as u64) << 12)
            | (self.offset as u64)
    }

    pub fn parse(text: &str) -> Option<Self> {
        parse_vector_components(text).map(|(l4, l3, l2, offset)| Self::new(l4, l3, l2, offset))
    }
}

fn parse_vector_components(text: &str) -> Option<(u8, u16, u16, u16)> {
    if let Some(raw) = parse_canonical_hex(text) {
        return Some((
            ((raw >> 36) & 0xFF) as u8,
            ((raw >> 24) & 0x0FFF) as u16,
            ((raw >> 12) & 0x0FFF) as u16,
            (raw & 0x0FFF) as u16,
        ));
    }

    let mut parts = text.split('.');
    let l4 = parse_dec_component(parts.next()?)?;
    let l3 = parse_dec_component(parts.next()?)?;
    let l2 = parse_dec_component(parts.next()?)?;
    let offset = parse_dec_component(parts.next()?)?;
    if parts.next().is_some() || l4 > 0xFF || l3 > 0x0FFF || l2 > 0x0FFF || offset > 0x0FFF {
        return None;
    }
    Some((l4 as u8, l3 as u16, l2 as u16, offset as u16))
}

fn parse_canonical_hex(text: &str) -> Option<u64> {
    let trimmed = text.trim();
    let (hex, explicit_prefix) = if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        (hex, true)
    } else {
        (trimmed, false)
    };
    if hex.len() < 2 || !hex.as_bytes().iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    if !explicit_prefix && hex.len() < 16 {
        return None;
    }
    u64::from_str_radix(hex, 16).ok()
}

fn parse_dec_component(text: &str) -> Option<u64> {
    let trimmed = text.trim();
    if trimmed.is_empty() || !trimmed.as_bytes().iter().all(u8::is_ascii_digit) {
        return None;
    }
    trimmed.parse::<u64>().ok()
}

pub const GOS_NODE_MAGIC: u32 = 0x474F5321;
pub const GOS_EDGE_MAGIC: u32 = 0x45444745;

#[repr(C)]
pub struct NodeHeader {
    pub magic: u32,
    pub uuid: [u8; 16],
    pub label: [u8; 16],
    pub name: [u8; 16],
    pub version: u32,
    pub acl: u64,
    pub cell_ptr: [u64; 2],
    pub _res: [u8; 176],
}

impl NodeHeader {
    pub const fn new(label: &str, name: &str) -> Self {
        let mut n = NodeHeader {
            magic: GOS_NODE_MAGIC,
            uuid: [0; 16],
            label: [0; 16],
            name: [0; 16],
            version: 1,
            acl: 0xFFFF,
            cell_ptr: [0; 2],
            _res: [0; 176],
        };

        let label_bytes = label.as_bytes();
        let name_bytes = name.as_bytes();

        let mut i = 0;
        while i < label_bytes.len() && i < 16 {
            n.label[i] = label_bytes[i];
            i += 1;
        }

        let mut j = 0;
        while j < name_bytes.len() && j < 16 {
            n.name[j] = name_bytes[j];
            j += 1;
        }

        n
    }
}

#[repr(C)]
pub struct EdgeHeader {
    pub magic: u32,
    pub type_name: [u8; 12],
    pub target_vec: u64,
    pub weight: f32,
    pub acl_mask: u64,
    pub _res: [u8; 28],
}

impl EdgeHeader {
    pub const fn open(type_name: &str, target_vec: u64) -> Self {
        let mut e = EdgeHeader {
            magic: GOS_EDGE_MAGIC,
            type_name: [0; 12],
            target_vec,
            weight: 1.0,
            acl_mask: u64::MAX,
            _res: [0; 28],
        };

        let tb = type_name.as_bytes();
        let mut i = 0;
        while i < tb.len() && i < 12 {
            e.type_name[i] = tb[i];
            i += 1;
        }

        e
    }

    #[inline]
    pub fn permits(&self, caller_vec: u64) -> bool {
        self.acl_mask == u64::MAX || (caller_vec & self.acl_mask) == self.target_vec
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum NodeState {
    Unregistered = 0x00,
    Ready = 0x01,
    Running = 0x02,
    Suspended = 0x03,
    Terminated = 0xFF,
}

#[derive(Debug, Clone, Copy)]
pub enum Signal {
    Call { from: u64 },
    Spawn { payload: u64 },
    Interrupt { irq: u8 },
    Data { from: u64, byte: u8 },
    Control { cmd: u8, val: u8 },
    Terminate,
    /// ADR-019 §四 — a POSIX-style process signal (`number` is one of the
    /// `SIG*` constants below). Distinct from `Control`: `Control`'s `cmd`
    /// byte space is an informally-partitioned bus shared by many
    /// unrelated subsystems (`*_CONTROL_*` constants), while a signal
    /// number is process-lifecycle state gated by `sigprocmask`/
    /// `sigaction` (`gos_runtime::post_posix_signal` and friends) --
    /// conflating the two would let a future `*_CONTROL_*` constant
    /// collide with a signal number with no compiler check to catch it.
    Posix { number: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum KernelSignalKind {
    Call = 0x01,
    Spawn = 0x02,
    Interrupt = 0x03,
    Data = 0x04,
    Control = 0x05,
    Posix = 0x06,
    Terminate = 0xFF,
}

// ── POSIX signal numbers (ADR-019 §四) ──────────────────────────────────────
// Standard Linux x86_64 numbering, so a future crates/k-libc's <signal.h>
// needs no translation table. Only the numbers are defined here; kernel
// default *actions* beyond SIGKILL/SIGSTOP's unmaskable status are not
// implemented -- see gos_runtime::post_posix_signal's doc comment.
pub const SIGHUP: u8 = 1;
pub const SIGINT: u8 = 2;
pub const SIGQUIT: u8 = 3;
pub const SIGILL: u8 = 4;
pub const SIGTRAP: u8 = 5;
pub const SIGABRT: u8 = 6;
pub const SIGBUS: u8 = 7;
pub const SIGFPE: u8 = 8;
pub const SIGKILL: u8 = 9;
pub const SIGUSR1: u8 = 10;
pub const SIGSEGV: u8 = 11;
pub const SIGUSR2: u8 = 12;
pub const SIGPIPE: u8 = 13;
pub const SIGALRM: u8 = 14;
pub const SIGTERM: u8 = 15;
pub const SIGCHLD: u8 = 17;
pub const SIGCONT: u8 = 18;
pub const SIGSTOP: u8 = 19;
pub const SIGTSTP: u8 = 20;
pub const SIGTTIN: u8 = 21;
pub const SIGTTOU: u8 = 22;
pub const SIGURG: u8 = 23;
pub const SIGXCPU: u8 = 24;
pub const SIGXFSZ: u8 = 25;
pub const SIGVTALRM: u8 = 26;
pub const SIGPROF: u8 = 27;
pub const SIGWINCH: u8 = 28;
pub const SIGSYS: u8 = 31;

/// POSIX: SIGKILL and SIGSTOP can never be blocked (`sigprocmask`) or have
/// their disposition changed (`sigaction`) -- true in every real POSIX
/// implementation, not a GOSKernel-specific choice.
pub const fn signal_is_unmaskable(number: u8) -> bool {
    number == SIGKILL || number == SIGSTOP
}

/// ADR-019 §四 — a node's registered response to a POSIX signal number.
/// There is no per-signal handler *function pointer* here: every node
/// already has exactly one dispatch entry point (`on_event`), so `Catch`
/// means "let it reach that entry point as `Signal::Posix`", and
/// `Default` is treated the same way -- GOSKernel does not implement
/// POSIX's per-signal default *actions* (e.g. SIGTERM's real default is
/// process termination), since there is no general "terminate an
/// arbitrary graph process node" primitive yet for a `fork`-produced
/// child to hook into. Only `Ignore` actually changes delivery: the
/// signal is silently dropped instead of reaching `on_event`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SigDisposition {
    Default = 0,
    Ignore = 1,
    Catch = 2,
}

/// ADR-019 §四 — mirrors POSIX `sigprocmask(2)`'s `how` argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SigProcMaskHow {
    /// Add `set` to the current mask (block more signals).
    Block = 0,
    /// Remove `set` from the current mask (unblock).
    Unblock = 1,
    /// Replace the current mask with `set` outright.
    SetMask = 2,
}

pub const AI_CONTROL_API_BEGIN: u8 = 0xA0;
pub const AI_CONTROL_API_COMMIT: u8 = 0xA1;
pub const AI_CONTROL_CHAT_BEGIN: u8 = 0xA2;
pub const AI_CONTROL_CHAT_COMMIT: u8 = 0xA3;
pub const CYPHER_CONTROL_QUERY_BEGIN: u8 = 0xA8;
pub const CYPHER_CONTROL_QUERY_COMMIT: u8 = 0xA9;
pub const IME_CONTROL_SET_MODE: u8 = 0xB0;
/// Desktop composition: switch between pinyin and plain letters.  The shell
/// has its own composition, set with `IME_CONTROL_SET_MODE`.
pub const IME_CONTROL_DESKTOP_TOGGLE: u8 = 0xB1;
/// Desktop composition: forget the letters typed so far.
pub const IME_CONTROL_DESKTOP_CANCEL: u8 = 0xB2;
/// To `input.focus`: move the keyboard to view `val` (`gos_hal::keys::FOCUS_*`).
pub const INPUT_CONTROL_FOCUS: u8 = 0xB3;
pub const IME_MODE_ASCII: u8 = 0x00;
pub const IME_MODE_ZH_PINYIN: u8 = 0x01;
pub const INPUT_KEY_PAGE_UP: u8 = 0xF1;
pub const INPUT_KEY_PAGE_DOWN: u8 = 0xF2;
pub const INPUT_KEY_UP: u8 = 0xF3;
pub const INPUT_KEY_DOWN: u8 = 0xF4;
pub const NET_CONTROL_REPORT: u8 = 0xD0;
pub const NET_CONTROL_PROBE: u8 = 0xD1;
pub const NET_CONTROL_RESET: u8 = 0xD2;
/// Trigger an ICMP echo (ping) to the configured target IP (default: QEMU gateway 10.0.2.2).
pub const NET_CONTROL_PING: u8 = 0xD3;
/// Set target IP byte 0 (most-significant) before issuing NET_CONTROL_PING.
pub const NET_CONTROL_SET_IP0: u8 = 0xD4;
pub const NET_CONTROL_SET_IP1: u8 = 0xD5;
pub const NET_CONTROL_SET_IP2: u8 = 0xD6;
/// Set target IP byte 3 (least-significant) before issuing NET_CONTROL_PING.
pub const NET_CONTROL_SET_IP3: u8 = 0xD7;

// ── virtio-gpu discovery skeleton (k-virtio-gpu ↔ k-shell, ADR-013 §选项A) ───
/// Shell → k-virtio-gpu: report PCI discovery / BAR-mapping status. Re-probes
/// first if the device hasn't been probed yet (mirrors NET_CONTROL_REPORT).
pub const GPU_CONTROL_REPORT: u8 = 0xE0;

// ── Chat bridge commands (k-chat ↔ k-shell) ──────────────────────────────────
/// Shell → k-chat: submit the buffered user message to the AI bridge.
pub const CHAT_CONTROL_SEND: u8 = 0xC0;
/// Shell → k-chat: exit the chat session and return to normal shell.
pub const CHAT_CONTROL_EXIT: u8 = 0xC1;
/// Shell → k-chat: begin streaming an API-key byte-by-byte.
pub const CHAT_CONTROL_KEY_BEGIN: u8 = 0xC2;
/// Shell → k-chat: commit the streamed API key.
pub const CHAT_CONTROL_KEY_COMMIT: u8 = 0xC3;
/// Shell → k-chat: begin streaming a model-name byte-by-byte.
pub const CHAT_CONTROL_MODEL_BEGIN: u8 = 0xC4;
/// Shell → k-chat: commit the streamed model name.
pub const CHAT_CONTROL_MODEL_COMMIT: u8 = 0xC5;
/// Shell → k-chat: set the AI backend type (val: 0=ollama, 1=openai, 2=anthropic).
pub const CHAT_CONTROL_API_TYPE: u8 = 0xC6;
/// Shell → k-chat: toggle direct-HTTP mode (val: 0=bridge, 1=direct).
pub const CHAT_CONTROL_HTTP_TOGGLE: u8 = 0xC7;
/// Shell → k-chat: render `gos_ai_bridge`'s `MutationGate` pending list to
/// the console (ADR-017). Named `chat pending` at the shell — `ai`/`ask`
/// were already taken by k-shell's unrelated AI-panel editor.
pub const CHAT_CONTROL_AI_PENDING: u8 = 0xC8;
/// Shell → k-chat: approve the pending mutation at gate index `val` and
/// apply it through the standard `gos_supervisor::apply_cypher_mutation`
/// gate, stamped `b"K_AI"` (ADR-017).
pub const CHAT_CONTROL_AI_APPROVE: u8 = 0xC9;
/// Shell → k-chat: drop the pending mutation at gate index `val` without
/// applying it (ADR-017).
pub const CHAT_CONTROL_AI_REJECT: u8 = 0xCA;

// ── NIM (NVIDIA NIM / OpenAI-compatible) commands (k-nim ↔ k-shell) ─────────
/// Shell → k-nim: submit the buffered user message to the NIM endpoint.
pub const NIM_CONTROL_SEND: u8 = 0xB8;
/// Shell → k-nim: exit the NIM session and return to normal shell.
pub const NIM_CONTROL_EXIT: u8 = 0xB9;
/// Shell → k-nim: begin streaming a model-name byte-by-byte.
pub const NIM_CONTROL_MODEL_BEGIN: u8 = 0xBA;
/// Shell → k-nim: commit the streamed model name.
pub const NIM_CONTROL_MODEL_COMMIT: u8 = 0xBB;
/// Shell → k-nim: clear the multi-turn conversation history.
pub const NIM_CONTROL_CLEAR_HISTORY: u8 = 0xBC;
/// Shell → k-nim: begin streaming a port number (decimal digits).
pub const NIM_CONTROL_PORT_BEGIN: u8 = 0xBD;
/// Shell → k-nim: commit the streamed port number.
pub const NIM_CONTROL_PORT_COMMIT: u8 = 0xBE;

pub const CUDA_CONTROL_JOB_BEGIN: u8 = 0xE0;
pub const CUDA_CONTROL_JOB_COMMIT: u8 = 0xE1;
pub const CUDA_CONTROL_REPORT: u8 = 0xE2;
pub const CUDA_CONTROL_RESET: u8 = 0xE3;

// ── VK (graph-native visual bridge) commands (k-shell → k-vk-host) ──────────
/// Shell → k-vk-host: emit a demo graph display-list frame to the visual bridge.
pub const VK_CONTROL_DEMO: u8 = 0xD0;
/// Shell → k-vk-host: clear the visual surface.
pub const VK_CONTROL_CLEAR: u8 = 0xD1;
/// Shell → k-vk-host: emit a bridge status report frame.
pub const VK_CONTROL_REPORT: u8 = 0xD2;
pub const CLIPBOARD_DATA_BEGIN: u8 = 0xF8;
pub const CLIPBOARD_DATA_COMMIT: u8 = 0xF9;
pub const CLIPBOARD_DATA_CLEAR: u8 = 0xFA;
pub const DISPLAY_CONTROL_POINTER_COL: u8 = 0xC0;
pub const DISPLAY_CONTROL_POINTER_ROW: u8 = 0xC1;
pub const DISPLAY_CONTROL_POINTER_VISIBLE: u8 = 0xC2;
pub const DISPLAY_CONTROL_THEME: u8 = 0xC3;
/// V2.15: Subscribe-triggered reactive repaint. Delivered by the runtime to
/// subscriber nodes when their observed node undergoes a structural mutation.
/// `val` encodes the active Use-edge target's registered node property (e.g.
/// the theme index for theme.current → DISPLAY_THEME_WABI / DISPLAY_THEME_SHOJI).
pub const DISPLAY_CONTROL_SUBSCRIBE_TRIGGERED: u8 = 0xC4;
pub const DISPLAY_THEME_WABI: u8 = 0x00;
pub const DISPLAY_THEME_SHOJI: u8 = 0x01;

/// Control command sent to k-core's native.core executor to perform a cooperative context switch.
pub const CORE_CONTROL_SWITCH_CONTEXT: u8 = 0x01;

#[derive(Debug, Clone, Copy)]
pub enum CellResult {
    Done,
    Yield,
    Fault(&'static str),
}

pub const MAX_CELL_EDGES: usize = 12;

#[derive(Clone, Copy)]
pub struct CellEdge {
    pub tag: [u8; 12],
    pub edge_type: u8,
    pub target_vec: u64,
}

impl CellEdge {
    pub const fn new(tag: &str, edge_type: u8, target_vec: u64) -> Self {
        let mut t = [0u8; 12];
        let tb = tag.as_bytes();
        let mut i = 0;
        while i < tb.len() && i < 12 {
            t[i] = tb[i];
            i += 1;
        }
        Self { tag: t, edge_type, target_vec }
    }

    pub const NONE: Self = Self { tag: [0; 12], edge_type: 0, target_vec: 0 };
}

#[derive(Clone, Copy)]
pub struct CellDeclaration {
    pub vec: VectorAddress,
    pub domain_label: &'static str,
    pub name: &'static str,
    pub edges: [CellEdge; MAX_CELL_EDGES],
    pub edge_count: usize,
    pub depends_on: &'static [u64],
}

/// The universal protocol every legacy GOS node must implement.
pub trait NodeCell: core::marker::Send {
    fn declare(&self) -> CellDeclaration;
    /// # Safety
    ///
    /// Caller must guarantee the cell is registered and its runtime
    /// page is reachable; `init` may touch hardware (ports / MSRs) and
    /// is undefined behaviour outside of post-registration boot context.
    unsafe fn init(&mut self);
    fn on_activate(&mut self) -> CellResult;
    fn on_signal(&mut self, signal: Signal) -> CellResult;
    fn on_suspend(&mut self);
    fn state(&self) -> NodeState;
    fn vec(&self) -> VectorAddress;
}

pub struct BootContext {
    pub payload: u64,
}

impl BootContext {
    pub const fn new(payload: u64) -> Self {
        Self { payload }
    }
}

/// Legacy chain-boot compatibility trait.
pub trait PluginEntry {
    const VEC: VectorAddress;
    const WAVEFRONT: u32;
    fn plugin_main(ctx: &mut BootContext);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct PluginId(pub [u8; 16]);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct NodeId(pub [u8; 16]);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct EdgeId(pub [u8; 16]);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct ExecutorId(pub [u8; 16]);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct VectorStorageKey(pub [u8; 16]);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct ModuleId(pub [u8; 16]);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct NodeTemplateId(pub [u8; 16]);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct ResourceId(pub [u8; 16]);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct ModuleHandle(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct NodeInstanceId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct ClaimId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct LeaseEpoch(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct DomainId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct EndpointId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct CapabilityToken(pub u64);

impl PluginId {
    pub const ZERO: Self = Self([0; 16]);

    pub const fn new(raw: [u8; 16]) -> Self {
        Self(raw)
    }

    pub const fn from_ascii(name: &str) -> Self {
        Self(fixed_bytes_16(name))
    }
}

impl NodeId {
    pub const ZERO: Self = Self([0; 16]);
}

impl EdgeId {
    pub const ZERO: Self = Self([0; 16]);
}

impl ExecutorId {
    pub const ZERO: Self = Self([0; 16]);

    pub const fn from_ascii(name: &str) -> Self {
        Self(fixed_bytes_16(name))
    }
}

impl VectorStorageKey {
    pub const ZERO: Self = Self([0; 16]);
}

impl ModuleId {
    pub const ZERO: Self = Self([0; 16]);

    pub const fn new(raw: [u8; 16]) -> Self {
        Self(raw)
    }

    pub const fn from_ascii(name: &str) -> Self {
        Self(fixed_bytes_16(name))
    }
}

impl NodeTemplateId {
    pub const ZERO: Self = Self([0; 16]);

    pub const fn new(raw: [u8; 16]) -> Self {
        Self(raw)
    }

    pub const fn from_ascii(name: &str) -> Self {
        Self(fixed_bytes_16(name))
    }
}

impl ResourceId {
    pub const ZERO: Self = Self([0; 16]);

    pub const fn new(raw: [u8; 16]) -> Self {
        Self(raw)
    }

    pub const fn from_ascii(name: &str) -> Self {
        Self(fixed_bytes_16(name))
    }
}

impl ModuleHandle {
    pub const ZERO: Self = Self(0);

    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }
}

impl NodeInstanceId {
    pub const ZERO: Self = Self(0);

    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }
}

impl ClaimId {
    pub const ZERO: Self = Self(0);

    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }
}

impl LeaseEpoch {
    pub const ZERO: Self = Self(0);

    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }
}

impl DomainId {
    pub const ZERO: Self = Self(0);

    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }
}

impl EndpointId {
    pub const ZERO: Self = Self(0);

    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }
}

impl CapabilityToken {
    pub const ZERO: Self = Self(0);

    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }
}

pub const fn fixed_bytes_16(value: &str) -> [u8; 16] {
    let mut out = [0u8; 16];
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() && i < 16 {
        out[i] = bytes[i];
        i += 1;
    }
    out
}

pub const fn derive_stable_id(namespace: &[u8], local_key: &[u8]) -> [u8; 16] {
    let mut hi: u64 = 0x6C62_272E_07BB_0142;
    let mut lo: u64 = 0x62B8_2175_6295_C58D;

    let mut idx = 0usize;
    while idx < namespace.len() {
        let byte = namespace[idx];
        hi ^= byte as u64;
        hi = hi.wrapping_mul(0x0000_0100_0000_01B3);
        lo ^= (byte as u64) << 1 | 1;
        lo = lo.wrapping_mul(0x0000_0100_0000_01B3);
        idx += 1;
    }

    idx = 0;
    while idx < local_key.len() {
        let byte = local_key[idx];
        hi ^= byte as u64;
        hi = hi.wrapping_mul(0x0000_0100_0000_01B3);
        lo ^= (byte as u64) << 1 | 1;
        lo = lo.wrapping_mul(0x0000_0100_0000_01B3);
        idx += 1;
    }

    let mut out = [0u8; 16];
    let hi_bytes = hi.to_be_bytes();
    let lo_bytes = lo.to_be_bytes();
    idx = 0;
    while idx < 8 {
        out[idx] = hi_bytes[idx];
        out[idx + 8] = lo_bytes[idx];
        idx += 1;
    }
    out
}

pub const fn derive_node_id(plugin_id: PluginId, local_node_key: &str) -> NodeId {
    NodeId(derive_stable_id(&plugin_id.0, local_node_key.as_bytes()))
}

pub const fn derive_edge_id(from: NodeId, to: NodeId, edge_key: &str) -> EdgeId {
    let mut seed = [0u8; 32];
    let mut idx = 0usize;
    while idx < 16 {
        seed[idx] = from.0[idx];
        seed[idx + 16] = to.0[idx];
        idx += 1;
    }
    EdgeId(derive_stable_id(&seed, edge_key.as_bytes()))
}

pub const fn derive_edge_vector(edge_id: EdgeId) -> EdgeVector {
    EdgeVector {
        l4: edge_id.0[0],
        l3: ((edge_id.0[1] as u16) << 4) | ((edge_id.0[2] as u16) >> 4),
        l2: (((edge_id.0[2] as u16) & 0x0F) << 8) | (edge_id.0[3] as u16),
        offset: ((edge_id.0[4] as u16) << 4) | ((edge_id.0[5] as u16) >> 4),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RuntimeNodeType {
    Hardware = 0x01,
    Driver = 0x02,
    Service = 0x03,
    PluginEntry = 0x10,
    Compute = 0x20,
    Router = 0x30,
    Aggregator = 0x40,
    Vector = 0xFF,
}

/// Audit P2 #4 — supervisor sub-domain class derived from a node's
/// `RuntimeNodeType`.  Each runtime node maps to exactly one
/// sub-domain so the supervisor (and tooling) can apply
/// class-uniform isolation/observability policy across plugins:
/// every Hardware node shares the same bare-metal sub-domain, every
/// Driver node shares the kernel-driver sub-domain, etc.  The
/// supervisor's per-plugin domain remains the unit of CR3 isolation;
/// this enum partitions nodes ORTHOGONALLY by class so policy lookup
/// can be `(plugin_domain, sub_domain)` keyed.
///
/// Gen-1 surfaces this on `GraphNodeSummary` so the visualizer and
/// Cypher can colour/filter by sub-domain.  A future supervisor
/// change will use the same mapping for hard isolation buckets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum NodeSubDomain {
    Hardware = 0x01,
    KernelDriver = 0x02,
    Service = 0x03,
    Compute = 0x04,
    Routing = 0x05,
    Vector = 0x06,
}

// ── Phase J.6 — class-based ACL ───────────────────────────────────
//
// Constrain which NodeSubDomain classes are allowed to be on the
// source end of which edge type pointing at which target class.
// Today the policy is intentionally narrow — just one rule that
// keeps Hardware nodes accessible only through their owning
// KernelDriver — but the framework is in place so additional rules
// can land without touching every callsite.
//
// The rule space is (source, edge_kind, target).  Mount/Use/Link
// are the receptive (user-mutable) edge kinds; the others are
// runtime-internal and not gated here.  An edge_kind not listed
// in the policy table is always allowed.
//
// Wired into `gos_supervisor::apply_cypher_mutation` so any Cypher
// CREATE / LINK / REBIND that violates the ACL is rejected with
// `MutationError::DispatcherRejected(ACL_VIOLATION)`.

/// Returns true if a graph mutation creating an edge of kind
/// `edge_kind` from a node in `source_class` to a node in
/// `target_class` is permitted by the runtime ACL.  See module
/// docs for the rule set.
pub const fn sub_domain_allows_edge(
    source_class: NodeSubDomain,
    target_class: NodeSubDomain,
    edge_kind: u8,
) -> bool {
    // Rule J.6.A — only KernelDriver may Mount Hardware.  This is
    // the bedrock isolation: user-class code (Service / Compute /
    // Routing / Vector) cannot directly mount a hardware node into
    // its namespace; it must go through the driver.  Use and Link
    // remain unrestricted in this round.
    if matches!(target_class, NodeSubDomain::Hardware)
        && edge_kind == 1 // ReceptiveEdgeKind::Mount as u8
    {
        return matches!(source_class, NodeSubDomain::KernelDriver);
    }
    true
}

impl RuntimeNodeType {
    pub const fn sub_domain(self) -> NodeSubDomain {
        match self {
            RuntimeNodeType::Hardware => NodeSubDomain::Hardware,
            RuntimeNodeType::Driver => NodeSubDomain::KernelDriver,
            RuntimeNodeType::Service => NodeSubDomain::Service,
            RuntimeNodeType::PluginEntry => NodeSubDomain::Service,
            RuntimeNodeType::Compute => NodeSubDomain::Compute,
            RuntimeNodeType::Router => NodeSubDomain::Routing,
            RuntimeNodeType::Aggregator => NodeSubDomain::Routing,
            RuntimeNodeType::Vector => NodeSubDomain::Vector,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RuntimeEdgeType {
    Call = 0x01,
    Spawn = 0x02,
    Depend = 0x03,
    Signal = 0x04,
    Return = 0x05,
    Mount = 0x06,
    Sync = 0x07,
    Stream = 0x08,
    Use = 0x09,
    /// Phase H.1.x.3.link — user-declared correspondence between a
    /// graph node and an interface-file node, established via the
    /// Cypher `LINK` verb.  Semantically distinct from Mount (which
    /// attaches a node into another's namespace) and Use (which
    /// selects one of several providers): a Link declares "this
    /// runtime node IS represented by that interface descriptor."
    /// No automatic routing happens on Link edges in Gen-1 — they're
    /// metadata edges traversed by tooling.
    Link = 0x0A,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum EntryPolicy {
    Manual = 0x00,
    Bootstrap = 0x01,
    OnDemand = 0x02,
    Background = 0x03,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RoutePolicy {
    Direct = 0x00,
    Weighted = 0x01,
    Broadcast = 0x02,
    FailFast = 0x03,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum GraphEdgeDirection {
    Outbound = 0x01,
    Inbound = 0x02,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PermissionKind {
    PortIo = 0x01,
    IrqBind = 0x02,
    PhysMap = 0x03,
    GraphRead = 0x04,
    GraphWrite = 0x05,
    CapabilityExport = 0x06,
    CapabilityConsume = 0x07,
    ExternalSync = 0x08,
    ScheduleHint = 0x09,
    /// ADR-012 option B — the node's executor is allowed to call
    /// `gos_runtime::node_page`/`edge_page` for a bulk snapshot read,
    /// bypassing per-edge `on_event`/`Subscribe` delivery. This is a
    /// declarative governance marker (`PluginManifest.permissions` is
    /// already a governance-audited array), not a runtime-enforced gate —
    /// `node_page`/`edge_page` themselves don't check the caller declared
    /// this. Any node declaring it takes on an equivalence obligation: its
    /// snapshot reads must be provably a projection of what per-edge
    /// delivery would have produced (see the harness in
    /// `gos-runtime-harness/tests/fast_path_snapshot.rs`), not a
    /// second, independent source of truth. Pure addition — `0x0A` doesn't
    /// renumber `0x01`-`0x09`, so per ADR-015's minor-bump checklist this is
    /// the kind of change that bumps `GOS_ABI_MINOR`, not `GOS_ABI_MAJOR`.
    FastPathSnapshot = 0x0A,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum NodeLifecycle {
    Discovered = 0x00,
    Loaded = 0x01,
    Registered = 0x02,
    Allocated = 0x03,
    Ready = 0x04,
    Running = 0x05,
    Waiting = 0x06,
    Suspended = 0x07,
    Terminated = 0x08,
    Faulted = 0xFF,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ControlPlaneMessageKind {
    Hello = 0x01,
    PluginDiscovered = 0x02,
    NodeUpsert = 0x03,
    EdgeUpsert = 0x04,
    StateDelta = 0x05,
    SnapshotChunk = 0x06,
    Fault = 0x07,
    Metric = 0x08,
    /// A Cypher write mutation was applied successfully.  `subject` is the
    /// caller-supplied source attestation ([u8;16]); `arg0` encodes the
    /// mutation kind and first operand; `arg1` encodes the second operand.
    /// Every `apply_cypher_mutation` success produces exactly one of these.
    /// (Phase H.1.x named this `CypherMutationAudited` on a separate fork;
    /// this is the same wire value and concept under the name already
    /// established elsewhere in this codebase.)
    MutationAudit = 0x09,
    /// `service_system_cycle` hit its per-cycle iteration cap — indicates a
    /// deep causal chain or livelock candidate.  `arg0` = iteration depth at
    /// overflow.  Does NOT mean the system halted; the loop bails and steady-
    /// state picks back up on the next PIT tick.
    CausalOverflow = 0x0A,
    /// A rewrite rule fired and its mutation was applied successfully.
    /// `subject` = rule label ([u8;16]); `arg0` = rule index in the engine;
    /// `arg1` = graph epoch after the mutation.
    RuleApplied = 0x0B,
    /// A reactive Subscribe pair was triggered: the observed node was
    /// structurally mutated (graph_epoch bumped by register_node,
    /// register_edge, or unregister_edge).  `subject` = observed NodeId
    /// (16 bytes); `arg0` = lower 8 bytes of subscriber NodeId (LE u64);
    /// `arg1` = new graph_epoch after the mutation.
    SubscribeTriggered = 0x0C,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ControlPlaneHintKind {
    ScheduleHint = 0x01,
    EdgeReweightHint = 0x02,
    ActivateNode = 0x03,
    QuiesceNode = 0x04,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PermissionSpec {
    pub kind: PermissionKind,
    pub arg0: u64,
    pub arg1: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilitySpec {
    pub name: &'static str,
    pub namespace: &'static str,
    /// Phase J.4 — semantic version of this exported capability.
    /// Resolver picks the highest version that falls inside any
    /// caller's `[min_version, max_version]` window so providers
    /// can evolve without breaking older consumers.  Default for
    /// legacy exports is `CAPABILITY_VERSION_DEFAULT = 1`.
    pub version: u32,
}

impl CapabilitySpec {
    /// Default version stamp for capabilities that haven't been
    /// re-versioned since J.4.  Equals 1.
    pub const DEFAULT_VERSION: u32 = 1;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportSpec {
    pub capability: &'static str,
    pub namespace: &'static str,
    pub required: bool,
    /// Phase J.4 — inclusive lower bound on the provider's version.
    /// Default for legacy imports is `1`.
    pub min_version: u32,
    /// Phase J.4 — inclusive upper bound on the provider's version.
    /// Default for legacy imports is `u32::MAX` (accept anything).
    pub max_version: u32,
}

impl ImportSpec {
    /// Construct a version-agnostic import accepting any provider
    /// version (1..=u32::MAX).  Convenience constructor used by
    /// legacy plugins; new plugins should specify min/max explicitly.
    pub const fn any_version(namespace: &'static str, capability: &'static str, required: bool) -> Self {
        Self { capability, namespace, required, min_version: 1, max_version: u32::MAX }
    }
}

// MODULE_ABI_VERSION uses the same packed-semver layout as GOS_ABI_VERSION.
// Historical value: 1 -> (major=1, minor=0, patch=0).
pub const MODULE_ABI_MAJOR: u8 = 1;
pub const MODULE_ABI_MINOR: u8 = 0;
pub const MODULE_ABI_PATCH: u16 = 0;
pub const MODULE_ABI_VERSION: u32 =
    encode_abi(MODULE_ABI_MAJOR, MODULE_ABI_MINOR, MODULE_ABI_PATCH);

pub const RESOURCE_FRAME_ALLOC: ResourceId = ResourceId::from_ascii("RS.FRAME");
pub const RESOURCE_PAGE_MAPPER: ResourceId = ResourceId::from_ascii("RS.VMM");
pub const RESOURCE_DISPLAY_CONSOLE: ResourceId = ResourceId::from_ascii("RS.CONSOLE");
pub const RESOURCE_HEAP_SOURCE: ResourceId = ResourceId::from_ascii("RS.HEAP");
pub const RESOURCE_GPU_ACCEL: ResourceId = ResourceId::from_ascii("RS.GPU");
// Phase F: persistence resources.  A claim against either of these is
// honored once a real driver/FS is installed (follow-up slices F.1.x
// and F.3.x); structurally registered now so plugins can declare the
// dependency and the supervisor's quota machinery accounts for them.
pub const RESOURCE_BLOCK_DEVICE: ResourceId = ResourceId::from_ascii("RS.BLOCK");
pub const RESOURCE_FILE_HANDLE: ResourceId = ResourceId::from_ascii("RS.FILE");
// Phase G.3: networking.  Plugins claim RESOURCE_SOCKET to signal
// they want TCP/UDP endpoints; the smoltcp-backed driver (G.3.1)
// publishes a SocketDeviceVTable through `gos_protocol::socket`.
pub const RESOURCE_SOCKET: ResourceId = ResourceId::from_ascii("RS.SOCKET");
// Phase G.4: GPU memory accounting.  RESOURCE_GPU_ACCEL stays for
// "want GPU compute"; this new slot is byte-quota-tracked memory.
pub const RESOURCE_GPU_MEMORY: ResourceId = ResourceId::from_ascii("RS.GPUMEM");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ModuleImageFormat {
    Builtin = 0x01,
    ElfReloc = 0x02,
    ElfShared = 0x03,
    FlatBinary = 0x04,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ModuleLifecycle {
    Installed = 0x01,
    Validated = 0x02,
    Mapped = 0x03,
    Instantiated = 0x04,
    Running = 0x05,
    Quiescing = 0x06,
    Stopped = 0x07,
    Faulted = 0xFF,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ModuleFaultPolicy {
    FaultKernelDegraded = 0x01,
    Restart = 0x02,
    RestartAlways = 0x03,
    Manual = 0x04,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SpawnPolicy {
    Singleton = 0x01,
    OnDemand = 0x02,
    OnContention = 0x03,
    Replicated = 0x04,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ClaimPolicy {
    Shared = 0x01,
    Exclusive = 0x02,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PreemptPolicy {
    Never = 0x01,
    Try = 0x02,
    Force = 0x03,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum HeapClass {
    Bootstrap = 0x01,
    Runtime = 0x02,
    Burst = 0x03,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExecutionLaneClass {
    Control = 0x01,
    Io = 0x02,
    Compute = 0x03,
    Background = 0x04,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum NodeInstanceLifecycle {
    Allocated = 0x01,
    Ready = 0x02,
    Running = 0x03,
    WaitingClaim = 0x04,
    Suspended = 0x05,
    Stopped = 0x06,
    Faulted = 0xFF,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ModuleSegmentKind {
    Text = 0x01,
    Rodata = 0x02,
    Data = 0x03,
    Bss = 0x04,
    Stack = 0x05,
    Ipc = 0x06,
    Shared = 0x07,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ModuleMessageKind {
    Data = 0x01,
    Event = 0x02,
    Control = 0x03,
    Interrupt = 0x04,
    CapabilityRevoked = 0x05,
    Fault = 0x06,
    Shutdown = 0x07,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum ModuleCallStatus {
    Ok = 0,
    Retry = 1,
    Denied = -1,
    Unsupported = -2,
    Fault = -3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleDependencySpec {
    pub module_id: ModuleId,
    pub required: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeapQuota {
    pub class: HeapClass,
    pub reserved_pages: u32,
    pub max_pages: u32,
    pub _reserved: u32,
}

impl HeapQuota {
    pub const EMPTY: Self = Self {
        class: HeapClass::Runtime,
        reserved_pages: 0,
        max_pages: 0,
        _reserved: 0,
    };

    pub const fn runtime(max_pages: u32) -> Self {
        Self {
            class: HeapClass::Runtime,
            reserved_pages: 0,
            max_pages,
            _reserved: 0,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceLease {
    pub claim_id: ClaimId,
    pub resource_id: ResourceId,
    pub instance_id: NodeInstanceId,
    pub epoch: LeaseEpoch,
    pub claim_policy: ClaimPolicy,
    pub preempt_policy: PreemptPolicy,
}

impl ResourceLease {
    pub const EMPTY: Self = Self {
        claim_id: ClaimId::ZERO,
        resource_id: ResourceId::ZERO,
        instance_id: NodeInstanceId::ZERO,
        epoch: LeaseEpoch::ZERO,
        claim_policy: ClaimPolicy::Exclusive,
        preempt_policy: PreemptPolicy::Never,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleImageSegment {
    pub kind: ModuleSegmentKind,
    pub virt_addr: u64,
    pub mem_len: u64,
    pub file_offset: u64,
    pub file_len: u64,
    pub flags: u64,
}

impl ModuleImageSegment {
    pub const EMPTY: Self = Self {
        kind: ModuleSegmentKind::Text,
        virt_addr: 0,
        mem_len: 0,
        file_offset: 0,
        file_len: 0,
        flags: 0,
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleMessageHeader {
    pub kind: ModuleMessageKind,
    pub from: EndpointId,
    pub to: EndpointId,
    pub token: CapabilityToken,
    pub length: u16,
    pub _reserved: u16,
}

impl ModuleMessageHeader {
    pub const EMPTY: Self = Self {
        kind: ModuleMessageKind::Data,
        from: EndpointId::ZERO,
        to: EndpointId::ZERO,
        token: CapabilityToken::ZERO,
        length: 0,
        _reserved: 0,
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleMessage {
    pub header: ModuleMessageHeader,
    pub payload: [u8; 48],
}

impl ModuleMessage {
    pub const EMPTY: Self = Self {
        header: ModuleMessageHeader::EMPTY,
        payload: [0; 48],
    };
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ModuleAbiV1 {
    pub abi_version: u32,
    pub log: Option<unsafe extern "C" fn(module: ModuleHandle, level: u8, bytes: *const u8, len: usize) -> ModuleCallStatus>,
    pub send_message:
        Option<unsafe extern "C" fn(module: ModuleHandle, endpoint: EndpointId, message: *const ModuleMessage) -> ModuleCallStatus>,
    pub receive_message:
        Option<unsafe extern "C" fn(module: ModuleHandle, endpoint: EndpointId, out: *mut ModuleMessage) -> ModuleCallStatus>,
    pub resolve_capability:
        Option<unsafe extern "C" fn(module: ModuleHandle, namespace: *const u8, namespace_len: usize, name: *const u8, name_len: usize, out: *mut CapabilityToken) -> ModuleCallStatus>,
    pub open_endpoint:
        Option<unsafe extern "C" fn(module: ModuleHandle, label: *const u8, label_len: usize, out: *mut EndpointId) -> ModuleCallStatus>,
    pub request_pages:
        Option<unsafe extern "C" fn(module: ModuleHandle, page_count: usize, writable: u8, out_base: *mut u64) -> ModuleCallStatus>,
    pub free_pages:
        Option<unsafe extern "C" fn(module: ModuleHandle, base: u64, page_count: usize) -> ModuleCallStatus>,
    pub current_instance:
        Option<unsafe extern "C" fn(module: ModuleHandle, out: *mut NodeInstanceId) -> ModuleCallStatus>,
    pub claim_resource:
        Option<unsafe extern "C" fn(module: ModuleHandle, resource: ResourceId, claim_policy: ClaimPolicy, preempt_policy: PreemptPolicy, out_claim: *mut ClaimId, out_epoch: *mut LeaseEpoch) -> ModuleCallStatus>,
    pub release_claim:
        Option<unsafe extern "C" fn(module: ModuleHandle, claim: ClaimId) -> ModuleCallStatus>,
    pub subscribe_interrupt:
        Option<unsafe extern "C" fn(module: ModuleHandle, irq: u8, endpoint: EndpointId) -> ModuleCallStatus>,
    pub register_lifecycle:
        Option<unsafe extern "C" fn(module: ModuleHandle, endpoint: EndpointId) -> ModuleCallStatus>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ModuleEntry {
    pub module_init:
        Option<unsafe extern "C" fn(abi: *const ModuleAbiV1, handle: ModuleHandle, domain: DomainId) -> ModuleCallStatus>,
    pub module_start:
        Option<unsafe extern "C" fn(abi: *const ModuleAbiV1, handle: ModuleHandle, domain: DomainId) -> ModuleCallStatus>,
    pub module_stop:
        Option<unsafe extern "C" fn(abi: *const ModuleAbiV1, handle: ModuleHandle, domain: DomainId) -> ModuleCallStatus>,
    pub module_suspend:
        Option<unsafe extern "C" fn(abi: *const ModuleAbiV1, handle: ModuleHandle, domain: DomainId) -> ModuleCallStatus>,
    pub module_resume:
        Option<unsafe extern "C" fn(abi: *const ModuleAbiV1, handle: ModuleHandle, domain: DomainId) -> ModuleCallStatus>,
}

impl ModuleEntry {
    pub const NONE: Self = Self {
        module_init: None,
        module_start: None,
        module_stop: None,
        module_suspend: None,
        module_resume: None,
    };
}

/// ADR-019 §五 item 5 — how a module's entry point is invoked, split by
/// `image_format`.  `ModuleEntry`'s fields are real Rust function
/// pointers compiled into the kernel binary: correct for
/// `ModuleImageFormat::Builtin`, but meaningless for a
/// `ElfReloc`/`ElfShared` image, whose "entry" is a virtual address
/// inside a *runtime-loaded*, per-domain-isolated image that can only be
/// reached via a Ring 3 + CR3-switch transition, not a direct call.
///
/// No live code path constructs `Loaded` yet — the ring3 dispatch it
/// names (`Supervisor::enter_loaded_module`) is a documented stub
/// pending a fresh attempt at the boot hang recorded in the ADR's own
/// §五 item 5 entry. This type exists so that work can land as "wire the
/// dispatch" instead of "redesign the descriptor shape" when it resumes.
#[derive(Clone, Copy)]
pub enum ModuleEntryPoint {
    /// Ring 0, direct-call lifecycle callbacks. The only valid shape for
    /// `ModuleImageFormat::Builtin`.
    Native(ModuleEntry),
    /// Ring 3 entry into a loaded ELF image
    /// (`ModuleImageFormat::ElfReloc`/`ElfShared`). `entry_offset` is
    /// relative to the domain's `image_base`; the supervisor resolves
    /// the absolute VA once the domain is mapped and enters it through
    /// the ring3 trampoline instead of calling it directly. A loaded
    /// process has one entry point, not separate init/start/stop/
    /// suspend/resume callbacks (ADR-019's POSIX-process model), so
    /// there is no `ModuleEntry` payload here.
    Loaded { entry_offset: u64 },
}

impl ModuleEntryPoint {
    pub const NONE: Self = Self::Native(ModuleEntry::NONE);
}

#[derive(Clone, Copy)]
pub struct ModuleDescriptor {
    pub abi_version: u32,
    pub module_id: ModuleId,
    pub name: &'static str,
    pub version: u32,
    pub image_format: ModuleImageFormat,
    pub fault_policy: ModuleFaultPolicy,
    pub dependencies: &'static [ModuleDependencySpec],
    pub permissions: &'static [PermissionSpec],
    pub exports: &'static [CapabilitySpec],
    pub imports: &'static [ImportSpec],
    pub segments: &'static [ModuleImageSegment],
    pub entry: ModuleEntryPoint,
    pub signature: Option<&'static [u8]>,
    /// Bit-packed module attributes.
    ///
    ///   bit 0  -> privilege: 0 = Kernel (Ring 0), 1 = User (Ring 3).
    ///             See `Privilege` and `ModuleDescriptor::privilege`.
    ///   bits 1..63 reserved.
    ///
    /// Encoded into the existing `flags: u64` so every pre-E.3 descriptor
    /// (`flags: 0`) reads back as `Privilege::Kernel` — zero source
    /// breakage.
    pub flags: u64,
    /// ADR-019 §五 Phase 1 — the loaded image bytes `segments` describes
    /// offsets into (the same buffer `gos_loader::gosmod::load_etdyn`
    /// wrote), needed later at `map_module` time to populate a domain's
    /// image window (`k_vmm::map_module_segments`'s own `image_bytes`
    /// parameter). Empty for every `Builtin` descriptor -- compiled-in
    /// modules have no runtime image to carry, they ARE the kernel
    /// binary. New trailing field with a default (`&[]`), so every
    /// pre-existing descriptor is unaffected (ADR-015 minor-bump
    /// checklist rule 2).
    pub image_bytes: &'static [u8],
}

/// Phase E.3 — execution-level privilege a module's instances run at.
/// Today every builtin is `Kernel`; user-level requires both an
/// ELF-loaded module image (B.4.6.x) and the syscall trampoline
/// (E.2, already wired).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Privilege {
    Kernel = 0,
    User = 1,
}

pub const MODULE_FLAG_USER: u64 = 1 << 0;
/// Phase G.1 — PluginTier flag.  Bit 0 was Privilege::User.  Bit 1 is
/// PluginTier::App: when set, the module's `on_init` runs lazily via
/// the runtime pump (signal-driven), NOT during the synchronous boot
/// init pass.  Default (bit clear) = PluginTier::Kernel — `on_init`
/// runs synchronously during `boot_builtin_graph`'s kernel-tier init
/// pass, BEFORE interrupts are enabled.
///
/// The split exists because hardware drivers (PIC, GDT, IDT, PIT,
/// PS/2) must finish their setup before the first IRQ fires, while
/// graph clients (shell, cypher, ai, chat) only need to be alive
/// once the system is interactive.  Mixing them through one
/// pump-driven path (the previous design) means an App that blocks
/// on init takes the kernel down with it.
pub const MODULE_FLAG_APP: u64 = 1 << 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PluginTier {
    Kernel = 0,
    App = 1,
}

impl ModuleDescriptor {
    pub const fn privilege(&self) -> Privilege {
        if self.flags & MODULE_FLAG_USER != 0 {
            Privilege::User
        } else {
            Privilege::Kernel
        }
    }

    pub const fn tier(&self) -> PluginTier {
        if self.flags & MODULE_FLAG_APP != 0 {
            PluginTier::App
        } else {
            PluginTier::Kernel
        }
    }
}

impl ModuleDescriptor {
    pub const fn empty(module_id: ModuleId, name: &'static str) -> Self {
        Self {
            abi_version: MODULE_ABI_VERSION,
            module_id,
            name,
            version: 1,
            image_format: ModuleImageFormat::Builtin,
            fault_policy: ModuleFaultPolicy::Manual,
            dependencies: &[],
            permissions: &[],
            exports: &[],
            imports: &[],
            segments: &[],
            entry: ModuleEntryPoint::NONE,
            signature: None,
            flags: 0,
            image_bytes: &[],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VectorRef {
    pub storage_key: VectorStorageKey,
    pub hint_len: u8,
    pub hint: [f32; 4],
}

impl VectorRef {
    pub const NONE: Self = Self {
        storage_key: VectorStorageKey::ZERO,
        hint_len: 0,
        hint: [0.0; 4],
    };
}

#[derive(Debug, Clone, Copy)]
pub struct NodeSpec {
    pub node_id: NodeId,
    pub local_node_key: &'static str,
    pub node_type: RuntimeNodeType,
    pub entry_policy: EntryPolicy,
    pub executor_id: ExecutorId,
    pub state_schema_hash: u64,
    pub permissions: &'static [PermissionSpec],
    pub exports: &'static [CapabilitySpec],
    pub vector_ref: Option<VectorRef>,
}

#[derive(Debug, Clone, Copy)]
pub struct EdgeSpec {
    pub edge_id: EdgeId,
    pub from_node: NodeId,
    pub to_node: NodeId,
    pub edge_type: RuntimeEdgeType,
    pub weight: f32,
    pub acl_mask: u64,
    pub route_policy: RoutePolicy,
    pub capability_namespace: Option<&'static str>,
    pub capability_binding: Option<&'static str>,
    pub vector_ref: Option<VectorRef>,
}

#[derive(Debug, Clone, Copy)]
pub struct PluginManifest {
    pub abi_version: u32,
    pub plugin_id: PluginId,
    pub name: &'static str,
    pub version: u32,
    pub depends_on: &'static [PluginId],
    pub permissions: &'static [PermissionSpec],
    pub exports: &'static [CapabilitySpec],
    pub imports: &'static [ImportSpec],
    pub nodes: &'static [NodeSpec],
    pub edges: &'static [EdgeSpec],
    pub signature: Option<&'static [u8]>,
    pub policy_hash: [u8; 16],
}

/// Audit P2 #5 — verify every declared edge in a plugin manifest is
/// well-formed and self-rooted.  Returns `true` when all edges pass:
///   * `edge_id != EdgeId::ZERO` (real hash output)
///   * `from_node != NodeId::ZERO` and `to_node != NodeId::ZERO`
///   * `from_node` matches one of the manifest's own `nodes` entries
///
/// Cross-plugin edges must flow through `imports`/`depends_on`, which
/// the bundle loader auto-synthesises into Mount/Depend edges.  This
/// check closes the spoof hole where a malicious plugin could declare
/// an edge that *originates* in some other plugin's node.
pub fn manifest_edges_well_formed(manifest: &PluginManifest) -> bool {
    for edge in manifest.edges {
        if edge.edge_id == EdgeId::ZERO
            || edge.from_node == NodeId::ZERO
            || edge.to_node == NodeId::ZERO
        {
            return false;
        }
        if !manifest.nodes.iter().any(|n| n.node_id == edge.from_node) {
            return false;
        }
    }
    true
}

impl PluginManifest {
    pub const fn empty(plugin_id: PluginId, name: &'static str) -> Self {
        Self {
            abi_version: GOS_ABI_VERSION,
            plugin_id,
            name,
            version: 1,
            depends_on: &[],
            permissions: &[],
            exports: &[],
            imports: &[],
            nodes: &[],
            edges: &[],
            signature: None,
            policy_hash: [0; 16],
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct KernelSignalPacket {
    pub tag: u8,
    pub arg0: u64,
    pub arg1: u64,
    pub arg2: u64,
}

impl KernelSignalPacket {
    pub const fn new(kind: KernelSignalKind, arg0: u64, arg1: u64, arg2: u64) -> Self {
        Self {
            tag: kind as u8,
            arg0,
            arg1,
            arg2,
        }
    }

    pub const fn terminate() -> Self {
        Self::new(KernelSignalKind::Terminate, 0, 0, 0)
    }
}

pub const fn signal_to_packet(signal: Signal) -> KernelSignalPacket {
    match signal {
        Signal::Call { from } => KernelSignalPacket::new(KernelSignalKind::Call, from, 0, 0),
        Signal::Spawn { payload } => KernelSignalPacket::new(KernelSignalKind::Spawn, payload, 0, 0),
        Signal::Interrupt { irq } => KernelSignalPacket::new(KernelSignalKind::Interrupt, irq as u64, 0, 0),
        Signal::Data { from, byte } => KernelSignalPacket::new(KernelSignalKind::Data, from, byte as u64, 0),
        Signal::Control { cmd, val } => KernelSignalPacket::new(KernelSignalKind::Control, cmd as u64, val as u64, 0),
        Signal::Terminate => KernelSignalPacket::terminate(),
        Signal::Posix { number } => KernelSignalPacket::new(KernelSignalKind::Posix, number as u64, 0, 0),
    }
}

pub const fn packet_to_signal(packet: KernelSignalPacket) -> Signal {
    match packet.tag {
        x if x == KernelSignalKind::Call as u8 => Signal::Call { from: packet.arg0 },
        x if x == KernelSignalKind::Spawn as u8 => Signal::Spawn { payload: packet.arg0 },
        x if x == KernelSignalKind::Interrupt as u8 => Signal::Interrupt { irq: packet.arg0 as u8 },
        x if x == KernelSignalKind::Data as u8 => Signal::Data {
            from: packet.arg0,
            byte: packet.arg1 as u8,
        },
        x if x == KernelSignalKind::Control as u8 => Signal::Control {
            cmd: packet.arg0 as u8,
            val: packet.arg1 as u8,
        },
        x if x == KernelSignalKind::Posix as u8 => Signal::Posix { number: packet.arg0 as u8 },
        _ => Signal::Terminate,
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct KernelAbi {
    pub abi_version: u32,
    pub log: Option<unsafe extern "C" fn(level: u8, bytes: *const u8, len: usize)>,
    pub alloc_pages: Option<unsafe extern "C" fn(page_count: usize) -> *mut u8>,
    pub free_pages: Option<unsafe extern "C" fn(ptr: *mut u8, page_count: usize)>,
    pub emit_signal:
        Option<unsafe extern "C" fn(target: u64, packet: KernelSignalPacket) -> i32>,
    pub resolve_capability:
        Option<unsafe extern "C" fn(namespace: *const u8, namespace_len: usize, name: *const u8, name_len: usize) -> u64>,
    pub emit_control_plane:
        Option<unsafe extern "C" fn(kind: u8, subject: *const u8, subject_len: usize, arg0: u64, arg1: u64)>,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ExecutorContext {
    pub abi: *const KernelAbi,
    pub node_id: NodeId,
    pub vector: VectorAddress,
    pub state_ptr: *mut u8,
    pub state_len: usize,
    /// Active supervisor-issued instance for this dispatch.
    /// `NodeInstanceId::ZERO` means the node is not (yet) bound to a
    /// supervisor instance — typical for boot-time builtin nodes.
    pub instance_id: NodeInstanceId,
    /// Set by on_event when returning ExecStatus::Route.
    /// The runtime looks up this key in the node's conditional-route table
    /// and posts `route_signal` (below) to the resolved target.
    /// 0xFF means "no route" (default).
    pub route_key: u8,
    /// The signal to forward when ExecStatus::Route is returned.
    /// Initialised to the current event's packet before on_event is called.
    /// The node may overwrite this to emit a *different* signal than the
    /// one that triggered it — enabling signal-transformation pipelines.
    pub route_signal: KernelSignalPacket,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NodeEvent {
    pub edge_id: EdgeId,
    pub source_node: NodeId,
    pub signal: KernelSignalPacket,
}

/// Maximum number of conditional routes a node may declare.
pub const MAX_CONDITIONAL_ROUTES: usize = 8;

/// One branch in a node's conditional-route table.
///
/// When `on_event` returns `ExecStatus::Route`, the runtime looks up
/// `ctx.route_key` in the table and posts the current signal to the
/// matching `target`.  If no entry matches the key the signal is dropped
/// (same semantics as returning `Done` with no route registered).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ConditionalRoute {
    /// The u8 token the node writes into `ctx.route_key`.
    pub key: u8,
    /// Destination node vector.
    pub target: VectorAddress,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecStatus {
    /// Processing complete; no further routing.
    Done = 0,
    /// Node is waiting for a future wakeup.
    Yield = 1,
    /// Unrecoverable error; supervisor may restart.
    Fault = 2,
    /// Conditional route: read `ctx.route_key` to find the next target.
    /// The original signal is forwarded to the resolved node.
    Route = 3,
}

// ---------------------------------------------------------------------------
// Node Telemetry - graph-native observability primitive
// ---------------------------------------------------------------------------

pub const MAX_TELEMETRY_ENTRIES: usize = 8;

/// Unit hint for telemetry display.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TelemetryUnit {
    Count   = 0,
    Bytes   = 1,
    KiB     = 2,
    MiB     = 3,
    Percent = 4,
}

/// A single telemetry key-value pair.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TelemetryEntry {
    pub key: &'static str,
    pub value: u64,
    pub unit: TelemetryUnit,
}

impl TelemetryEntry {
    pub const EMPTY: Self = Self { key: "", value: 0, unit: TelemetryUnit::Count };
}

/// Snapshot of a node's telemetry - up to 8 entries.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NodeTelemetry {
    pub entries: [TelemetryEntry; MAX_TELEMETRY_ENTRIES],
    pub count: usize,
}

impl NodeTelemetry {
    pub const EMPTY: Self = Self {
        entries: [TelemetryEntry::EMPTY; MAX_TELEMETRY_ENTRIES],
        count: 0,
    };
}

// ---------------------------------------------------------------------------
// Node Executor VTable
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy)]
// `NodeTelemetry` carries `&'static str` keys.  In a heterogeneous-language
// FFI this would be unsound, but the GOS ABI is Rust-only — every plugin
// is a Rust crate, the telemetry payload never crosses an ABI boundary
// to a non-Rust caller.  Allow the lint at the type level.
#[allow(improper_ctypes_definitions)]
pub struct NodeExecutorVTable {
    pub executor_id: ExecutorId,
    pub on_init: Option<unsafe extern "C" fn(ctx: *mut ExecutorContext) -> ExecStatus>,
    pub on_event: Option<unsafe extern "C" fn(ctx: *mut ExecutorContext, event: *const NodeEvent) -> ExecStatus>,
    pub on_suspend: Option<unsafe extern "C" fn(ctx: *mut ExecutorContext) -> ExecStatus>,
    pub on_resume: Option<unsafe extern "C" fn(ctx: *mut ExecutorContext) -> ExecStatus>,
    pub on_teardown: Option<unsafe extern "C" fn(ctx: *mut ExecutorContext) -> ExecStatus>,
    /// Optional telemetry callback - returns current metrics for graph inspection.
    pub on_telemetry: Option<unsafe extern "C" fn() -> NodeTelemetry>,
}

// ── Builtin plugin descriptor ─────────────────────────────────────────────────
// A self-contained description exported by each k-* crate so that
// builtin_bundle.rs can iterate over them instead of hardcoding everything.

#[derive(Clone, Copy)]
pub struct NativeNodeBinding {
    pub vector: VectorAddress,
    pub local_node_key: &'static str,
    pub executor: NodeExecutorVTable,
}

#[derive(Clone, Copy)]
pub struct BuiltinPluginDescriptor {
    pub manifest: PluginManifest,
    pub granted_permissions: &'static [PermissionSpec],
    pub nodes: &'static [NativeNodeBinding],
    pub register_hook: Option<fn(&mut BootContext)>,
}

#[derive(Debug, Clone, Copy)]
pub struct ControlPlaneEnvelope {
    pub version: u16,
    pub kind: ControlPlaneMessageKind,
    pub subject: [u8; 16],
    pub arg0: u64,
    pub arg1: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct StateDelta {
    pub node_id: NodeId,
    pub state: NodeLifecycle,
    pub tick: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct GraphSnapshot {
    pub plugin_count: usize,
    pub node_count: usize,
    pub edge_count: usize,
    pub ready_queue_len: usize,
    pub signal_queue_len: usize,
    /// High-priority queue depth: Control / Spawn / Terminate signals waiting
    /// ahead of the normal `signal_queue`.
    pub control_queue_len: usize,
    pub tick: u64,
    /// Structural epoch at which this snapshot was taken (ADR-004 §2.3).
    /// A mutation committed at epoch `e` is visible iff `graph_epoch >= e`;
    /// readers compare against a prior snapshot's epoch to decide whether the
    /// graph changed. An atomic batch (e.g. a `Use` rebind) advances this by
    /// exactly one, so no reader observes a half-applied mutation.
    pub graph_epoch: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct GraphNodeSummary {
    pub vector: VectorAddress,
    pub node_id: NodeId,
    pub plugin_id: PluginId,
    pub plugin_name: &'static str,
    pub local_node_key: &'static str,
    pub node_type: RuntimeNodeType,
    pub sub_domain: NodeSubDomain,
    pub lifecycle: NodeLifecycle,
    pub entry_policy: EntryPolicy,
    pub executor_id: ExecutorId,
    pub export_count: usize,
    /// Cumulative signals dispatched to this node since registration.
    pub signal_count: u64,
}

impl GraphNodeSummary {
    pub const EMPTY: Self = Self {
        vector: VectorAddress::new(0, 0, 0, 0),
        node_id: NodeId::ZERO,
        plugin_id: PluginId::ZERO,
        plugin_name: "",
        local_node_key: "",
        node_type: RuntimeNodeType::Hardware,
        sub_domain: NodeSubDomain::Hardware,
        lifecycle: NodeLifecycle::Discovered,
        entry_policy: EntryPolicy::Manual,
        executor_id: ExecutorId::ZERO,
        export_count: 0,
        signal_count: 0,
    };
}

/// Process-table summary for one graph node — per-node signal activity and
/// outbound edge count.  Returned by `gos_runtime::proc_page()` sorted by
/// vector address, analogous to a `ps` listing.
#[derive(Debug, Clone, Copy)]
pub struct NodeProcSummary {
    pub vector: VectorAddress,
    pub local_node_key: &'static str,
    pub plugin_name: &'static str,
    pub lifecycle: NodeLifecycle,
    /// Cumulative signals dispatched to this node since registration.
    pub signal_count: u32,
    /// Number of outbound edges currently registered from this node.
    pub edge_out_count: u16,
}

impl NodeProcSummary {
    pub const EMPTY: Self = Self {
        vector: VectorAddress::new(0, 0, 0, 0),
        local_node_key: "",
        plugin_name: "",
        lifecycle: NodeLifecycle::Discovered,
        signal_count: 0,
        edge_out_count: 0,
    };
}

/// V2.24 — one entry in the per-node signal trace ring (like `strace -p <pid>`).
///
/// `kind == 0` is the EMPTY sentinel: `KernelSignalKind` values start at 0x01,
/// so zero is never a real signal.  Use this to detect unfilled ring slots.
#[derive(Clone, Copy)]
pub struct NodeTraceEntry {
    /// Sender's raw vector address (`VectorAddress::from_u64(self.from)` to decode).
    /// `0` for kernel-initiated signals (Spawn, Interrupt, Terminate).
    pub from:   u64,
    /// Value of `signal_count` just *before* this dispatch (monotonically increasing).
    pub serial: u32,
    /// Signal kind discriminant — matches `KernelSignalKind` u8 values.
    /// `0` = EMPTY (no signal recorded in this ring slot yet).
    pub kind:   u8,
    /// For `Control`: cmd byte.  For `Interrupt`: irq byte.  For `Data`: the data byte.
    /// `0` for all other kinds.
    pub cmd:    u8,
}

impl NodeTraceEntry {
    pub const EMPTY: Self = Self { from: 0, serial: 0, kind: 0, cmd: 0 };
}

/// V2.25 — one entry in the per-node lifecycle event log (like `journalctl -u <service>`).
///
/// Records each `NodeLifecycle` state transition with the monotonic tick at
/// which it occurred.  `tick == 0 && lifecycle == 0` is the EMPTY sentinel.
#[derive(Clone, Copy)]
pub struct NodeLogEntry {
    /// Monotonic runtime tick when this lifecycle transition occurred.
    pub tick:      u64,
    /// New `NodeLifecycle` state, encoded as its `#[repr(u8)]` discriminant.
    pub lifecycle: u8,
    pub _pad:      [u8; 7],
}

impl NodeLogEntry {
    pub const EMPTY: Self = Self { tick: 0, lifecycle: 0, _pad: [0u8; 7] };
}

#[derive(Debug, Clone, Copy)]
pub struct GraphEdgeSummary {
    pub edge_vector: EdgeVector,
    pub edge_id: EdgeId,
    pub direction: GraphEdgeDirection,
    pub from_vector: VectorAddress,
    pub from_key: &'static str,
    pub to_vector: VectorAddress,
    pub to_key: &'static str,
    pub edge_type: RuntimeEdgeType,
    pub route_policy: RoutePolicy,
    pub capability_namespace: Option<&'static str>,
    pub capability_binding: Option<&'static str>,
    pub weight: f32,
    pub acl_mask: u64,
}

impl GraphEdgeSummary {
    pub const EMPTY: Self = Self {
        edge_vector: EdgeVector::ZERO,
        edge_id: EdgeId::ZERO,
        direction: GraphEdgeDirection::Outbound,
        from_vector: VectorAddress::new(0, 0, 0, 0),
        from_key: "",
        to_vector: VectorAddress::new(0, 0, 0, 0),
        to_key: "",
        edge_type: RuntimeEdgeType::Signal,
        route_policy: RoutePolicy::Direct,
        capability_namespace: None,
        capability_binding: None,
        weight: 0.0,
        acl_mask: 0,
    };
}

// ---------------------------------------------------------------------------
// Plugin inventory types — lsmod-style listing (V2.20)
// ---------------------------------------------------------------------------

/// Public load state for a graph plugin — returned in `PluginSummary`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PluginState {
    Discovered = 0x00,
    Loaded     = 0x01,
    Faulted    = 0xFF,
}

impl PluginState {
    pub const fn as_str(self) -> &'static str {
        match self {
            PluginState::Discovered => "discovered",
            PluginState::Loaded     => "loaded",
            PluginState::Faulted    => "faulted",
        }
    }
}

/// One-row summary for a registered graph plugin.
/// Returned by `gos_runtime::plugin_page()`, analogous to `lsmod` output.
#[derive(Debug, Clone, Copy)]
pub struct PluginSummary {
    pub plugin_id:  PluginId,
    pub name:       &'static str,
    pub version:    u32,
    pub state:      PluginState,
    /// Number of nodes currently registered under this plugin.
    pub node_count: usize,
}

impl PluginSummary {
    pub const EMPTY: Self = Self {
        plugin_id:  PluginId::ZERO,
        name:       "",
        version:    0,
        state:      PluginState::Discovered,
        node_count: 0,
    };
}


#[derive(Debug, Clone, Copy)]
pub struct ControlPlaneHint {
    pub kind: ControlPlaneHintKind,
    pub subject: [u8; 16],
    pub arg0: u64,
    pub arg1: u64,
}

// ---------------------------------------------------------------------------
// Graph diff types — structural mutation changelog (like `git log` for the graph)
// ---------------------------------------------------------------------------

/// What kind of structural change occurred at a given epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum GraphDiffKind {
    NodeAdded      = 0,
    NodeRemoved    = 1,
    EdgeAdded      = 2,
    EdgeRemoved    = 3,
    /// V2.51: observability checkpoint — node state captured into the diff ring
    /// without modifying graph structure.  Epoch is unchanged; signal_count,
    /// lifecycle, and edge_out_count are readable from the diff-ring label
    /// via `node checkpoint <vec>` or by querying `graph diff`.
    NodeCheckpoint = 4,
}

impl GraphDiffKind {
    pub const fn is_addition(self) -> bool {
        matches!(self, GraphDiffKind::NodeAdded | GraphDiffKind::EdgeAdded)
    }
    pub const fn is_node(self) -> bool {
        matches!(self, GraphDiffKind::NodeAdded | GraphDiffKind::NodeRemoved | GraphDiffKind::NodeCheckpoint)
    }
}

/// One entry in the structural mutation ring — recorded on every node/edge add or remove.
#[derive(Debug, Clone, Copy)]
pub struct GraphDiffEntry {
    /// Graph epoch immediately after this mutation.
    pub epoch: u64,
    pub kind: GraphDiffKind,
    /// For node events: the node's VectorAddress. For edge events: the from-node vector.
    pub from_vector: VectorAddress,
    /// For edge events: the to-node vector. Zero for node events.
    pub to_vector: VectorAddress,
    /// Human-readable key (local_node_key or edge key), zero-padded to 16 bytes.
    pub label: [u8; 16],
}

impl GraphDiffEntry {
    pub const EMPTY: Self = Self {
        epoch: 0,
        kind: GraphDiffKind::NodeAdded,
        from_vector: VectorAddress::new(0, 0, 0, 0),
        to_vector: VectorAddress::new(0, 0, 0, 0),
        label: [0u8; 16],
    };

    pub fn label_str(&self) -> &str {
        let end = self.label.iter().position(|&b| b == 0).unwrap_or(16);
        core::str::from_utf8(&self.label[..end]).unwrap_or("?")
    }
}
