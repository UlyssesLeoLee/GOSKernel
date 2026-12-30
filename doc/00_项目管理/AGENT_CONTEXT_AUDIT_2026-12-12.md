# Agent context audit — 2026-12-12

## Decision

Do not shrink the root `AGENTS.md` in this pass. It is 8,688 UTF-8 bytes / 163 lines and contains current, high-signal kernel constraints, toolchain facts, QEMU verification guidance, and Git/worktree protections. These are not interchangeable with historical notes.

The root `.cursorrules` was 1,280 bytes and repeated much of the same architecture and implementation policy. It also used shortened document paths that did not match the canonical paths in `AGENTS.md`. It is now a small Cursor compatibility entry that delegates to `AGENTS.md` and points to task-specific skills only when relevant.

The repository has 97 Agent/Skill instruction files. Most are narrow algorithm or implementation lessons under `.claude/skills/`; they are task-triggered references, not a reason to delete them or load them all by default.

## Validation scope

- Confirmed the new `.cursorrules` references the existing root `AGENTS.md` and canonical governance documents.
- No source code, graph rules, skill content, or build/test behavior was changed.
- No CI budget gate was added: a universal 8 KiB threshold would reject the current useful kernel entrypoint without evidence that further reduction improves task outcomes.

## Follow-up evaluation

If context reduction is evaluated later, compare the current entrypoint against a task-specific subset of the two governance documents and relevant skill(s). Do not compare against all 97 skills loaded together; that is not the normal runtime path.
