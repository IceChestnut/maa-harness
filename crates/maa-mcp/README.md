# maa-mcp

MaaCore MCP Streamable HTTP daemon 的适配层，契约见 [P-08 规格](../../docs/specs/maa-mcp.md)。

`maa-mcp` 依赖 [`maa-tool`](../maa-tool/README.md) 的设备状态、独占租约、job 与事件，只负责 MCP 适配：

- Streamable HTTP 端点 `POST /mcp`：`initialize`、`tools/list`、`tools/call`、会话与协议版本头
- MCP 工具：`maa_get_capabilities`、`maa_list_devices`、`maa_get_device_status`、`maa_connect`、`maa_start_game`、`maa_submit_job`、`maa_get_job`、`maa_wait_job`、`maa_get_job_events`、`maa_cancel_job`、`maa_screenshot`
- PlayCover 启动：`PlayCoverLauncher`（`open -a` / `open -b`）+ 轮询 PlayTools TCP；`PlayCoverLaunchConfig` 存在服务端 profile（CLI：`--playcover DEVICE=BUNDLE_ID@ADDRESS`）
- Bearer token 鉴权与只读 scope、`Origin` 校验、JSONL 审计日志
- 默认只监听 `127.0.0.1`

当前二进制默认使用 `FakeBackend` 做本地联调（`--device emu-1`）；MaaCore 原生薄封装在 `maa_tool::maacore` 中，尚未接入 daemon CLI 与真实库。
