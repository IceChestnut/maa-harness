# ADR-013 · 用常驻 HTTP MCP daemon 共享 MaaCore

**已采纳** · 2026-12-19 · 实现进行中（`crates/maa-tool` 核心与 `crates/maa-mcp` 首版 daemon 已落地）

## 背景

MaaCore 是有状态的长时执行引擎：`AsstLoadResource` 加载模板、OCR 与模型开销大；ADB 连接与 `AsstHandle` 需要常驻；模拟器/手机屏幕在同一时刻只能有一个操作者。仓库现有的 [MaaCore 接口调研](../maa-backend.md) 与 [ADR-003](003-maacore-evidence.md) 只覆盖单进程、按次核验的 Worker。若把 MaaCore 的能力开放给多个 MCP 客户端（harness、Hermes 等），每个客户端各起一个 stdio server 会重复加载资源、各自连接同一设备并互相抢画面。

## 决策

1. 新增底层库 `maa-tool`，封装 MaaCore 的动态库加载、资源、实例与连接、设备状态机与独占租约、任务与原始回调事件。它不依赖 MCP，也不包含 harness 的策略。
2. 新增 `maa-mcp`（库 + 二进制），基于 `maa-tool` 提供单例常驻 daemon：MCP Streamable HTTP 端点、工具与资源适配、鉴权与审计。MCP 只是适配层，状态归 daemon，不归 MCP 会话。
3. 长任务使用异步 job：`submit_job` 立即返回 `job_id`；客户端用 `wait_job`（有界等待）、`get_job`、`get_job_events`、`cancel_job` 获取进展与结果。提交带幂等键；不承诺预计完成时间。
4. 每个设备一个 actor/状态机与独占租约；同一设备同一时刻只运行一个 job。断线、超时或 worker 崩溃后结果只能是 `unknown`，不自动重试。
5. `maa-mcp → maa-tool`；`maa-harness` 暂不改，未来接入真实执行时再以 `maa-tool` 为后端或作为 daemon 的 MCP 客户端。两者同一时刻只能有一个持有设备。

## 备选与代价

- **每个客户端一个 stdio server**：实现最简单，但资源重复加载、连接与句柄不能复用、多客户端抢设备；只适合单客户端的轻量离线工具。
- **直接复用 MaaFramework 的 MaaMCP**：它封装 MaaFramework 的通用设备自动化原语，不包含 MaaCore 的方舟任务（`Fight`、`Copilot`、`Infrast` 等）与任务回调，不能替代 MaaCore 适配器。
- **把 MaaCore 作为进程内库直接进 harness**：省一次 IPC，但一个进程只能服务一个使用者，无法被其他客户端共享，原生崩溃也会连带进程。

## 影响

- 需要新增 workspace 成员与异步/HTTP/MCP 依赖；现有 `maa-harness` 的离线路径与测试不受影响。
- MaaCore 在运行时动态加载，CI 不需要安装原生库；测试使用 fake backend。
- 禁碎石（M2-03）与真实设备验收仍未解决，daemon 不会自动解决这些限制。
- 完整契约、工具表、状态机与验收见 [P-08 规格](../specs/maa-mcp.md)。
