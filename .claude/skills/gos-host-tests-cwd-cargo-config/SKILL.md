---
name: gos-host-tests-cwd-cargo-config
description: Running `cargo test`/`cargo check` for a `host-tests/*-harness` crate via `--manifest-path` from the repo root silently builds against the wrong target and produces bizarre, inconsistent "std not found" / "Result not found" / "cannot find macro `matches`" cascades -- Cargo's `.cargo/config.toml` discovery walks up from the process's actual CWD, not from `--manifest-path`, so it picks up the repo root's `target = "x86_64-gos-kernel.json"` override instead of the harness's own local override back to the host triple. Apply whenever a host-tests crate fails to compile with errors that look like the whole standard prelude vanished.
---

# host-tests crates need real `cd`, not `--manifest-path` from repo root

## The rule

Every `host-tests/*-harness/` crate carries its own `.cargo/config.toml` that overrides the repo root's default:

```
# E:\GOSKernel\.cargo\config.toml
[build]
target = "x86_64-gos-kernel.json"   # the no_std kernel target

# E:\GOSKernel\host-tests\gos-supervisor-harness\.cargo\config.toml
[build]
target = "x86_64-pc-windows-msvc"   # the real host triple, for std-backed tests
```

Cargo's config-file discovery walks **up from the process's current working directory**, not from wherever `--manifest-path` points. So:

```bash
# WRONG -- cwd is the repo root, so the root .cargo/config.toml wins,
# and gos-supervisor gets built for x86_64-gos-kernel.json even though
# this is a std-using host test.
cd E:/GOSKernel
cargo test --manifest-path "E:/GOSKernel/host-tests/gos-supervisor-harness/Cargo.toml" --quiet

# RIGHT -- cwd is inside the harness, so its own config.toml applies.
cd E:/GOSKernel/host-tests/gos-supervisor-harness
cargo test --quiet
```

Always `cd` into the actual harness directory before running `cargo test`/`cargo check` there. Passing `--manifest-path` alone is not equivalent and will not warn you -- it just silently resolves config from the wrong directory.

## Why it's non-obvious

The failure doesn't look like a target mismatch. It looks like the crate's own code is broken: `error[E0463]: can't find crate for std`, or on a different run of the *exact same command*, a 349-line cascade of `error[E0425]: cannot find type 'Result' in this scope` / `cannot find macro 'matches'` -- as if the entire language prelude vanished. The two different failure shapes for the same underlying cause (sometimes hitting the "no_std needs std but can't have it" path, sometimes hitting a raw "no prelude at all" path depending on which cfg gate loses) makes it look like flaky build-cache corruption. It isn't -- `cargo clean -p <crate>` and even deleting the entire shared target directory for that triple do **not** fix it, because the actual resolved `--target` is wrong on every single invocation, deterministically, for as long as CWD is the repo root.

The tell: read the *first* error in the raw (non-`tail`ed) output, not the one that happens to scroll into view. It always says `the x86_64-gos-kernel target may not support the standard library` somewhere in that first block on at least one of the runs -- that's the real cause; every other error in the cascade is downstream noise from the same wrong-target resolution.

## GOSKernel context

Hit while adding `gos_supervisor::fork_process` (ADR-019 §五-6) and its host test -- `cargo test --manifest-path host-tests/gos-supervisor-harness/Cargo.toml` from repo-root cwd produced the cascade above on three separate attempts (including after `cargo clean -p gos-supervisor` and after deleting the entire shared `x86_64-pc-windows-msvc` target subdirectory), each time with a superficially different first error. Switching to `cd host-tests/gos-supervisor-harness && cargo test --quiet` fixed it immediately with zero other changes -- confirming the harness's own code, and the workspace-level `cargo check --workspace` result, had been fine the whole time.
