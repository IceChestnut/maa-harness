# maa-mcp

MaaCore MCP Streamable HTTP daemon 的适配层，契约见 [P-08 规格](../../docs/specs/maa-mcp.md)。

`maa-mcp` 内建 [`src/tool`](src/tool/) 作为设备状态、独占租约、job、事件与 `MaaCoreBackend` 的核心引擎层（原独立 `maa-tool` crate 已并入）：

- Streamable HTTP 端点 `POST /mcp`：`initialize`、`tools/list`、`tools/call`、会话与协议版本头
- MCP 工具：`maa_get_capabilities`、`maa_list_devices`、`maa_get_device_status`、`maa_connect`、`maa_start_game`、`maa_submit_job`、`maa_get_job`、`maa_wait_job`、`maa_get_job_events`、`maa_cancel_job`、`maa_screenshot`
- PlayCover 启动：`PlayCoverLauncher`（`open -a` / `open -b`）+ 轮询 PlayTools TCP；`PlayCoverLaunchConfig` 存在服务端 profile（CLI：`--playcover DEVICE=BUNDLE_ID@ADDRESS`）
- Bearer token 鉴权与只读 scope、`Origin` 校验、JSONL 审计日志
- 只读管理与诊断端点（见 [P-08a 规格](../../docs/specs/maa-mcp-admin.md)）：`GET /healthz`（免鉴权）以及 `/admin/*`（`overview` / `devices` / `devices/{id}/screenshot` / `jobs` / `jobs/{id}/events` / `logs/audit` / `logs/maacore` / `logs/daemon` / `install` / `config`，支持独立 `--admin-token`）
- 资源安装子命令：`maa-mcp install|update|verify|status`
- 默认只监听 `127.0.0.1`

默认使用 `FakeBackend` 做本地联调（`--device emu-1`）；传入 `--maa-core-library` 与 `--maa-core-resource` 时在后台异步加载真实 `MaaCoreBackend`（`--maa-core-user-dir` 可同时开启 `/admin/logs/maacore` tail）。
