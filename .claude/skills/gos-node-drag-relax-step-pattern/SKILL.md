---
name: gos-node-drag-relax-step-pattern
description: For interactive drag-to-move of a projected 3D object in fbtest.rs (or any similar screen-space-to-world-space manipulation), move the dragged element by inverting project_pt's rotation on the screen-space mouse delta (not by re-deriving world position from screen position), then let the rest of the scene react via one relax_step iteration per frame with the dragged node pinned -- don't touch layout_force (that's for full initial layout, not incremental drag reaction).
---

# Node-Drag Pattern: Inverse-Projected Delta + Pinned Incremental Relax

## The rule

To drag a node that's rendered via a rotating camera projection (`project_pt`), don't try to unproject the 2D screen position back to a 3D world position each frame (ambiguous without a depth constraint, and drifts). Instead:

1. On press, hit-test using the *previous frame's* cached screen projection (`snap_nx`/`snap_ny`/`snap_nr` in this codebase) -- consistent with how the existing `do_pick` already works, one-frame-stale is imperceptible at frame rate.
2. Each frame while dragging, take the raw screen-space mouse delta (`mdx`, `mdy` scaled by the same sensitivity constant used for cursor movement, so the node visually tracks the cursor) and invert `project_pt`'s rotation math to get a world-space delta at the node's *current* depth (screen-parallel plane -- the drag doesn't push the node toward/away from the camera). Apply that delta directly to the node's world position (`px[i]`/`py[i]`/`pz[i]`).
3. Let the rest of the graph react via **one iteration per frame** of the same incremental force-relaxation function used for post-drag settling (`relax_step` here), with the dragged node passed as a *pinned* index that accumulates forces like every other node but never gets displaced by them. This is a separate function from the full initial-layout pass (`layout_force`) -- don't call the full layout function per frame, it's a much heavier multi-iteration convergence pass meant for one-shot initial placement, not real-time incremental reaction.
4. Connected edges need **no extra code** to follow the dragged node -- if the render loop already re-projects every node's screen position from current world position every frame (as it should for a rotating scene) and draws edges from that same per-frame array, edge-following is automatic.

Guard the depth computation with a floor well above zero before dividing by it (`depth.max(1.0)` or similar) -- an extreme drag delta or a spurious input-glitch packet pushing the node's projected depth toward/through the camera plane would otherwise blow up or sign-flip the inverse-projection math.

Also gate the press-time hit-test on `!popup_vis` if this codebase has an info-popup UI that anchors at the same node's screen position -- otherwise a click meant to interact with the popup (e.g. re-clicking the same node to close it) can misfire as the start of a drag.

## Why it's non-obvious

The natural instinct is "convert 2D click position back to a 3D point" which requires picking an arbitrary depth assumption and produces visible drift as the camera rotates. The inverse-delta approach sidesteps this by never needing an absolute unprojection -- only a *relative* screen-to-world delta at a known, already-correct depth (the node's own current depth). It's also easy to accidentally call the full-layout function per frame by reflex ("just re-run the layout") without noticing it's a much more expensive multi-pass convergence routine, not designed for 60fps incremental updates.

## GOSKernel context

`crates/gos-kernel/src/fbtest.rs`: `project_pt` (the forward projection to invert), `relax_step` (new, incremental, pinned-node-aware -- distinct from `layout_force`, the full multi-iteration initial-layout pass), the `ndrag` branch in `render_frame`, and the press-time hit-test block using `snap_nx`/`snap_ny`/`snap_nr`.

## From this session

Implemented for the first physically-draggable-node feature in the 3D desktop. Self-review caught the popup-anchor hit-test conflict and the missing depth floor before either was exercised live; both were fixed before the feature shipped, no live bug from either.
