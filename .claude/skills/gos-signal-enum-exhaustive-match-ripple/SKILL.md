---
name: gos-signal-enum-exhaustive-match-ripple
description: Adding a new variant to gos_protocol::Signal (the runtime signal-payload enum, distinct from RuntimeEdgeType::Signal the graph edge kind) breaks exhaustive matches in a known, bounded set of files -- use `cargo check --workspace` as the checklist rather than manually grepping every plugin's proc.rs/pre.rs, since most already have a wildcard arm and don't need touching. Apply whenever adding, removing, or renaming a Signal variant.
---

# Signal enum changes: let the compiler find the exhaustive matches, don't grep for them

## The rule

`gos_protocol::Signal` (`Call`/`Spawn`/`Interrupt`/`Data`/`Control`/`Terminate`/...) is referenced by pattern in ~29 files across the tree (`grep -rl "Signal::Call {" crates/`), but only a small, specific subset actually match it **exhaustively** (no `_ =>` wildcard) and will fail to compile on a new variant:

- `gos-protocol/src/lib.rs`: `signal_to_packet` (exhaustive, no wildcard -- must add an arm)
- `gos-runtime/src/lib.rs`: `signal_trace_fields`, `signal_kind_str` (both exhaustive)
- Exactly 5 of the 12 `crates/k-*/src/pre.rs` driver files share one copy-pasted `signal_kind_code(signal: Signal) -> u8` with no wildcard: `k-panic`, `k-cpuid`, `k-gdt`, `k-pic`, `k-serial`. The other 7 (`k-virtio-gpu`, `k-chat`, `k-nim`, `k-shell`, `k-net`, `k-ime`, `k-mouse`) either have a wildcard or a different shape and don't need touching.
- A handful of `proc.rs` files with a fully exhaustive `match signal { ... }` dispatch and no wildcard -- as of 2026-08-13 this was `k-ai/src/proc.rs` and `k-cuda-host/src/proc.rs`. Most other `proc.rs` files (e.g. `k-net/src/proc.rs`) have a `_ => { ... }` fallback and are unaffected.
- `gos-protocol/src/stem.rs`'s `on_signal` has a wildcard and forwards unrecognized signals to `self.behavior.on_signal(signal)` -- correct behavior for a new variant, no edit needed.

Don't try to manually audit which of the 29 grep hits are exhaustive vs wildcarded -- add the variant, run `cargo check --workspace`, fix every `error[E0004]: non-exhaustive patterns` the compiler reports, then re-run until clean. This is faster and can't miss a site, unlike grep-based auditing.

`packet_to_signal` (the reverse direction, `KernelSignalPacket -> Signal`) already has a wildcard fallback (`_ => Signal::Terminate`) so it won't break -- but still add a proper arm there, or the new variant silently round-trips as the wrong signal.

## Why it's non-obvious

`Signal::Terminate` looks like a rare, special-cased variant (a lifecycle signal, not a "normal" one), so it's easy to assume most `match signal` sites already treat it generically via a wildcard. In practice roughly half the driver `pre.rs` files hand-roll the exact same non-wildcarded classifier function, apparently copy-pasted once and never deduplicated into a shared helper -- so the ripple isn't proportional to how "special" the new variant conceptually is, it's proportional to how many files happened to copy that particular boilerplate.

## GOSKernel context

Hit adding `Signal::Posix { number: u8 }` for ADR-019 §四 (POSIX signals, commit `003f8dc`). The compiler-driven sweep took two `cargo check --workspace` rounds: round 1 surfaced `k-cuda-host/proc.rs` + the two `gos-runtime` helpers, round 2 (after fixing those) surfaced the 5 `pre.rs` files -- errors don't all surface in one pass because `cargo check --workspace` stops walking a crate's reverse-dependents once that crate itself fails to compile.
