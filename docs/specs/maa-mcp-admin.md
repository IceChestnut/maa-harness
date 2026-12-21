# P-08a · `maa-mcp` HTTP 管理与诊断端点（设计稿）

**第一至三阶段及内嵌 HTML 控制台均已实现** · 2026-12-21 · Rust CI 全绿，[Mac 实机验收记录](maa-mcp-admin-validation.md) 通过。

## 目标与定位

为本地开发者与运维脚本提供面向「人」的只读控制面（`/healthz` 与 `/admin/*`），与面向 LLM agent 的 `/mcp` 工具端点分离：

- **默认只读**：第一阶段仅暴露只读查询，不开放写入或高危动作。
- **默认回环与独立鉴权**：与 `/mcp` 共享 `127.0.0.1` 监听限制与 `Origin` 校验；支持独立的 `--admin-token`。当配置了 `admin_token` 时，所有 `/admin/*` 请求必须携带 `Authorization: Bearer <admin_token>`（普通 MCP token 不能访问 `/admin/*`）。若未配置 `admin_token` 但配置了普通 MCP `tokens`，默认拒绝 `/admin/*`（返回 `401`），避免因疏忽把管理面裸露给无 token 访问；两者均为空时（本地无鉴权开发模式）允许访问。
- **不造第二份真相**：设备、租约、job、事件直接从 `maa_tool::Engine` 读取；审计日志直接分页读取服务端配置的 `audit_log` JSONL。
- **`GET /healthz`**：轻量存活探针，不要求鉴权，仅返回 `ok`、`loading_state`、`daemon_version`。

## 非目标（第一阶段）

- 不提供写操作（取消 job、重连、拉起游戏、修改配置、优雅退出留到第三阶段）。
- 不暴露 Bearer token、任意文件路径或任意命令执行。
- 不热放开 M2-03 安全闸门（`allow_copilot`、`Fight stone=0`）。
- 不提供任意坐标点击或通用识别原语。
- 不改变 `/mcp` 的协议、工具列表与会话语义。

## 分阶段实现清单

### 第一阶段：只读最小可用（本次实现）

| 编号 | 端点 / 改动 | 输入 | 输出 / 行为 | 失败行为 |
| --- | --- | --- | --- | --- |
| ADM-1 | `Engine::list_jobs()`（`crates/maa-tool`） | 无 | 按创建时间倒序（同时间按 `job_id` 倒序）返回已保留的 `Vec<JobStatus>`，顺带执行过期清理 | 无 |
| ADM-2 | `GET /healthz` | 无（免鉴权） | `200 JSON`: `{ok, daemon_version, loading_state}` | 仅允许 `GET`，其他方法 `405` |
| ADM-3 | `GET /admin/overview` | `admin_token`（如配置） | `200 JSON`: `daemon_version`、`uptime_ms`、`loading_state`、`capabilities`（`core_version`/`resource_version`/`task_types`）、`guards`（`allow_copilot`、`fight_stone_locked: true`）、`device_counts`、`job_counts` | 未授权 `401`；`Origin` 不允许 `403` |
| ADM-4 | `GET /admin/devices` | `admin_token`（如配置） | `200 JSON`: `{loading_state, devices[]}`（`loading != "ready"` 时与 MCP 一致反映 `loading`） | 未授权 `401` |
| ADM-5 | `GET /admin/jobs` & `GET /admin/jobs/{job_id}` | `state` / `device_id` / `limit`（默认 50，上限 200） | `200 JSON`: `{jobs[], total}` 或单个 `JobStatus` | 不存在 `404`；非法 `limit` 返回 `400` |
| ADM-6 | `GET /admin/jobs/{job_id}/events` | `cursor`（默认 0）、`limit`（默认 100，上限 `MAX_EVENTS_PER_PAGE`）、`kind`（可选精确匹配） | `200 JSON`: `{events[], next_cursor, total_filtered?}`（游标基于原始事件序列，过滤后 `next_cursor` 仍指向下一页原始游标） | job 不存在 `404`；越界游标/非法参数 `400` |
| ADM-7 | `GET /admin/logs/audit` | `limit`（默认 100，上限 500）、`offset`（默认 0，从最新行倒序分页） | `200 JSON`: `{configured, entries[], total, offset, limit}`；未配置 `--audit-log` 或文件尚不存在时返回空数组 | 非法参数 `400`；读取失败 `500` |
| ADM-8 | `GET /admin/config` | `admin_token`（如配置） | `200 JSON`: 脱敏后的生效配置，按 `restart_required` / `hot_reloadable_later` 分组；token 仅返回数量与是否配置（绝不回显明文） | 未授权 `401` |

### 第二阶段：实机诊断补齐（本次已实现，待 CI 验证）

- `GET /admin/logs/maacore?lines=`：tail 服务端 `user_dir/debug/asst.log`（最多读取末尾 256 KiB、限制 1–1000 行、`HOME`/`USERPROFILE` 脱敏），辅助排查 `QuickSwitch` 匹配分、`invalid image size` 等问题。
- `GET /admin/logs/daemon?limit=`：daemon 内部内存 ring buffer 日志（启动、加载、失败，默认保留 500 条，倒序返回）。
- `GET /admin/devices/{id}/screenshot`：设备空闲且已连接时返回 `image/png`，未连接/忙碌返回 `409`，不存在返回 `404`。
- `GET /admin/devices`：当设备配置了 PlayCover launcher 时附加 `playtools_address` 与 `playtools_reachable` TCP 探活字段。
- `GET /admin/install`：返回当前 `install.json` 记录与 `resource_version`。

### 第三阶段：受控操作与轻量面板（本次已实现）

- 写权限独立 token（`--admin-write-token`）：只读 `admin_token` 调写接口返回 `403 FORBIDDEN`，MCP token 返回 `401`。
- `POST /admin/jobs/{job_id}/cancel`：紧急取消卡死 job。
- `POST /admin/devices/{device_id}/connect`：手动重连设备。
- `POST /admin/devices/{device_id}/start-game`：按服务端 PlayCover profile 拉起游戏。
- `PATCH /admin/config`：仅允许白名单热更项（`default_wait_job_ms`、`max_wait_job_ms`、`max_body_bytes`、`allowed_origins`）；拒绝 `allow_copilot` 等高危字段（`400 FIELD_NOT_HOT_RELOADABLE`）。
- 内嵌单页 HTML 调试面板：`GET /admin` 与 `GET /admin/`（零外部依赖，支持可选 admin token 输入、自动刷新、设备/PlayTools 探活、截图预览、任务/事件查看、三类日志与配置/安装状态）。

## 实现细节约束

1. **查询字符串兼容**：`read_request` 保留请求目标中的 `?query` 到 `HttpRequest.path`，`Server::handle` 再拆分为 `(route, query)`，不破坏现有 `HttpRequest` 结构体构造与测试。
2. **错误格式**：`/admin/*` 统一返回 JSON `{"error": {"code": "...", "message": "..."}}`。
3. **鉴权规则（`authenticate_admin`）**：
   - 配置了 `admin_token`：必须精确匹配 `Authorization: Bearer <admin_token>`，否则 `401`（带 `WWW-Authenticate: Bearer`）。
   - 未配置 `admin_token`，但配置了 `tokens`（MCP token 列表非空）：拒绝访问（`401`），防止混用或误暴露。
   - 两者均为空：允许本机开发访问。
4. **安全与边界**：
   - 只接受 `GET` 方法，其他方法返回 `405` 与 `Allow: GET`。
   - 审计日志读取按行反向分页，单次返回条数受上限约束，避免大文件拖垮内存。
   - `/admin/config` 不返回任何 token 明文。

## 验收标准

- [x] `ADM-1`：`Engine::list_jobs()` 返回所有未过期 job，按创建时间倒序，且触发过期清理（代码与测试已写，待 CI 运行）。
- [x] `ADM-2`：`GET /healthz` 在未带 token、loading/ready 状态下均返回 `200`；非 GET 返回 `405`（代码与测试已写，待 CI 运行）。
- [x] `ADM-3` ~ `ADM-4`：`/admin/overview` 与 `/admin/devices` 正确反映 loading、ready、device 状态、job 计数、guards 与版本信息（代码与测试已写，待 CI 运行）。
- [x] `ADM-5` ~ `ADM-6`：`/admin/jobs` 支持 `state` / `device_id` / `limit` 过滤；`/admin/jobs/{id}/events` 支持 `cursor` / `limit` / `kind` 过滤并正确处理越界游标与不存在 job（代码与测试已写，待 CI 运行）。
- [x] `ADM-7`：`/admin/logs/audit` 支持未配置、空文件、多条 JSONL 倒序分页及 `limit`/`offset`（代码与测试已写，待 CI 运行）。
- [x] `ADM-8`：`/admin/config` 返回脱敏配置且绝不包含任何 token 明文（代码与测试已写，待 CI 运行）。
- [x] 鉴权矩阵：`admin_token` 正确放行；错误 token / 普通 MCP token 访问 `/admin/*` 返回 `401`；未配置 `admin_token` 但配置了 MCP `tokens` 时访问 `/admin/*` 返回 `401`；均未配置时允许（代码与测试已写，待 CI 运行）。
- [x] 在联网环境 / GitHub CI 通过 `cargo test --locked --workspace` 与 `cargo clippy --locked --workspace --all-targets -- -D warnings`。
- [x] 2026-12-21 Mac 实机验收通过：`/healthz`、`/admin/` 面板、实时截图、三类日志与 `$HOME` 脱敏、读写 token 隔离（见 [maa-mcp-admin-validation.md](maa-mcp-admin-validation.md)）。
