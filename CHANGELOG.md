# Changelog

All notable changes to TermScope are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [0.2.0] - 2026-12-15

### Added
- **Desktop app (Tauri 2 + React/TypeScript + xterm.js)**: four views (Overview, Processes, Terminals, Settings) with a dark cockpit UI, URL hash routing, and real-time WebSocket snapshots.
- **Tray & Windows integration**: hide-to-tray on window close, tray menu (show / quit), single-instance focus, `--minimized` start, and opt-in "start with Windows" (`HKCU\...\Run`) shared with the CLI (`termscope-cli autostart`).
- **Multi-terminal management (ConPTY)**: `termscope-terminal` crate with per-session reader/waiter threads, byte-addressed 512 KiB output ring buffer, 2048-event broadcast channel, process-tree cleanup on close, and headless cursor-query (DSR) auto-reply for agent sessions.
- **Terminal REST + WebSocket API**: `GET/POST /api/terminals`, `GET/DELETE /api/terminals/{id}`, `POST /input`, `POST /resize`, `GET /output?since=&max_bytes=`, and bidirectional `GET /stream` (`info` → backlog `output` → `synced` → live `output` → `exit`; client `input` / `resize`).
- **Desktop frontend pipeline**: Vite dev server with `/api` proxy + token bootstrap; production bundle embedded into the Tauri binary; `scripts/gen-icons.mjs` generates the pixel-art PNG/ICO icon set with zero dependencies.
- **Process safety hardening**: PID + creation-time verification now documented and reused by terminal tree cleanup; quick process-table helper for request paths.
- **CI & release automation**: `.github/workflows/ci.yml` (frontend build, clippy `-D warnings`, tests, desktop build) and `.github/workflows/release.yml` (Windows release zip + GitHub Release on tags).
- **Docs**: rewritten README covering desktop usage, API reference, security model, shared toolchain notes and roadmap.

### Changed
- Raised the CORS layer for the loopback API so the desktop WebView and the Vite dev server can call it directly (bearer token remains the security boundary).
- Sampling interval minimum raised to 200 ms to match the sysinfo CPU update interval.
- CLI binary renamed to `termscope-cli.exe` to avoid a Windows case-insensitive filename collision with the desktop `TermScope.exe`.

### Fixed
- sysinfo Windows per-process CPU baseline now warmed up with two refreshes so the first sample is meaningful.
- ConPTY startup now works without an attached terminal emulator in headless sessions (`ESC[6n` auto-reply).
- One-shot ConPTY commands report exit codes promptly (dedicated waiter thread closes the pseudo console after the shell exits).
- Closing a running terminal kills the process tree before releasing the input pipe, preventing premature shell exit.
- `INCLUDE` and Windows SDK `bin` (`rc.exe`) added to `scripts/dev-env.sh` for Tauri C++/resource build scripts.

## [0.1.0] - 2026-12-15

### Added
- Rust workspace foundations: `termscope-core` (snapshot model, process tree/sort, history ring, safety policy), `termscope-sys` (sysinfo monitor, Win32 wrappers for critical-process check, PID-checked termination, working-set trimming, elevation check), `termscope-daemon` (sampler thread, HTTP/WS API), and `termscope-cli` (`ps`, `sys`, `top`, `kill`, `trim`, `serve`).
- Local loopback HTTP + WebSocket API with bearer-token auth, constant-time token comparison, protected-process list + `IsProcessCritical` guard, and history ring endpoint.

[0.2.0]: https://github.com/hhxpoint/termscope/releases/tag/v0.2.0
[0.1.0]: https://github.com/hhxpoint/termscope/releases/tag/v0.1.0
