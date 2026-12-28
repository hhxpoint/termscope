# Changelog

All notable changes to TermScope are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [0.5.0] - 2026-12-28

### Added
- **暖铜 / 暖纸双主题设计系统**：全新 Ember 暖铜深色与 Paper 暖纸浅色主题（`data-theme` + CSS 变量），顶栏一键切换并跨窗口实时同步；xterm.js 配色与主题联动；设置页支持终端字号实时调整（12/13/14/15px）。
- **资源洞察与持续阈值告警**：新增「资源洞察」视图，提供 CPU 均值/P50/P95、内存 P95、GPU 峰值与核心离散度 σ 指标，多维时间序列图（CPU/内存/GPU/显存可切换图例）、核心负载排行、进程生灭快照差分观察与历史 CSV 导出（UTF-8 BOM）。后端 `HistorySample` 新增 `gpu_percent` 与 `gpu_mem_percent`（`#[serde(default)]` 向后兼容）。
- **告警规则引擎**：连续 N 次采样越限才触发、60 秒冷却抑制告警风暴；基于 `localStorage` 租约（3.5s TTL）在多窗口间选举单一评估者，规则与事件跨窗口同步，支持自定义指标/阈值/持续次数与预设模板。
- **多终端协同工作区**：`WorkspaceStore` 持久化到 `%APPDATA%\TermScope\workspaces.json`（临时文件 + 原子重命名写入），内置「全栈协同开发 / Rust 构建矩阵 / 系统应急诊断」3 组预设，支持 1–8 路会话 CRUD 与参数校验；`POST /api/workspaces/{id}/launch` 批量创建 ConPTY 会话并在提示符就绪后投递启动命令。
- **1/2/4 独立分屏、命令片段库与广播**：多终端视图支持单屏/双屏/四宫格独立窗格（每格可下拉切换不同会话）；命令片段库支持内置片段与自定义本地保存；显式广播模式支持勾选目标会话（默认全部运行中会话）并调用 `POST /api/terminals/broadcast` 一次投递到多个会话，返回逐会话 `delivered` / `failed` 明细。
- **全局指令台**：`Ctrl+K` 呼出，支持页面跳转、新建 CMD/PowerShell、切换主题、新建共享后端窗口、启动工作区，以及按进程名或 PID 检索并定位到进程页；完整键盘上下选择与 Enter 执行、Esc 关闭。
- **进程树与治理增强**：进程页新增列表/进程树切换（防循环与深度上限保护、层级缩进）、快捷范围筛选（CPU ≥ 20% / 正在用 GPU / 内存 ≥ 512 MiB）与当前筛选结果 CSV 导出。
- 总览新增综合负载压力态势带（CPU 45% + 内存 35% + GPU 20% 加权）与快捷操作入口；顶栏常驻全局指令台、主题切换、快速会话与多开窗口入口。

### Changed
- 仪表盘由冷色青蓝改为暖铜棕 + 琥珀金配色；版本号统一升级至 `0.5.0`。
- 单元测试扩充至 55 项（工作区 CRUD/原子持久化/输入校验、GPU 历史字段等）。

### Fixed
- **多窗口创建在 Windows 主线程死锁**：此前 `new_window` 为同步 IPC 命令（在主线程执行），托盘与单实例回调也在主线程直接调用 `WebviewWindowBuilder::build()`，导致 WebView2 初始化等待主事件循环分发回调而永久卡在 `about:blank`、主事件循环阻塞。现改为 `async` IPC 命令（`spawn_blocking`）与独立工作线程（`std::thread::spawn`）执行 `.build()`，主事件循环保持消息泵转发；打开窗口的标签在构建完成后返回，失败时记录错误并唤起主窗口。

## [0.4.0] - 2026-12-17

### Added
- **External terminal discovery**: `GET /api/terminals` now returns an `external` list of interactive shells running anywhere on the machine outside TermScope (Windows Terminal tabs, classic console windows, IDE terminals ...), computed live from each snapshot. One-shot invocations (`cmd /c`, `powershell -Command`) and shells already managed/mirrored are filtered out; console brokers (`OpenConsole.exe`/`conhost.exe`) resolve to the real terminal host in `parent_name`.
- **External terminal mirroring with two-way sync**: `POST /api/terminals/attach { "pid": N }` spawns a hidden console bridge (`TermScope.exe|termscope-cli.exe --console-bridge <pid>`) that attaches to the target console (ConPTY or classic conhost), mirrors the visible screen as live ANSI frames and injects xterm.js input as Win32 key events — typing on either side is reflected on the other. Closing a mirrored session only detaches the bridge; the external terminal is never terminated.
- **Terminal UI**: new **外部终端** section in the 终端 view with live candidates and 接入 buttons; mirrored sessions get an 外部/外部镜像 badge, 双向同步 status, and 断开 action (detach-only).
- **Process command lines** are now populated in snapshots (`ProcessRefreshKind::with_cmd`), improving process details and external-shell filtering.
- Bridge input mapping covers printable text (including Unicode fallback), Enter/Tab/Backspace/Esc, Ctrl+letter, arrow keys, Home/End/Delete/PageUp/PageDown.

### Notes
- External mirroring relies on the Win32 console API (`AttachConsole`, `CONIN$`/`CONOUT$`, `ReadConsoleOutputCharacterW`, `WriteConsoleInputW`) and therefore requires the same user/session and a non-elevated target; elevated consoles report an attach error inside the session view. Full-screen TUI apps are mirrored as screen snapshots; scrollback of the real window is not part of the mirrored view.
- Snapshot/terminal JSON is backwards compatible (new `kind` field defaults to `con_pty` when omitted).

## [0.3.1] - 2026-12-16

### Added
- **Multi-window support** (single backend, many windows): the collector, terminal manager and loopback API stay in one process while any number of TermScope windows can be opened — launching the executable again, tray menu **新建窗口**, or the new sidebar **新建窗口** button (browser dev mode opens a new tab). All windows share live data, terminals and the same API port with no conflicts.
- `new_window` Tauri command and `win-*` window labels; capability pattern updated to cover runtime windows.

### Changed
- Re-launching the executable no longer just focuses the existing window; it opens an additional window (the `--minimized` autostart argument still only reveals the main window).
- Closing the `main` window hides TermScope to the tray; extra windows close normally.

## [0.3.0] - 2026-12-16

### Added
- **GPU monitoring (vendor-neutral, DXGI + PDH)**: hardware adapters with name, vendor, dedicated/shared memory totals and live utilization from `\GPU Engine(*)\Utilization Percentage`; per-engine breakdown (3D / Copy / Video Decode / Video Encode / Video Processing / Legacy Overlay); dedicated/shared memory usage from `GPU Adapter Memory` and `GPU Process Memory`; graceful fallback when counters are unavailable (VM, remote session, older Windows) and filtering of software (WARP) / indirect-display adapters.
- **Per-process GPU metrics**: `gpu_percent` (sum of engine utilization, capped at 100), `gpu_dedicated_bytes`, `gpu_shared_bytes`.
- **Richer process details**: owning `user`, `thread_count` (single Toolhelp snapshot), `handle_count` and scheduler `priority` class (`Idle` … `Realtime`), alongside existing command line, executable path, runtime and disk I/O.
- **Dashboard GPU cards**: per-adapter utilization, engine bars and VRAM usage; **GPU column and GPU sort** in the process table; expanded process details now show user, threads/handles, priority and GPU memory.
- **CLI**: `sys` prints a GPU section; `ps` table includes a GPU% column; JSON output automatically carries the new fields.
- Snapshot schema version bumped to **2**.

### Notes
- Research references for the implementation: System Informer (`plugins/ExtendedTools/counters.c`, PDH GPU counters), LibreHardwareMonitor (hardware sensors), Microsoft PDH / DXGI docs, and Steam overlay's documented Task-Manager-aligned GPU utilization semantics (busiest engine for overall GPU load).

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

[0.5.0]: https://github.com/hhxpoint/termscope/releases/tag/v0.5.0
[0.4.0]: https://github.com/hhxpoint/termscope/releases/tag/v0.4.0
[0.3.1]: https://github.com/hhxpoint/termscope/releases/tag/v0.3.1
[0.3.0]: https://github.com/hhxpoint/termscope/releases/tag/v0.3.0
[0.2.0]: https://github.com/hhxpoint/termscope/releases/tag/v0.2.0
[0.1.0]: https://github.com/hhxpoint/termscope/releases/tag/v0.1.0
