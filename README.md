# TermScope

**Windows 上的多终端资源协同管理系统** —— 一个用 Rust + Tauri 2 + ConPTY 编写的本地优先驾驶舱：在暖铜 / 暖纸双主题界面里统一管理 **1/2/4 分屏终端与协同工作区**、**外部终端双向镜像**、**GPU / 进程深度治理**与**持续阈值告警**，并提供面向 CLI / AI Agent 的本地 HTTP + WebSocket API。

[![CI](https://github.com/hhxpoint/termscope/actions/workflows/ci.yml/badge.svg)](https://github.com/hhxpoint/termscope/actions/workflows/ci.yml)

> 状态：**v0.5.0** —— 暖铜/暖纸双主题、资源洞察与告警、协同工作区、1/2/4 分屏、片段库与广播、外部终端双向镜像、单后端多窗口全部可用。55 项测试通过，`clippy --workspace --all-targets -- -D warnings` 零告警。

作品介绍与界面实拍：[hhxpoint.github.io/work/termscope](https://hhxpoint.github.io/work/termscope/)

---

## 功能特性

### 桌面驾驶舱（Tauri 2 + React）
- **五个视图**：总览（压力态势带、CPU/内存曲线、双卡 GPU、分核负载、Top 进程、磁盘/网络）、资源洞察（P50/P95 分位、多维时间序列、核心离散度、持续阈值告警、进程生灭、CSV 导出）、进程（列表/进程树、快捷筛选、CSV 导出、安全处置）、多终端协同（1/2/4 分屏、工作区、外部镜像、片段与广播）、设置（主题/字号、开机自启、本地 API、安全护栏）。
- **暖铜 Ember / 暖纸 Paper 双主题**：顶栏一键切换、跨窗口实时同步，终端 xterm.js 配色与全局联动；终端字号 12–15px 实时可调。
- **全局指令台与效率工具**：`Ctrl+K` 检索页面、会话、工作区、主题与进程（支持名称/PID）；顶栏快速新建会话、多开窗口。
- **常驻托盘**：关闭主窗口只隐藏到托盘，采样与 API 不中断；托盘左键显示窗口，右键菜单可退出。
- **开机自启**：设置页一键开关，写入当前用户 `HKCU\...\Run`，登录后以 `--minimized` 静默启动到托盘；CLI 也提供 `termscope-cli autostart`。
- **单后端多窗口**：采样、终端与本地 API 始终在一个后端进程里；再次启动 exe、托盘「新建窗口」或侧栏「新建窗口」会打开共享同一后端的新窗口（像浏览器的多个窗口），可并排/多屏查看不同视图，不会出现端口或配置冲突。关闭主窗口隐藏到托盘，额外窗口正常关闭。
- **实时推送**：采样线程经 WebSocket 每秒推送完整快照，UI 无需轮询进程列表。
- **内嵌本地 API 后端**：桌面端内嵌与 `termscope-cli serve` 完全相同的 axum API，Web UI 与 Agent 共享同一批会话和同一份采样数据。

### 进程与系统监控（替代任务管理器的核心场景）
- 全量进程：PID / 父 PID / 名称 / 可执行路径 / 命令行 / CPU% / 工作集与虚拟内存 / 状态 / 启动时间 / 运行时长 / 磁盘 IO 累计与增量。
- CPU 口径与任务管理器一致（按逻辑核数归一化到 0–100% 整机占比）。
- **GPU 监控（厂商无关，DXGI + PDH）**：硬件适配器清单（型号、厂商、专用/共享显存总量）、整卡利用率（最忙引擎，与任务管理器口径一致）、引擎细分（3D / Copy / Video Decode / Video Encode / Video Processing / Legacy Overlay）、显存占用（适配器 + 每进程）。自动过滤 WARP 软件适配器和虚拟显示驱动产生的重复适配器；无 GPU / 无计数器环境（VM、远程桌面、旧系统）自动降级为空列表。
- **进程细节**：所属用户、线程数、句柄数、调度优先级（Idle … Realtime）、GPU 使用率与专用/共享显存，配合原有的命令行、可执行路径、运行时与磁盘 IO。
- 支持 **结束进程**、**结束进程树**（由深到浅，先子后父）、**裁剪工作集**（`EmptyWorkingSet`）。
- 安全护栏：19 个关键系统进程硬保护、`IsProcessCritical` 二次校验、PID+创建时间同句柄校验防 PID 复用误杀、禁止结束 PID 0/4 与自身。

### 外部终端实时发现与镜像（跨窗口双向同步）
- **发现**：`GET /api/terminals` 的 `external` 列表来自实时进程快照，自动识别 TermScope 之外任意位置打开的交互式 shell（Windows Terminal 标签页、传统控制台窗口、IDE 终端、Win+R 等）；过滤 `cmd /c`、`powershell -Command` 之类的非交互一次性调用，排除 TermScope 已托管/已接管的会话及其子进程，`OpenConsole.exe`/`conhost.exe` 这类宿主会解析为真正的终端应用。
- **接入与双向同步**：点击 UI 的「接入」或调用 `POST /api/terminals/attach {pid}`，后端启动隐藏的 `--console-bridge <pid>` 桥接进程（与主程序同一个 exe），通过 `AttachConsole` + `CONOUT$`/`CONIN$` 读取目标控制台的实时屏幕缓冲，并以 ANSI 帧镜像到 xterm.js；在 TermScope 里的输入会转换成 Win32 键盘事件写回该控制台——**在真实终端里打字 TermScope 实时看到，在 TermScope 里打字真实终端立即执行**。
- **安全边界**：关闭镜像只断开桥接，**绝不结束**外部终端或其中进程；桥接需同一用户/会话，管理员权限的外部终端会显示接入失败原因；ConPTY 与传统控制台都支持（屏幕镜像不包含外部窗口的滚动历史，全屏 TUI 以当前屏幕刷新呈现）。

### 多终端协同与编排（ConPTY）
- **协同工作区**：持久化在 `%APPDATA%\TermScope\workspaces.json`（临时文件 + 重命名原子替换），内置全栈开发、Rust 构建矩阵、系统应急诊断三组预设；支持 1–8 路会话的名称、Shell、工作目录、启动命令编辑与校验；启动后批量创建 ConPTY 会话并延迟投递命令。
- **1/2/4 独立分屏**：单屏、双屏或 2×2 四宫格，每个窗格独立下拉绑定不同会话；从总览或指令台启动工作区会自动按会话数量排入对应分屏。
- **命令片段与多会话广播**：内置常用运维片段并支持自定义本地保存；广播模式显式勾选目标会话（默认全部运行中会话），通过 `POST /api/terminals/broadcast` 批量发送，返回逐会话成功/失败列表。
- **资源洞察与持续阈值告警**：CPU/内存/GPU/显存历史曲线（`HistorySample` 含 `gpu_percent`、`gpu_mem_percent`），连续 N 次越限触发 + 60s 冷却；多窗口通过 localStorage 租约选举唯一告警评估者，避免重复事件。
- 原生 Windows 伪控制台（`portable-pty`），独立 reader / waiter 线程；会话由后端托管，切换视图或关闭窗口不中断 shell。
- 每会话 512 KiB 字节寻址环形输出缓冲，支持 `since` 游标增量读取与断线重放。
- 关闭运行中的会话时按进程树回收 shell 及子进程，并遵守同一套安全策略；已退出会话保留退出码与最终输出。
- **Headless 模式**（默认供 Agent/脚本用）：后端自动应答 ConPTY 启动时的 `ESC[6n` 光标查询，不必附着终端模拟器；UI 创建的会话由 xterm.js 应答，重放时不重复触发。
- 终端 WebSocket 双向协议：服务端推送 `info` / `output`（base64 原始字节）/ `synced` / `exit`；客户端发送 `input` 与 `resize`。

### CLI 与 Agent API
- `termscope-cli ps / sys / top / kill / trim / serve / autostart`。
- 本地 API 仅监听 `127.0.0.1:47921`，除 `/api/health` 外均需 Bearer Token；桌面端与 `serve` 暴露同一套 REST + WebSocket 接口。

## 架构

```
crates/
├─ termscope-core      平台无关：快照模型、进程树/排序、历史环形缓冲、安全策略（纯逻辑测试）
├─ termscope-sys       Windows 层：sysinfo 采样器；DXGI + PDH GPU 监控；薄 Win32 封装（关键进程/终止/裁剪/提权/线程句柄优先级）；开机自启注册表
├─ termscope-terminal  ConPTY 会话管理：会话注册表、输出环形缓冲、事件广播、进程树回收
├─ termscope-daemon    采样线程 + tokio watch 广播 + axum REST/WS API + CORS（桌面与 CLI 共用）
└─ termscope-cli       二进制 `termscope-cli`：ps / sys / top / kill / trim / serve / autostart
src-tauri/             桌面外壳：托盘、隐藏到托盘、单实例、开机自启、内嵌本地 API
web/                   前端：React + TypeScript + Vite + xterm.js（构建到 web/dist 后由 Tauri 嵌入）
scripts/               dev-env.sh（共享 MSVC 环境）、gen-icons.mjs（零依赖生成像素风图标）
```

数据流：

```
采样线程(Monitor) ──Snapshot──▶ watch 广播 ──▶ WS /api/stream ──▶ 总览/进程视图 + /api/snapshot
        │
        └─▶ HistoryRing ──▶ /api/history

TerminalManager ──ConPTY 输出──▶ 字节环形缓冲(512 KiB) ──▶ WS /api/terminals/{id}/stream ──▶ xterm.js
                                                                   ▲ input / resize (WS)
REST /api/terminals、/input、/output、DELETE ◀── Agent / 脚本        桌面设置页通过 invoke 调用 app_info / set_autostart
```

设计要点：
- **采样与运行时分离**：阻塞式 `sysinfo` 刷新在独立 OS 线程，异步运行时只负责网络与序列化；桌面端 API 另有独立 runtime 线程，慢客户端不会拖住 UI 或采样。
- **CPU 采样预热**：`Monitor::new()` 做两次间隔 250ms 的刷新，绕开 sysinfo Windows 后端首帧 CPU 为零的基线问题，首帧即有效。
- **`unsafe` 收敛**：所有 Win32 调用只存在于 `termscope-sys/src/win.rs`，每个 `unsafe` 块都有 `// SAFETY:` 说明，句柄由 RAII guard 关闭。

## 快速开始

前置：Windows 10 1809+ / Windows 11，Rust stable-msvc，Node.js 20，MSVC Build Tools + Windows SDK（桌面外壳需要 `rc.exe`、`INCLUDE` 与 `LIB`）。

```sh
# Git Bash（本机已复用现有 Rust 工具链与 MSVC/SDK 路径）
source scripts/dev-env.sh

# 1. 构建前端（Tauri 编译时嵌入 web/dist）
cd web && npm install && npm run build && cd ..

# 2. 构建桌面应用与 CLI
cargo build --release -p termscope-app -p termscope-cli

# 3. 运行
./target/release/TermScope.exe               # 显示主窗口
./target/release/TermScope.exe --minimized  # 启动后隐藏到托盘

# 可选：为 CLI 设置别名（Windows 上文件名不区分大小写，CLI 可执行文件命名为 termscope-cli.exe）
# alias termscope=termscope-cli
```

首次启动会在 `%APPDATA%\TermScope\config.json` 生成随机 API 令牌与端口配置（默认 `47921`）。

> CI 与发行说明：`.github/workflows/ci.yml` 在 `windows-latest` 上执行前端构建、`clippy -D warnings`、全部测试与桌面构建；`release.yml` 在打 `v*` 标签或手动触发时构建 Windows 发布包（`TermScope-windows-x64.exe` + `termscope-cli-windows-x64.exe` + SHA256 校验）并附加到 GitHub Release。版本变更见 [CHANGELOG.md](CHANGELOG.md)。

### CLI

```sh
termscope-cli sys                          # 系统总览
termscope-cli ps --limit 20                # 进程表（默认按 CPU 降序）
termscope-cli ps --sort mem --filter node  # 按内存排序 + 名称子串 / 精确 PID 过滤
termscope-cli top                          # 交互式实时刷新（Ctrl-C 退出）
termscope-cli kill 12345 --tree --yes      # 结束进程树（先子后父）
termscope-cli trim 12345                   # 裁剪工作集并显示释放量
termscope-cli kill 4                       # 被安全策略拒绝
termscope-cli serve --token mytoken        # 无桌面外壳时的本地 API（127.0.0.1:47921）
termscope-cli autostart status             # 查看开机自启注册表项
termscope-cli autostart enable             # 为当前 exe 写入 HKCU Run
termscope-cli autostart disable            # 移除
```

### 本地 API

基础地址 `http://127.0.0.1:47921`（桌面应用与 `termscope-cli serve` 相同）。鉴权：`Authorization: Bearer <token>`、`X-TermScope-Token: <token>`，WebSocket 可加 `?token=<token>`。

| 方法 | 路径 | 鉴权 | 说明 |
|---|---|---|---|
| GET | `/api/health` | 否 | 版本、自身 PID、是否提权、采样间隔、当前 seq |
| GET | `/api/snapshot` | 是 | 完整 `Snapshot`（系统 + 全部进程） |
| GET | `/api/processes?sort=cpu\|mem\|pid\|name&limit=N&filter=s` | 是 | 排序/过滤后的进程列表 |
| GET | `/api/history` | 是 | 历史采样数组（时间正序） |
| GET | `/api/stream` | 是 | WebSocket，每采样点推送完整 `Snapshot` |
| POST | `/api/processes/{pid}/kill` | 是 | Body `{"tree": bool}`；返回 killed / failed / skipped |
| POST | `/api/processes/{pid}/trim` | 是 | 裁剪工作集，返回前后字节与释放量 |
| GET | `/api/terminals` | 是 | 列出所有终端会话（含已退出）与当前可接入的外部终端 `external[]` |
| POST | `/api/terminals` | 是 | 创建会话：`{shell,args,cwd,title,cols,rows,headless}` 均可选 |
| GET | `/api/terminals/{id}` | 是 | 会话信息 |
| DELETE | `/api/terminals/{id}` | 是 | 关闭会话并回收其进程树（外部镜像会话仅断开桥接，不结束目标） |
| POST | `/api/terminals/attach` | 是 | Body `{"pid": N}`：接入外部终端并开始镜像同步，返回 `kind:"external"` 会话 |
| POST | `/api/terminals/broadcast` | 是 | Body `{ "ids": [...], "data": "...\r" }`：`ids` 为空数组表示全部运行中会话；返回 `{ delivered, failed }` |
| GET / POST | `/api/workspaces` | 是 | 列出全部工作区 / 新建工作区（`{name, description, color, sessions}`，1–8 路会话） |
| PUT / DELETE | `/api/workspaces/{id}` | 是 | 更新工作区 / 删除工作区（不影响已创建的终端会话） |
| POST | `/api/workspaces/{id}/launch` | 是 | 批量创建工作区 ConPTY 会话并投递启动命令，返回 `{ created, failed }` |
| POST | `/api/terminals/{id}/input` | 是 | `{ "data": "dir\r\n" }` 写入原始输入 |
| POST | `/api/terminals/{id}/resize` | 是 | `{ "cols": 100, "rows": 40 }` |
| GET | `/api/terminals/{id}/output?since=<offset>&max_bytes=N` | 是 | 增量读取输出：原始字节 base64 + lossy 文本 + `next_offset` |
| GET | `/api/terminals/{id}/stream` | 是 | 终端 WebSocket：`info` → 回放 `output` → `synced` → 实时 `output` → `exit`；可发 `input` / `resize` |

Agent 使用示例：

```sh
TOKEN=<config.json 中的 token>
# 创建一个 headless 会话并执行命令
curl -s -X POST -H "Authorization: Bearer $TOKEN" -H 'content-type: application/json' \
     -d '{"shell":"cmd.exe","title":"build"}' http://127.0.0.1:47921/api/terminals
curl -s -X POST -H "Authorization: Bearer $TOKEN" -H 'content-type: application/json' \
     -d '{"data":"echo hello-termscope\r\n"}' http://127.0.0.1:47921/api/terminals/<id>/input
curl -s -H "Authorization: Bearer $TOKEN" \
     'http://127.0.0.1:47921/api/terminals/<id>/output?since=0&max_bytes=65536'
```

## 安全模型

1. **只监听 `127.0.0.1`**；除 `/api/health` 外全部要求 token（常量时间比较）。
2. **硬保护名单**（19 个核心进程：System、smss、csrss、wininit、winlogon、services、lsass、dwm 等）。
3. **OS 级校验**：`IsProcessCritical` 标记的进程直接拒绝（终止会触发 bugcheck）。
4. **禁止自杀与伪进程**：PID 0 / 4 与 TermScope 自身 PID 一律拒绝。
5. **TOCTOU 防护**：策略全部通过后才开始终止；PID 与创建时间在同一句柄上校验后再 `TerminateProcess`。
6. **进程树回收**：终端关闭与进程树结束均按 BFS 逆序（最深层优先）逐级校验并终止。
7. **CORS**：桌面 WebView 与 Vite 开发服务器跨源调用本地 API；安全边界是 128 位随机令牌，保存在 `%APPDATA%\TermScope\config.json`。
8. **权限分层（规划中）**：当前以用户权限运行，特权操作（系统进程、提权进程）返回 `access_denied` 并提示需要管理员；后续由独立提权 helper 完成，主程序保持普通权限。

## 测试与验证

```sh
cargo test --workspace                                  # 55 项测试
cargo clippy --workspace --all-targets -- -D warnings   # 0 告警
```

覆盖内容：核心模型/策略/环形缓冲/外部终端候选过滤（16）；系统层真实进程枚举、忙进程 CPU 可见性、PID 身份校验终止、工作集裁剪、开机自启命令构造、GPU 计数器解析与实机采样、进程附加信息、控制台桥接按键映射与协议（22）；ConPTY 真实会话、输出缓冲、DSR 计数与外部屏幕帧 ANSI 渲染（11）；守护采样线程、工作区 CRUD/原子持久化/输入校验与鉴权/过滤逻辑（6）。

已实机验证：桌面应用启动并生成配置、内嵌 API 可访问、五个视图在真实数据下渲染（总览/资源洞察/进程/终端/设置）、终端会话在 UI 与 API 间共享、HTTP/WS 全流程、reg 表自启项、GPU 双卡实测；外部终端实测：自动发现新开的 `cmd /k` 外部窗口 → 接入后镜像出真实提示符与回显 → 从 TermScope 输入 `echo` 立即在外部控制台执行 → 从外部侧再注入 `echo` 时镜像实时刷新（双向同步）→ 断开后外部终端仍存活且桥接进程退出。

## 与同机另一个 Rust 工作区的配合

- 工具链：共用 `~/.cargo` 下的 `stable-x86_64-pc-windows-msvc` 与 rsproxy 镜像，不重复安装。
- 构建环境：`scripts/dev-env.sh` 在共享 Rust 环境基础上补充了 C++/资源编译所需 `INCLUDE` 与 Windows SDK `bin`（`rc.exe`），纯 ASCII，对两边都可用。
- 端口：默认 `47921`，避开同机 `sculta-server` 默认的 `8080`。
- 代码纪律：沿用 workspace lint 取向（`unwrap_used` / `todo` / `dbg_macro` / `undocumented_unsafe_blocks` / `multiple_unsafe_ops_per_block` 等），`clippy -D warnings` 通过。

## Roadmap

- **v0.2 已完成**：桌面外壳（Tauri 2、托盘、开机自启、单实例）、看板 UI、ConPTY 终端管理、终端 API、CI 工作流。
- **v0.3 已完成**：GPU 监控（DXGI + PDH，双卡/混合显卡、引擎细分、显存与每进程 GPU）、进程细节（用户/线程/句柄/优先级）、看板 GPU 卡片与进程 GPU 列、CLI GPU 输出。
- **v0.4 已完成**：外部终端实时发现（快照驱动）、控制台桥接器（`--console-bridge`）、双向镜像同步、外部终端 UI 列表与接入/断开、进程命令行补全。
- **v0.5 已完成**：暖铜/暖纸双主题与跨窗同步、资源洞察（GPU 历史、分位数、核心离散度）与持续阈值告警、协同工作区 CRUD 与一键编排、1/2/4 独立分屏、命令片段与多会话广播、Ctrl+K 全局指令台、进程树与 CSV 导出。
- **v0.6 规划**：Agent 命令完成等待（OSC 133）、提权 helper（管理员外部终端接入）、外部终端滚动历史与 24-bit 色彩属性镜像、每进程网络、ETW 精确进程生灭事件、安装包签名分发。


## 调研与参考

实现 GPU 与进程深度监控前调研的开源项目与文档：

- **[System Informer](https://github.com/winsiderss/systeminformer)**（原 Process Hacker）：`plugins/ExtendedTools/counters.c` 使用相同的 PDH 计数器（`\GPU Engine(*)\Utilization Percentage`、`\GPU Process Memory(*)\Dedicated/Shared Usage`、`\GPU Adapter Memory(*)\Dedicated/Shared Usage`）并解析 `pid_..._luid_0x..._0x..._phys_..._eng_..._engtype_...` 实例名；TermScope 借鉴了其计数器选择与容错思路。
- **[LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor)**：通过 NVAPI / ADL / Intel 接口与内核驱动读取温度、功耗、风扇；这类数据需要厂商 SDK 或驱动，TermScope 默认层保持厂商无关，后续可作为可选增强。
- **Microsoft Learn**：[Using the PDH Functions to Consume Counter Data](https://learn.microsoft.com/windows/win32/perfctrs/using-the-pdh-functions-to-consume-counter-data)、[IDXGIFactory1::EnumAdapters1](https://learn.microsoft.com/windows/win32/api/dxgi/nf-dxgi-idxgifactory1-enumadapters1)、[DXGI_ADAPTER_DESC1](https://learn.microsoft.com/windows/win32/api/dxgi/ns-dxgi-dxgi_adapter_desc1)。
- **[Steam 支持：了解游戏中的叠加界面性能监视器](https://help.steampowered.com/zh-cn/faqs/view/3462-CD4C-36BD-5767)**：说明任务管理器口径——整卡 GPU 利用率取最忙引擎，显存 = 专用 + 共享。
- **[NeoHtop](https://mygit.top/repository/881053158)** 等多平台监控器的 GPU 适配器选择 / 共享显存口径参考。
- **外部终端镜像**：[Microsoft Learn：AttachConsole](https://learn.microsoft.com/windows/console/attachconsole)、[ReadConsoleOutputCharacter](https://learn.microsoft.com/windows/console/readconsoleoutputcharacter)、[WriteConsoleInput](https://learn.microsoft.com/windows/console/writeconsoleinput)、[Pseudoconsoles](https://learn.microsoft.com/windows/console/pseudoconsoles)；Windows Terminal 与经典 conhost 都提供可附加的控制台对象，TermScope 借此实现了不依赖注入/驱动的屏幕镜像与按键注入。

## License

MIT
