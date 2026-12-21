# P-08 · MaaCore MCP daemon（设计稿）

**进行中** · 2026-12-20 · maa-tool 核心、maa-mcp 首版 daemon 与 MaaCore 原生薄封装已落地，PlayCover 真机只读与 StartUp 开始唤醒通过

## 实现状态

- 2026-12-21：`maa-mcp install / update --check / verify --deep` Mac 实机验收通过（v6.23.5 真实 manifest 下载 200,956,145 bytes、sha256 匹配、`verify --deep` ok）；`UreqClient` 改为 `ureq::Proxy::try_from_env()` 以支持代理环境。见 [installer-validation.md](installer-validation.md)。
- 2026-12-19：`crates/maa-tool` 首版核心落地——`Engine`（设备状态、每设备独占租约、job 生命周期、幂等提交、事件游标、取消与有界等待）、`Backend` 接缝、`FakeBackend` 与 12 个集成测试。
- 2026-12-20：核心契约加固——`EngineConfig` 增加 job 保留期、job 数上限、每 job 事件上限、任务数/参数大小上限与单 job 超时；`submit` 的 `idempotency_key` 必填；每设备操作串行化；新增 `JobStatus.elapsed_ms` 与 `DeviceState` 的 `Loading`/`Reconnecting`/`Restarting`；`ToolError` 可序列化为 `{code, message, details?}`。新增 7 个集成测试（共 19 个）。
- 2026-12-20：`crates/maa-mcp` 首版 daemon 落地——依赖 `maa-tool`，提供 MCP Streamable HTTP `POST /mcp`（`initialize` / `tools/list` / `tools/call`）、10 个 `maa_*` 工具、`Mcp-Session-Id` 会话与 `MCP-Protocol-Version` 校验、Bearer token（只读/变更 scope）、`Origin` 校验、JSONL 审计，以及 `--instance-lock` / `--audit-log` 入口；5 个 HTTP/协议集成测试。
- 2026-12-20：`maa-mcp` 增加 `maa_start_game(device_id)` 与 `launcher.rs`——`PlayCoverLauncher` 用 `open -a`（失败回退 `open -b`），`PlayCoverLaunchConfig` 存 bundle_id/address/超时，服务端 `playcover_launchers` profile 配置；先探 PlayTools TCP 返回 `already_running`，启动后轮询到可连返回 `started`，有活跃 job 时 `DEVICE_BUSY`；需变更 scope，走 per-device command lock；工具共 11 个，maa-mcp 测试共 8 个。
- 2026-12-20：`maa-tool` 的 MaaCore 原生薄封装落地（[ADR-014](../decisions/014-maa-core-ffi.md)）——`MaaCoreBackend` 用 libloading 运行时加载、手写 v6.23.4 C API 子集、`AsstCreateEx` 回调桥、按设备 `AsstHandle`、connect/run/cancel/screenshot，以及 `MaaCoreDeviceConfig::playcover` 预设；6 个 mock 动态库契约测试。尚未接真实 MaaCore / 设备。
- 2026-12-20：PlayCover 真机只读连通验证通过（MaaCore v6.23.4 真实库）——`MaaCoreBackend` 加载 `libMaaCore.dylib` + resource；`maa_start_game` 4.1s 启动游戏（127.0.0.1:1717 可连）；`maa_connect` → `ready`（PlayToolsController connect 成功，ResolutionInfo 1920×1080）；`maa_screenshot` 返回 1280×720 PNG（869,528 bytes）。补 `AsstAsyncScreencap` 后才取到新截图（此前只读 `AsstGetImage` 缓存 15,654 bytes）。未提交任何真实 job；回调转发未验证。
- 2026-12-20：PlayCover 真机「启动游戏+登录」验证通过——`maa_start_game` 后 `maa_submit_job` 单个 `StartUp`（client_type=Official）；23.4s 后 `succeeded`，elapsed_ms 26541，28 条回调事件（SubTaskStart 12 / SubTaskCompleted 12 / TaskChainStart + SubTaskExtraInfo + TaskChainCompleted + AllTasksCompleted 各 1）；截图从「罗德岛」标题页进入主界面（1280×720）。未提交 Fight/Copilot 等消耗资源的真实作业。
- 2026-12-20：`crates/maa-mcp/src/installer.rs` 资源安装/更新/校验落地——manifest（api.maa.plus 的 stable/beta/alpha）→按 OS/arch 选资产→多源下载 `.part`→size + 可选 SHA-256→安全解压（拒绝绝对路径/`..`）→`versions/<v>/{lib,resource}` 原子切换，`install.json` 记 version/channel/sha256/installed_at/source/previous；`maa-mcp install|update|verify|status` CLI（`--root`/`--channel`/`--version`/`--manifest-base`/`--deep`/`--no-resource`/`--check`）。7 个本地 fixture 测试；`maa_get_capabilities.resource_version` 从 `<resource>/version.json` 的 `last_updated` 读取。未跑真实下载。
- 2026-12-20：M2-02b 失败路径补测——mock 动态库新增 AsstLoadResource 失败、AsstConnect 失败、连接超时、AsstStart 失败，`maa-tool` maacore 测试 9 个（+3）。
- 2026-12-20：生命周期补齐——`EngineConfig.heartbeat_interval`/`heartbeat_failure_threshold` 启动心跳监控（`Backend::is_connected`，MaaCoreBackend 映射 `AsstConnected`），连续失败 → `DeviceState::Reconnecting`，活跃 job → `unknown`（connection_lost）；worker panic → `DeviceState::Restarting`；`maa-mcp` 启动时 `loading_state=loading` 并在后台加载 MaaCore，完成后 `set_engine` → `ready`（`maa_get_capabilities`/`maa_list_devices` 反映 loading）；+3 tests。
- 2026-12-20：P8-12 Hermes MCP 冒烟通过（隔离 HERMES_HOME）——`hermes mcp add maa-core --url http://127.0.0.1:18766/mcp` → Connected 44ms、11 tools discovered；`hermes -z` 实际调用 `maa_get_capabilities`（core_version v6.23.4、resource_version 2026-12-09 11:41:06.000、loading ready）、`maa_list_devices`（playcover idle）、`maa_get_device_status`；原 `~/.hermes` 配置未改。
- 2026-12-20：P8-4 / P8-8 补齐——`AsstLoadResource` 每进程每 (library,resource) 只调用一次（OnceLock 缓存）+ 多 job 复用同一 AsstCreateEx handle；新 MCP 会话可查旧 job 与事件。
- 2026-12-21：M2-03 已验收 → 放开默认门禁：`ServerConfig.allow_copilot` 默认改 `true`（`Options` 默认同），Copilot 族不再需要 `--allow-copilot`（兼容保留）；显式 `allow_copilot=false` 仍可恢复旧闸门；`Fight stone=0` 仍强制。
- 2026-12-20：M2-03 输入闸门——`ServerConfig.allow_copilot` 默认 `false`，`Copilot`/`SSSCopilot` 等含 `copilot` 的任务直接 `INVALID_PARAMS` 拒绝；`Fight` 的 `stone` 强制为整数 0（非 0 拒绝）。审计见 [m2-03-stone-audit.md](m2-03-stone-audit.md)。
- 2026-12-20：本地 `RUSTUP_TOOLCHAIN=stable cargo test --locked --workspace`（163 个测试）与 `cargo clippy --locked --workspace --all-targets -- -D warnings` 通过；未跑 CI。
- 已通过 `cargo test --locked --workspace`（125 个测试）与 `cargo clippy --locked --workspace --all-targets -- -D warnings`。
- 已实现：worker 崩溃自动重启（`EngineConfig.auto_restart_delay`，`maa-mcp` 启用真实库时默认 2s 自动重连，不重放已崩 job）。待 Mac 真机验收：M2-03 单元素 `copilot_list` 三星与理智不足样本、日常链整链复测、`installer` 真实下载与长跑稳定性。

## 目标

把 MaaCore 的有状态能力作为共享服务开放给多个 MCP 客户端，同时不破坏现有 `maa-harness` 离线路径。

- 单例常驻 daemon 独占 MaaCore 资源、`AsstHandle`、ADB 连接与设备。
- MCP 使用 Streamable HTTP；状态归 daemon，不归 MCP 会话。
- 长任务异步化：提交立即返回 `job_id`；有界等待、查询、事件分页、取消。
- 复用：底层库 `maa-tool` 提供 MaaCore 状态管理与调用封装；`maa-mcp` 只是 MCP 适配；`maa-harness` 保持现状。

## 非目标

- 不提供任意坐标点击、滑动、按键或通用图像识别原语。MaaCore 公开 C API 没有这些；需要时另用 MaaFramework（本规格不覆盖）。
- 不替代 harness 的策略、护栏和证据核验；daemon 不修改日常配置，不把 `succeeded` 当作三星证据。
- 不解决 M2-03 的禁碎石；不提供真实设备验收。
- 不做 harness 的离线 MCP server（M3 另议）。
- 不依赖外部 maa-cli 进程；MaaCore 的定位、安装与资源版本管理作为仓库内部功能（类似 maa-cli）。

## 背景：MaaCore、MaaFramework 与 MaaMCP

- **MaaCore**：《明日方舟》专用任务引擎。C API（[`AsstCaller.h`](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/include/AsstCaller.h)）提供 `AsstCreateEx`（注册原始消息回调）、`AsstConnect`、`AsstAppendTask`（返回任务 ID）、`AsstStart`/`AsstStop`、`AsstGetImage`（当前截图）、`AsstGetVersion` 等；任务类型包括 `StartUp`、`CloseDown`、`Fight`、`Recruit`、`Infrast`、`Mall`、`Award`、`Roguelike`、`Copilot`、`SSSCopilot`、`Depot`、`OperBox`、`Reclamation` 等。公开 C API 没有通用点击/滑动/按键/识别函数；资源任务里的 `ClickSelf`、`ClickRect` 是内部动作。
- **MaaFramework**：同一社区（MaaXYZ）基于 MAA 开发经验完全重写的通用图像识别自动化框架（Controller / Resource / Tasker / Context / Agent），与 MaaCore 代码独立、互不依赖，不含方舟任务。
- **MaaMCP**：基于 MaaFramework 的 MCP 服务器，暴露 Android / Windows 通用设备自动化原语；不是 MaaCore 任务层的 MCP。
- 因此 MaaCore 的 MCP 化需要自己写适配层（本规格）；通用原语若需要，另行组合 MaaFramework。

## 工作区与模块边界

仓库使用 Cargo workspace（类比 C# 的 solution）。根 package 仍是 `maa-harness`：

```text
maa-harness/                         ← 仓库根 = workspace 根
├─ Cargo.toml                        ← [package] maa-harness + [workspace]
├─ src/ tests/ examples/ docs/       ← 现有 harness，不动
└─ crates/
   ├─ maa-tool/                      ← 纯库：MaaCore 状态 + 调用封装
   │   └─ src/lib.rs
   └─ maa-mcp/                       ← 库 + bin：MCP Streamable HTTP daemon
       └─ src/{main.rs, lib.rs}
```

依赖方向（单向、无环）：

```text
maa-mcp ──► maa-tool ──► MaaCore C API（运行时 dlopen）
maa-harness  ──► maa-tool          （仅当 harness 以后内嵌真实执行时）
maa-mcp ◄── MCP ── maa-harness（仅当 harness 作为 daemon 客户端时）
```

| 模块 | 内容 |
| --- | --- |
| `maa-tool` | MaaCore 动态库加载、资源加载与版本、`AsstHandle` 实例、ADB 连接、心跳与重连、设备状态机、独占租约、任务队列、job 状态、原始回调事件、`AsstGetImage` 截图 |
| `maa-mcp` | MCP Streamable HTTP、工具/资源适配、鉴权与 scope、审计、幂等键映射、daemon 入口与配置 |
| `maa-harness` | 现有离线沙箱、`Policy`/`Session`、`Activity`/`Store`、护栏、规划与评测、证据核验；暂不改 |

`maa-tool` 对外概念（示意）：`Engine`（拥有资源与设备）、`DeviceStatus`、`JobId`、`JobStatus`、`EventPage`，方法 `submit` / `job` / `events` / `cancel` / `screenshot` / `subscribe`。内部用一个专用线程或 actor 持有 `AsstHandle`（比裸 `Mutex` 更适合状态机、取消与回调转发）；对外同步 API 即可，daemon 需要异步时再包一层。`maa-tool` 不包含 MCP/HTTP，也不包含 harness 的策略与禁碎石规则。

## 运行形态

- **单例常驻 daemon**：`maa-mcp` 二进制（具体命令名实现时定）；同机只允许一个实例（单实例锁）。
- **传输**：MCP Streamable HTTP，端点 `POST /mcp`；`initialize` 响应带 `Mcp-Session-Id`，后续请求带 `MCP-Protocol-Version`；可选 `GET /mcp` 用于 SSE 服务端消息、`DELETE /mcp` 结束会话。校验 `Origin`，默认只监听 `127.0.0.1`；非本机访问需要 TLS 与鉴权（首版不做）。
- **可选 stdio 桥**：给只支持 stdio 的 MCP 客户端使用，`stdio → HTTP` 转发；桥不持有任何状态、不加载 MaaCore。
- **启动**：HTTP 先起，`initialize` 秒回；MaaCore 资源在后台加载（状态 `loading`），`maa_get_capabilities` / `maa_list_devices` 反映加载进度。避免客户端连接超时。
- **配置**（服务端持有，客户端不可传）：监听地址/端口、token、MaaCore 资源目录/版本、设备 profile（ADB 路径、地址、连接配置、client type 等）、超时与保留期。客户端只引用 `device_id`，不能传任意路径或命令。
- **日志**：写 stderr/文件；不能污染 stdout（stdio 桥同理）。**优雅退出**；部署可用用户级服务（systemd user / launchd / Windows 服务或登录启动），具体实现阶段确定。

## MaaCore 安装、更新与校验

参考 maa-cli v0.7.8 的 `maa install` / `maa update` 做法，由 `maa-mcp` 自己管理：

- **来源**：从服务端配置的官方版本清单选择版本（默认 Stable 通道，可切 Beta/Alpha，可锁定 `--version`），按 OS/arch 对应官方资产（如 macOS `MAA-v<version>-macos-runtime-universal.zip`、Windows `MAA-v<version>-win-x64.zip`）。清单与镜像地址只在服务端配置，客户端不能传 URL/路径。
- **下载**：流式写入缓存 `.part`，先官方 URL、失败按清单镜像回退，校验 Content-Length；超时/中断/HTTP 错误不改动已安装版本。
- **校验**：比对清单的 `size` 与 SHA-256（清单有摘要时）；解压拒绝绝对路径、`..` 和多余顶层条目；解压后要求 `libMaaCore.*` 与 `resource/` 存在。`maa-mcp verify --deep` 再通过 `AsstGetVersion()` 检查动态库版本等于清单版本。
- **原子安装与回滚**：解压到 `versions/<version>/{lib,resource}`，写 `install.json`（version、channel、sha256、installed_at、source），原子切换 `current` 指针；保留上一版本以便回滚，失败时旧版本不动。
- **命令草案**：`maa-mcp install [--version X] [--channel stable] [--no-resource]`、`maa-mcp update [--check]`、`maa-mcp verify [--deep]`、`maa-mcp status`。更新只允许在没有活跃 job 时进行；`AsstLoadResource` 每进程/版本只做一次，换版本要重启 daemon。
- **资源源**：先用 MaaCore 官方发布包内的资源；可选实现 git 资源源（固定 commit，校验 HEAD）和本地自定义资源目录。
- **兼容性闸门**：资源仓 schema 变更可能与已装 MaaCore 不兼容；更新前核对 `resource` 与 `core` 版本及 `infrast.json` schema，`auto_update` 默认关闭，更新后先 dry-run，失败回滚。
- **测试**：本地 fixture 清单 + 临时目录 + 本地 HTTP 服务，覆盖大小/哈希不符、路径穿越、中断和回滚，CI 不下载外网。

## 设备 profile 与 PlayCover（macOS）

设备 profile 由服务端配置，客户端只传 `device_id`。PlayCover 是一等预设（对齐 maa-cli v0.7.8 的 `PlayCover` / `PlayTools` 预设）：

- `connection.preset = "PlayCover"`：不需要 `adb_path`（留空），`address` 为 PlayTools 地址（默认 `127.0.0.1:1717`，以 PlayCover 标题栏显示为准且必须可配置），`config` 用 macOS 默认的 `CompatMac`。
- 选中该预设时自动派生出 `instance_options.touch_mode = MacPlayTools` 和 `resource.platform_diff_resource = iOS`（加载 iOS 平台差异资源），无需用户手填。
- 启动游戏是 **maa-mcp 的设备能力**，不在 MaaCore（`PlayToolsController::start_game` 是 no-op）：提供 `maa_start_game(device_id)` 工具，按服务端 profile 的 launcher=playcover / bundle_id / address 执行——先探 PlayTools TCP（已监听返回 `already_running`），否则用 `open -a ~/Library/Containers/io.playcover.PlayCover/Applications/<bundle_id>.app` 打开，失败退回 `open -b <bundle_id>`，每 500ms 轮询 `address` 直到 TCP 可连或超时（`START_FAILED`）。客户端不能传路径或 bundle id。
- `maa_start_game` 需要变更 scope，与 per-device command lock 串行，有活跃 job 时拒绝；`maa_connect` 在 PlayCover profile 下可像 maa-cli 的 `start_app` 一样先调用同一实现（`start_if_needed`）。普通 ADB 控制器的 `StartUp` 任务在 `start_game_enabled=true` 时仍由 MaaCore 自己经 ADB 启动客户端。
- PlayCover 不经过 ADB；`maa_list_devices` 列出的是 profile 的 `device_id`。

## 设备状态机与独占

```text
Loading → Idle → Connecting → Ready ⇄ Running
                                │        ├─ cancel → Stopping → Ready
                                │        ├─ 心跳失败/断线 → Reconnecting（活跃 job → unknown）
                                │        └─ worker 崩溃 → Restarting（活跃 job → unknown）
                                └─ Error / Disconnected
```

- 每设备一个 actor（拥有 `AsstHandle` + 命令队列），所有操作串行；回调从 MaaCore 原生线程来，经 channel 进入设备 actor/事件总线，不在回调线程做阻塞操作。
- **独占租约**：一个设备同一时刻只有一个活跃 job；重复 `submit` → `DEVICE_BUSY`（返回当前 `job_id`）；默认不排队，若将来支持队列须显式配置并返回位置。`screenshot` 等也走同一租约或仅在 `Idle` 允许。
- **心跳与重连**：周期性检查连接（`AsstConnected` / ADB 状态），失败计数后标记断开；重连后只接受新 job，不恢复、不重放旧 job。
- **Worker**：每个资源版本一个常驻 worker；`AsstLoadResource` 每进程/版本只做一次；worker 崩溃由 daemon 重启并重新加载资源；已收 job 记录保留。
- **跨进程**：daemon 单实例锁 + 按设备的协作文件锁；文档提醒不要同时用 MAA GUI 或其他工具操作同一模拟器（别的程序不会遵守我们的锁）。

## 任务与 job 模型

一次 `submit_job` 对应一个 job，包含一个或多个按顺序执行的 MaaCore 任务。job 字段：

| 字段 | 说明 |
| --- | --- |
| `job_id` | 不透明唯一 ID |
| `device_id` | 设备 |
| `state` | `queued` / `running` / `succeeded` / `failed` / `cancelled` / `unknown` |
| `tasks[]` | 每个 task 的类型与状态（由 `TaskChainStart/Completed/Error/Stopped` 等映射） |
| `created_at` / `started_at` / `ended_at` / `updated_at` | 时间戳 |
| `elapsed_ms` | 从开始计时 |
| `last_event_at` | 最近事件时间，用于判断是否还在活动 |
| `events_cursor` | 当前事件游标；用 `get_job_events` 分页拉取 |
| `result_summary` | 终态摘要（**不是证据**） |
| `error` | 结构化错误 `{code, message}` |

状态机：`queued → running → succeeded / failed / cancelled / unknown`。

- **幂等**：`submit_job` 必带 `idempotency_key`；同 key + 同 payload 返回同一 job；同 key 不同 payload 报错；保留期 ≥ job 保留期。
- **等待**：`wait_job(job_id, timeout_ms)` 有界阻塞，建议默认 10–30 秒、服务端设上限；终态或超时返回（超时返回 `running` + `timed_out: true`）。`get_job` / `wait_job` 幂等可重试。若客户端带 `progressToken`，可在等待期间发 `notifications/progress`；非必须。
- **预计时间**：不返回承诺的 ETA；可选 `eta_hint_seconds` 仅作提示。以 `elapsed_ms`、`last_event_at`、`progress` 为准，避免 agent 把估计当事实。
- **取消**：MCP `notifications/cancelled` 只取消这次请求，不等于取消 job；必须显式 `cancel_job`。取消与完成竞态时返回最终状态。
- **事件**：`get_job_events(job_id, cursor, limit)` 按游标分页返回原始回调；默认摘要，原始事件按需取；单页与缓冲区有上限。
- **断线/崩溃/超时**：job → `unknown`，保留已收事件；不自动重试、不自动恢复，由客户端对账。
- **归属**：job 归 daemon，不归 MCP 会话；客户端重连或换会话后仍可查询（鉴权范围内）。
- **保留期**：job 记录与事件保留 TTL（可配置，默认值实现时定）；过期返回 `JOB_NOT_FOUND`。
- **结果语义**：`succeeded` 只表示任务链正常结束，不是三星证据，也不授权修改日常配置。

## MCP 工具（草案）

| 工具 | 输入 | 返回 | 错误 |
| --- | --- | --- | --- |
| `maa_get_capabilities` | — | daemon 版本、MaaCore 版本、资源版本、可用任务类型、加载状态 | — |
| `maa_list_devices` | — | `device_id`、状态、租约/job、`last_heartbeat` | — |
| `maa_get_device_status` | `device_id` | 状态、租约、心跳、当前 job | `NOT_FOUND` |
| `maa_connect` | `device_id` | 连接状态 | `NOT_FOUND`、连接失败 |
| `maa_start_game` | `device_id` | 启动状态（`started` / `already_running` / `starting`） | `NOT_FOUND`、`START_FAILED` |
| `maa_submit_job` | `device_id`、`tasks[]`、`idempotency_key` | `job_id`、`state`、`created_at` | `DEVICE_BUSY`、`INVALID_PARAMS`、`NOT_CONNECTED` |
| `maa_get_job` | `job_id` | `JobStatus` | `JOB_NOT_FOUND` |
| `maa_wait_job` | `job_id`、`timeout_ms` | 终态或 `running` + `timed_out` | `JOB_NOT_FOUND` |
| `maa_get_job_events` | `job_id`、`cursor`、`limit` | `events[]`、`next_cursor` | `JOB_NOT_FOUND`、`INVALID_CURSOR` |
| `maa_cancel_job` | `job_id` | 最终/取消中状态 | `JOB_NOT_FOUND` |
| `maa_screenshot` | `device_id` | 图像（MCP image content）或资源链接 | `NOT_CONNECTED`、`DEVICE_BUSY` |

资源（可选）：`maa://devices`、`maa://jobs/{job_id}`、`maa://jobs/{job_id}/events`；支持 `resources/subscribe` 的客户端可收 `notifications/resources/updated`，否则轮询。

错误统一为 `{code, message, details?}`；工具级失败用 MCP 工具结果的 `isError`，协议/参数错误用 JSON-RPC error。`DEVICE_BUSY` 返回当前 `job_id`。

## 安全

- 默认只绑 `127.0.0.1`；校验 `Origin`/`Host`（防 DNS rebinding）；Bearer token；非本机需 TLS 与鉴权，不在首版范围。
- token 分 scope：只读（状态、事件、截图）与变更（`submit` / `cancel` / `connect`）；审计 JSONL（客户端标识、参数摘要、job、结果、时间）；脱敏 ADB 路径/token。
- 客户端只能引用服务端配置的 device profile；不能传任意命令/路径/资源目录。
- 任务参数按固定 MaaCore 版本的 schema 校验（未知字段拒绝）；限制 tasks 数、参数大小、事件/响应大小、最长 job 时长。
- **禁碎石**：`Fight` 的 `stone` 固定为 0；`Copilot` 没有显式禁碎石开关（M2-03 受阻），不得宣称安全，M2-03 解除前 Copilot 入口默认关闭。
- 任意坐标点击等原语不在本服务范围（MaaCore 公开 C API 没有）；若另接 MaaFramework 需单独的租约与权限设计。
- 单设备单写者由 daemon 租约保证；跨进程靠单实例锁/文件锁；提醒不要与 MAA GUI 同时操作同一设备。

## 与现有 maa-harness 的关系

- 本次不修改 harness 代码与行为；`maa-mcp`、`maa-tool` 都是新增 crate；现有 CI 的 `cargo test --locked --workspace` 自动覆盖新包。
- `Policy` 仍是决策接缝（`Offline` / `ChatClient` / 未来远程 agent）；`Sandbox::execute` 只是离线模拟执行，不是 MaaCore 的执行接缝。
- 未来接入真实执行时需要（延迟做，不阻塞 daemon）：
  - 执行接缝：把 `Session` 里的具体 `Sandbox` 抽象为后端接口；`Sandbox` 与 `MaaCoreBackend` 两个实现；`Session::advance` 拆出 `step(call)`。
  - 异步适配：`maa-tool` job/事件 → harness 的 `Event`/`result_summary`；用 `copilot::verify` 独立核验原始事件后再更新 `Activity`。
  - 可选：把纯函数证据判据、`clock`、`store` 通用件抽到共享 crate；不要把 `matching`/`reserves`/`timeline`/`tui` 等 harness 领域代码放进 `maa-tool`。
- **运行期只有一个设备所有者**：daemon 常驻时，harness 应通过 MCP/本地 IPC 当客户端；harness 内嵌 `maa-tool` 时 daemon 不运行。两者同时链接 `maa-tool` 不共享运行时状态。

## 测试与验收草案

- **P8-1** 无本机 Rust 工具链：所有编译/格式/Clippy/测试在 GitHub CI；`cargo test --locked --workspace` 覆盖新 crate；MaaCore 运行时 dlopen，CI 无需原生库。
- **P8-2** fake backend 契约测试：`initialize` / `tools/list` / `tools/call` 通过 JSON-RPC/HTTP 往返，脚本化 MCP 客户端可用。
- **P8-3** 资源加载中 `initialize` 也能快速返回；capabilities/状态显示 `loading`；加载完成后变为 ready。
- **P8-4** 资源每进程/版本只加载一次；多 job 复用同一 `AsstHandle`；不重复 `AsstLoadResource`。
- **P8-5** 每设备一个活跃 job；并发 submit 第二个返回 `DEVICE_BUSY`（带当前 `job_id`）；终态后释放租约。
- **P8-6** submit 立即返回；长任务不占用 HTTP 请求；`wait_job` 在 timeout 内返回 running，循环后能拿到终态；cancel 生效。
- **P8-7** 幂等键：重复 submit 返回同一 job；同 key 不同 payload 报错。
- **P8-8** 事件游标分页有序、可续传；换 MCP 会话后仍可查询 job。
- **P8-9** 断线/超时/worker 崩溃：job=`unknown`，保留事件，不自动重试；重连后仅接受新 job。
- **P8-10** 鉴权/Origin/本机绑定；无 token 拒绝；审计日志包含必要字段且不含敏感信息。
- **P8-11** 现有 harness 的 113 个测试与 CLI 行为不变（回归基线）。
- **P8-12** 真实设备（手工，macOS 上 Hermes 冒烟）：`hermes mcp add maa-core --url http://127.0.0.1:<port>/mcp` → 工具发现 → 调用 capabilities/status（有设备时再加只读任务）。Hermes 是 LLM 客户端，只作冒烟，不作确定性验收。
- **P8-13** 三星/完成证据由客户端从原始事件独立核验；daemon 的 `succeeded` 不授权日常切换。

## P8 验收对照（2026-12-20）

| 编号 | 状态 | 现有证据 / 缺口 |
| --- | --- | --- |
| P8-1 | 本地已过 | `cargo test --locked --workspace` 160、clippy、fmt；未跑 GitHub CI |
| P8-2 | 已过 | `crates/maa-mcp/tests/mcp.rs` HTTP/JSON-RPC 往返 |
| P8-3 | 已过（unit） | `loading_state_is_visible...`；main 后台 load→set_engine |
| P8-4 | 已过 | `load_resource_is_once_per_process_and_handle_is_reused_for_multiple_jobs`：同 library+resource 只调 1 次 AsstLoadResource、两 job 复用 1 个 AsstCreateEx handle |
| P8-5 | 已过 | engine `only_one_active_job_per_device` 等 |
| P8-6 | 已过 | engine `wait_times_out...`、`cancel_job...`；真实 StartUp 23.4s wait |
| P8-7 | 已过 | `idempotency_key_deduplicates...` |
| P8-8 | 已过 | `events_are_paginated_by_cursor`；`job_queries_survive_a_new_mcp_session` 跨会话可查 |
| P8-9 | 已过（mock） | `heartbeat_failure_...` ×2、`backend_panic_...`（Restarting） |
| P8-10 | 已过 | `auth_tokens_scopes...`、`loading_state_and_audit_log...` |
| P8-11 | 已过 | workspace 160 包含原 113 harness tests |
| P8-12 | 已过（手工冒烟） | Hermes：11 tool discovery + capabilities/list_devices/device_status |
| P8-13 | 已通过（Mac 实机） | `copilot::verify_job_events` 已实现并补充 `tests/copilot.rs` 测试（兼容单个尾部 `AllTasksCompleted`，拒绝无三星证据的 `succeeded` job）；2026-12-21 真实 `copilot_list` 92 events → `candidate_3star`，并已跳过真实回调的 `NotUsePrts` SubTaskError 与 `taskid:0` 噪声（`is_ignorable_noise`，见 [m2-03-validation.md](m2-03-validation.md)） |

## 未决事项

- MaaCore 版本与资源钉法（仓库调研为 v6.23.4）：由 `maa-mcp` 内建安装/更新/校验（见「MaaCore 安装、更新与校验」）；默认通道与版本待定。
- 设备/模拟器来源与真实设备验收：本机使用 maa-cli 的 PlayCover 预设（见「设备 profile 与 PlayCover」）；只有 Copilot 任务受 M2-03 门禁阻塞，普通日常链路（StartUp/Recruit/Infrast/Mall/Award）可独立验证，见 [daily-flow-validation.md](daily-flow-validation.md)。
- `maa-tool` 的 FFI 方案：已选**自写薄封装**（[ADR-014](../decisions/014-maa-core-ffi.md)），不复用 maa-cli 的 Rust 绑定（AGPL-3.0-only）。
- token 分发、默认端口、job/事件保留期、`wait_job` 默认/上限、最长 job 时长等默认值。
- harness 接入真实执行的方式（MCP 客户端 vs 内嵌 `maa-tool`）与时间。
- 是否/何时需要 MaaFramework 的通用原语（点击/滑动/通用识别）以及独立权限模型。
- stdio 桥是否保留（首版可后置）。

## 参考

- [MaaCore 接口调研](../maa-backend.md)
- [ADR-001 独立 Harness](../decisions/001-independent-harness.md) · [ADR-003 证据核验](../decisions/003-maacore-evidence.md) · [ADR-005 进程与配置边界](../decisions/005-offline-boundaries.md) · [ADR-013 MCP daemon](../decisions/013-maa-mcp-daemon.md) · [ADR-014 MaaCore FFI](../decisions/014-maa-core-ffi.md)
- [MaaFramework](https://github.com/MaaXYZ/MaaFramework/) · [MaaMCP](https://github.com/MAA-AI/MaaMCP)
