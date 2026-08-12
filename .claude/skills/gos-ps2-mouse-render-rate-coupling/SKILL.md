---
name: gos-ps2-mouse-render-rate-coupling
description: If a user reports "the cursor/drag doesn't track my hand" or "feels laggy" in the fbtest.rs desktop, don't assume it's purely a MOUSE_SENSITIVITY tuning problem -- k_mouse::take_motion() drains ALL accumulated PS/2 packet deltas once per render_frame() call, so at a slow frame rate several real mouse events coalesce into one big jump before the user ever sees where the cursor landed; raising sensitivity at a slow frame rate makes overshoot worse, not better.
---

# PS/2 Mouse Input Is Coupled to Render Frame Rate, Not Independently Sampled

## The rule

`k-mouse`'s IRQ handler (`crates/k-mouse/src/proc.rs::apply_delta`) accumulates every real PS/2 packet into `MOTION_DX`/`MOTION_DY` atomics as it arrives -- that part is fine, nothing is lost. But `fbtest.rs::render_frame()` calls `k_mouse::take_motion()` exactly once per call, which *drains* (swaps to zero) the full accumulated delta and applies it to the cursor in one shot. If `render_frame()` is slow (e.g. blocked on a slow LFB blit -- see `gos-mtrr-write-combining-lfb`), several real mouse-move events pile up between frames and get applied as one large, sudden jump. This reads to a user as "the cursor doesn't track my hand" or "drag misses the target" -- it looks like a sensitivity problem but the root cause is the frame rate.

Diagnostic signature to watch for: if you add a debug print at the press-time hit-test (`cur_x`/`cur_y` vs. `snap_nx`/`snap_ny`/`snap_nr`) and see the press landing at an extreme screen edge or corner on the very first attempt, that's overshoot from coalesced deltas, not a broken hit-test. Raising `MOUSE_SENSITIVITY` in that state makes it *worse* (verified this session: 3.0 -> edge overshoot; 8.0 at a still-not-fast-enough frame rate -> three consecutive misses including one landing at the exact corner `(W-1, 0)`). The fix that actually worked was raising the frame rate first (cut render resolution 1920x1080 -> 1280x720), *then* retuning sensitivity upward once coalescing was no longer the dominant factor.

There is no full fix available without a bigger architecture change: either decouple cursor-position updates from full-scene rendering (a faster, separate polling path), or switch to an absolute-position input device (QEMU `usb-tablet`), which needs a USB HID stack GOSKernel doesn't have. A real one-time capped-per-frame delta clamp (apply at most N pixels/frame, carry the remainder to next frame instead of draining it all) was considered but not implemented -- it trades "occasional overshoot" for "occasional feels-capped," a different tuning problem, not obviously better.

## Why it's non-obvious

The natural hypothesis when a drag doesn't work is "the hit-test math is wrong" or "the sensitivity constant is wrong" -- both are plausible-sounding and both are what got tried first. The actual cause only became visible by adding temporary serial diagnostics at the exact press-time hit-test and watching where presses actually landed across multiple live sessions: a coordinate 1px from the extreme screen edge on the very first attempt is a strong, specific signature that's easy to miss without that log.

## GOSKernel context

`crates/gos-kernel/src/fbtest.rs`: `MOUSE_SENSITIVITY` const (currently 4.0, with its own doc comment recording the full tuning history and why 8.0 was tried and reverted), the press-time hit-test block, and `render_frame`'s single `k_mouse::take_motion()` call. `crates/k-mouse/src/proc.rs::apply_delta` is where the underlying accumulate-then-drain happens.

## From this session

User-reported "drag doesn't move the ball" traced through: hit-test logic reviewed and found correct on paper -> temporary DRAGDBG serial logging added -> real press coordinates showed landing in the taskbar zone / screen corners, not near any sphere -> resolution cut (1920x1080 -> 1280x720) dropped frame time from ~20-35ms to ~10-12ms -> a clean, confirmed successful hit+drag was logged at that point -> further sensitivity increase to 8.0 (explicit request) made it measurably worse again, confirming frame rate (not the multiplier) was the load-bearing fix.
