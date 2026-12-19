# RustSteam — agent instructions

RustSteam is a lightweight alternative client for Steam on Windows 11 x64, written in Rust with Slint (GUI) and Cargo. The official Steam client stays installed and untouched. Goal: the most complete Steam alternative that is technically and legally feasible, with minimal resource use.

## Priorities (in this order)
1. Low RAM, then low CPU, then no background activity.
2. Fast startup, few dependencies, small binary.
3. Stability, then clean minimal dark UI, then maintainability, then features.

## Rules
- Work in small steps: one task = one small, verifiable result. Never start unrelated features or large rewrites.
- One task = one session. Do not mix tasks in a single session.
- Before editing, read the files you will change. Treat existing code as the source of truth. Do not recreate existing files or silently remove functionality.
- No new dependency without a clear reason (RAM, binary size, maintenance, Windows support). Explain it first and wait for approval.
- No `unsafe` unless unavoidable; if used, isolate it and explain why.
- Handle errors explicitly. Do not block the UI thread. Use async only where it gives a real benefit.
- Keep UI separate from logic: business logic goes in `src/lib.rs` and its modules, testable without opening a window. `src/main.rs` and `src/ui` stay thin.
- Use only official, documented Steam interfaces. Never bypass DRM, Steam Guard or authentication, and never extract credentials.
- Do not read or print `.env` files, tokens or keys.

## Verification
After each change run, in this order: `cargo fmt --check`, `cargo clippy --all-targets --locked --offline -- -D warnings`, `cargo test --locked --offline`.
Never say something compiles or passes unless you ran the command and saw it succeed. If a check was not run, say it is unverified.
Do not run the GUI app yourself unless asked.

## Definition of done
A task is ready only when `cargo fmt --check`, `cargo clippy --all-targets --locked --offline -- -D warnings` and `cargo test --locked --offline` have passed and the output of the commands is shown in the report. For UI tasks the user confirms readiness after launching the exe; never declare a UI task ready yourself.

## Steam data facts
- `BytesToDownload` in appmanifest is NOT the remainder but the total size of the current download job. Remainder = `BytesToDownload - BytesDownloaded`.
- The game's state is determined by `StateFlags`, not by byte counters.
- The «Running» status is not determined by any exe in the game folder.

## Reporting
Reply to the user in Russian; keep code, identifiers and comments in English. Report rule: after each task state the changed files, the output of the commands, why, what was verified, what remains, and known downsides. Do not claim features exist that are not implemented. Ask a question only when a missing decision materially affects the implementation.

Current state: see docs/STATUS.md
