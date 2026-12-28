# TermScope 架构与工程边界

## 进程与线程拓扑

TermScope 采用 **单后端、多窗口、控制面与数据面分离** 的结构：

- 第一个启动的桌面进程持有完整后端：`Monitor` 独立采样线程、`tokio` 多线程运行时上的 axum HTTP/WebSocket 服务、`TerminalManager`（ConPTY 会话注册表与 reader/waiter 线程）以及 `WorkspaceStore`（本地 JSON 持久化）。
- 再次启动可执行文件、点击托盘「新建窗口」、侧栏「新建窗口」或顶栏「多开窗口」只创建新的 `WebviewWindow`（标签 `win-*`），共享同一端口（默认 `127.0.0.1:47921`）和同一份会话表。
- 关闭主窗口仅隐藏到系统托盘；关闭额外窗口不会关闭后端，也不会中断任何正在运行的 ConPTY shell。删除镜像会话仅终止隐藏的 `--console-bridge` 桥接进程并调用 `FreeConsole`，绝不结束外部目标进程。

## 模块职责

| Crate / 目录 | 职责 | 关键约束 |
| --- | --- | --- |
| `termscope-core` | `Snapshot`、`ProcessInfo`、进程树构建与循环保护、历史环形缓冲（容量 900，1 Hz 下 15 分钟）、安全策略 | 不依赖 Windows API，纯逻辑单测 |
| `termscope-sys` | `sysinfo` 采样、DXGI 适配器枚举、PDH GPU 引擎/显存计数、Win32 句柄/权限封装、`--console-bridge` 外部控制台镜像 | 所有 Win32 调用带 `SAFETY` 注释与 RAII 句柄关闭；外部镜像限制同一用户非提权控制台 |
| `termscope-terminal` | ConPTY 会话生命周期、512 KiB 字节环形缓冲（支持 `since` 增量游标）、DSR 光标查询自动应答、2048 帧广播通道、关闭时进程树回收 | 回收子进程前在句柄上校验 PID + 创建时间，避免 PID 复用误杀 |
| `termscope-daemon` | 采样循环、`tokio::sync::watch` 快照分发、REST/WS 鉴权与工作区/广播路由、`WorkspaceStore` | 仅绑定 `127.0.0.1`；除 `/api/health` 外校验 Bearer Token（常量时间比较） |
| `termscope-cli` | `ps` / `sys` / `top` / `kill` / `trim` / `serve` / `autostart` 与隐藏 `--console-bridge` 入口 | 与桌面内嵌 API 复用同一 `termscope-daemon` |
| `src-tauri` | WebView 窗口、托盘、隐藏到托盘、额外窗口创建、`app_info` / `set_autostart` IPC、内嵌 API | 单实例回调对 `--minimized` 与普通再次启动区别处理 |
| `web` | React + TypeScript + xterm.js：总览、资源洞察、进程、多终端协同、设置与 `Ctrl+K` 指令台 | 告警规则/事件存 `localStorage` 并监听 `storage` 跨窗同步；告警评估通过租约 key 去重 |

## 本地持久化与数据模型

TermScope 是 local-first 工具，刻意不引入关系型数据库：

1. `config.json`：API 端口、随机令牌、采样间隔等运行配置（位于 `%APPDATA%\TermScope`）。
2. `workspaces.json`：工作区配置列表（`version` + `profiles[]`），更新时先写 `.json.tmp` 再重命名，防止半写文件损坏配置。首次启动若文件不存在或解析失败则写入 3 组内置预设。
3. 内存态历史环形缓冲：900 个采样点，字段包含 `cpu_percent`、`mem_used_bytes`、`mem_total_bytes`、`gpu_percent`、`gpu_mem_percent`、`taken_at_ms`，退出进程后不持久化。
4. 浏览器 `localStorage`：主题偏好（`termscope_theme_v1`）、终端字号（`termscope_term_font`）、告警规则与最近 120 条告警事件、自定义命令片段。

## 安全护栏与不变量

- 进程终止前：检查禁止名单（19 个关键系统进程名 + PID 0/4 + 自身 PID），再调用 `IsProcessCritical` 拒绝终止系统关键进程，最后在同一进程句柄上比较 PID 与启动时间。
- 广播与启动命令输入拒绝 NUL 字节，广播数据限制 1–16384 字节、目标最多 64 个会话；工作区名称、描述、命令长度与单行性均在后端校验。
- WebSocket 终端流顺序：`info` → 积压 `output`（0 或多个）→ `synced` → 实时 `output` → `exit`。前端在 `synced` 之前拦截 xterm 自动产生的光标位置应答，避免重放积压时向 shell 注入过期转义序列。

## 本地构建与发布经验

1. Windows MSVC 构建前先执行 `source scripts/dev-env.sh`，确保 `INCLUDE`、`LIB` 与 `rc.exe` 指向匹配的 SDK（`10.0.22621`）与 MSVC（`14.43.34808`）。CLI 与桌面二进制必须一起编译，保证隐藏 `--console-bridge` 逻辑一致。
2. 前端先执行 `npm run build`（含 `tsc --noEmit`）再构建 `termscope-app`，因为 Tauri `frontendDist` 指向 `web/dist`。
3. 验证发布产物时按可执行文件完整路径定位旧进程，不要使用命令行模糊匹配，避免误杀桥接子进程或执行脚本本身。
4. 通过 WebView2 环境变量 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=<port>` 启动桌面程序后，可用 CDP（Playwright `connectOverCDP`）对真实桌面 WebView 做端到端点击与截图，而不是只验证浏览器开发页。
5. 发布流水线 `.github/workflows/release.yml` 在打 `v*` 标签后生成 `termscope-windows-x64.zip`（内含改名后的 `TermScope-windows-x64.exe`、`termscope-cli-windows-x64.exe` 与 `SHA256SUMS.txt`）并上传到对应 GitHub Release。作品站若直链 Release 资产，应以下载后的真实字节计算 SHA-256 与文件大小。
6. Windows 上运行时创建额外窗口绝不能阻塞主线程：`WebviewWindowBuilder::build()` 内部触发 `run_on_main_thread_with_event_loop_blocking`，WebView2 初始化又依赖主事件循环分发回调。包在 `app.run_on_main_thread(...)` 里虽然能让 `.build()` 被主事件循环执行，但 WebView2 初始化子任务仍等不到消息泵而永久卡在 `about:blank`。官方 wry#583 约束的正确做法是：IPC 用 `async fn` + `spawn_blocking` 直接执行 `.build()`，托盘菜单/单实例回调用 `std::thread::spawn` 移到工作线程执行；切勿用 `run_on_main_thread` 包同步 `.build()`。
7. 桌面 E2E（CDP 驱动 WebView2）必须显式归一 `localStorage` 持久化状态（如主题 `termscope_theme_v1`）：WebView2 用户数据目录跨测试运行保留上次主题，会导致首屏主题断言与开关方向偶发失败；同理，在 CDP `/json/list` 中查找新窗口时应按「目标 Page 对象不在点击前集合内」筛选，并兼容初始 `about:blank` URL。
