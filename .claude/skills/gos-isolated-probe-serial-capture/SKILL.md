---
name: gos-isolated-probe-serial-capture
description: To get real, trustworthy per-frame kernel telemetry (PERF/FBF/LOOP serial lines) or verify a live-session bug without disturbing the user's actual running QEMU window, launch a separate, isolated qemu-system-x86_64 instance against a COPY of the built image with COM1 routed to a real file (-serial file:<path>) instead of stdio -- inherited-stdio capture through nested cargo/xtask process trees is unreliable on Windows.
---

# Isolated QEMU Probe with Serial-to-File Capture

## The rule

When you need real runtime numbers or diagnostic output from GOSKernel and either (a) don't want to disturb a user's live interactive session, or (b) can't reliably capture the inherited stdio of `xtask run`'s `qemu-system-x86_64` child through a Bash-tool-backgrounded `cargo run` chain, do this instead:

1. Copy the already-built image to a scratch path (never point two QEMU instances at the same image file concurrently -- Windows file locking and potential concurrent writes are both real risks): `cp <target>/x86_64-gos-kernel/release/gos-kernel-uefi.img <scratch>/probe.img`.
2. Launch directly, bypassing xtask, with COM1 as a real file and no display:
   ```
   qemu-system-x86_64 -drive if=pflash,format=raw,readonly=on,file=<ovmf-code.fd> \
     -drive format=raw,file=<scratch>/probe.img \
     -accel whpx -accel tcg \
     -serial file:<scratch>/com1.log \
     -serial tcp:127.0.0.1:<port>,server,nowait \
     -serial tcp:127.0.0.1:<port2>,server,nowait \
     -display none -no-reboot &
   ```
   Match COM2/COM3 topology to whatever the real interactive launch uses (`xtask::run_interactive`) if diagnosing something topology-sensitive -- an unattached COM3 with literally nothing on it floats and reads back `0xFF` forever (see the `vk_drain_input` floating-bus finding from this session), which is a different failure mode than a real TCP chardev with no client connected (that one correctly reports "no data").
3. Let it run in the background for enough real time to accumulate the telemetry you need (PERF/FBF lines print every 60 frames in `fbtest.rs`), then read the log file directly with grep -- don't rely on the Bash tool's own captured stdout for a background QEMU launch, it can silently be empty even when the process is genuinely running and producing output.
4. Clean up: stop only the probe process (filter by its distinct image path in `Get-CimInstance Win32_Process`), never blanket-kill all `qemu-system-x86_64.exe` processes if a real user session might also be running.

## Why it's non-obvious

The natural first attempt -- pipe `xtask run --release`'s stdout through the Bash tool -- sometimes works and sometimes silently captures zero bytes even though the QEMU process is confirmed alive via `Get-Process`, with no clear pattern for which. This isn't a code bug to fix, it's an environment quirk (nested process stdio inheritance across `cargo run` → xtask binary → `qemu-system-x86_64.exe` on Windows) to route around, not debug.

## GOSKernel context

Used to get the real `PERF fill=...us rope=...us sphere=...us ring=...us ui=...us` and `FBF <frame> blit=...us` lines `fbtest.rs::render_frame` emits every 60 frames, and `LOOP #<n> svc=...us rf=...us` from `main.rs`'s scheduling loop -- the only ground truth for "is this actually faster," never trust a theoretical estimate over these.

## From this session

Used to diagnose the LFB blit as the dominant per-frame cost (see `gos-mtrr-write-combining-lfb`), to verify the MTRR fix's real effect size, and to measure the 1920x1080 -> 1280x720 resolution cut's effect, all without interrupting the user's own testing session running in parallel.
