# `game-harness` Server（B/S 架构）最小设计草稿

**状态：草案** · 2026-12-22 · 作为 `maa-harness` 向多游戏 `game-harness` 演进的架构蓝图。

## 1. 定位与边界

系统采用清晰的双 daemon 分层，各自保持单一职责、独立部署与升级：

| 层 | 职责 | 不负责 |
| --- | --- | --- |
| **`*-mcp` daemon**（如 `maa-mcp`） | 传感器与执行器：启动/聚焦游戏、连接设备、执行任务、返回原始回调与缓存画面、碎石锁 | 账号记忆、干员/仓库长期状态、活动规则、选关规划 |
| **`game-harness` server**（由 `maa-harness` 演进） | 认知与调度面：账号状态持久化、回调解析与对账、玩法规则、备料/作业匹配、唤醒计算、通知去重、调用 `*-mcp` 执行 | 原生 C++ 动态库加载、设备截图/点击协议 |

前端（Web UI、Ratatui TUI、CLI、Hermes）全部作为 `game-harness` server 的客户端共享同一份状态与 SSE 事件流。

## 2. 技术栈原则

沿用 `maa-mcp` 已验证的轻量方案，避免过早引入重型框架：

- **单二进制**：新增子命令 `maa-harness serve [--listen ADDR] [--data-dir DIR] [--mcp-url URL] [--allow-cidr CIDR] [--token TOKEN]`。
- **HTTP 与推送**：标准库 `TcpListener` + 内嵌单页 HTML（Web UI）+ SSE `GET /events`（`Mutex` + `Condvar` + 环形缓冲，支持 `Last-Event-ID` 补发）。
- **持久化**：复用现有 `store.rs` 的目录独占文件锁与临时文件原子替换（JSON 落盘，单写入者）。
- **零原生依赖**：不引入 `libloading` / `MaaCore`；仅通过 HTTP/MCP（`src/mcp_client.rs`）与 `*-mcp` 通信。

## 3. 账号与玩法状态模型（按 `(game, account_id)` 隔离）

以 `arknights` 为首个游戏插件，核心持久化结构：

- **`depot`**：权威仓库快照（来自 `callbacks::parse_depot_events` 的 `done: true`），附 `synced_at_ms` 与未对账增量 `pending_drops`（来自 `StageDrops`）。
- **`operbox`**：权威干员快照（来自 `callbacks::parse_operbox_events` 的 `done: true`），保留重名干员去重前的原始 ID，供 `matching` / `reserves` 与 1★ 潜能判断复用。
- **`events`**：当前与历史活动状态（`event_kind`、`prior_cleared_3star`、`rerun_mission_cleared`、`shop_reminded_windows`、`story_collection_unlocked`）。
- **`annihilation_maps`**：新剿灭图状态与首通奖励提醒/已领标记。
- **`notifications`**：待人工处理与已发通知队列，按 `dedupe_key` 去重（TR/剧情关、商店提醒、故事集解锁、剿灭首通领奖、干员养成材料达标）。
- **`wake_state`**：最近一次观测的理智、基建截止时刻与建议下次唤醒时间（`timeline::wake`）。
- **`runs`**：最近 N 次调度执行记录（`job_id`、结果、静默死循环拦截、Copilot 核验报告、`StageDrops` 汇总）。

## 4. 最小 API 契约

### 读接口（`GET`）

| 路径 | 用途 |
| --- | --- |
| `/healthz` | 免鉴权存活检查 |
| `/events` | SSE 实时状态流（`run.updated` / `account.synced` / `plan.updated` / `notification.created` / `mcp.state`） |
| `/api/overview` | 服务状态、关联 `*-mcp` 健康度、下次唤醒建议、待处理提醒数 |
| `/api/accounts` | 列出已配置账号与最近对账时间 |
| `/api/accounts/{id}/depot` | 仓库快照 + 待对账 `StageDrops` 增量 |
| `/api/accounts/{id}/operbox` | 干员快照摘要与 1★ 潜能状态 |
| `/api/accounts/{id}/plans/farm` | 当前 `reserves` 备料与选关建议 |
| `/api/accounts/{id}/plans/copilots` | 当前 `matching` 作业匹配与单人养成收益 |
| `/api/accounts/{id}/plans/events` | 当前 `rules` 活动/复刻/故事集/剿灭计划 |
| `/api/accounts/{id}/notifications` | 待人工处理 / 历史通知列表 |
| `/api/runs` | 最近调度任务与核验摘要 |

### 写接口（`POST` / `PATCH`）

| 路径 | 用途 |
| --- | --- |
| `/api/accounts/{id}/sync/depot` | 触发 `*-mcp` 执行只读 `Depot` 任务并覆盖校准库存 |
| `/api/accounts/{id}/sync/operbox` | 触发 `*-mcp` 执行只读 `OperBox` 任务并更新 Box |
| `/api/accounts/{id}/runs/daily` | 触发带 `stall::detect_stall` 守卫的日常链 |
| `/api/accounts/{id}/runs/copilot` | 触发带 `stone: 0` 与 `verify_job_events` 核验的推图/换作业 |
| `/api/accounts/{id}/notifications/{key}/ack` | 用户确认已人工处理（如已领剿灭奖励/已通关 TR/已养成） |
| `/api/accounts/{id}/events/{event_id}` | 更新手动标记或活动元数据 |

## 5. 前端与迁移路径

1. **Phase 1 · 最小 Server**：落地 `maa-harness serve`（先支持单账号 `arknights`）、状态持久化、`GET /events` 与上述核心读/写 API。
2. **Phase 2 · 内嵌 Web UI + Hermes 切换**：提供一个像 `maa-mcp` 一样清爽的内嵌控制台（总览、材料缺口、作业匹配、待人工处理清单、一键同步/执行），并将 Hermes 定时任务改为只调 `/api/accounts/{id}/runs/daily` 并读取返回报告。
3. **Phase 3 · TUI 客户端化与多游戏扩展**：将现有 Ratatui TUI 逐步接入 Server HTTP/SSE（保留内置离线演练模式）；待第二个游戏接入时再抽离 `GameAdapter` trait。

## 6. 安全与约束

- 默认监听 `127.0.0.1`，可选 `--allow-cidr` 与 Bearer token；同源校验与 `maa-mcp` 保持一致。
- **双层禁碎石**：`game-harness` 提交任务时硬编码 `stone: 0` / `use_sanity_potion: false`，底层 `maa-mcp` 的 `enforce_no_stone` 继续作为最后防线。
- **不自动养成、不自动兑换商店、不盲信 `succeeded`**：三星判定必须经过 `copilot::verify_job_events`。
- 所有人工干预（如 `maa-mcp` 的 `admin.action` SSE 事件）通过订阅传递至 `game-harness`，避免人机抢权。
