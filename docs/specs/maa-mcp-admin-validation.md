# P-08a `/admin` 控制台 Mac 实机验收（2026-12-21）

环境：`main` `03e662a`（zip 9 升级后重建的 `target/debug/maa-mcp`）· MaaCore `stone-guard-6ee63e2` · 资源 `2026-12-09 11:41:06.000` · PlayCover。按[交接文档 §3](../handoff-mac.md)启动，未加 `--allow-copilot`：`--listen 127.0.0.1:8765 --playcover playcover=com.hypergryph.arknights@127.0.0.1:1717 --maa-core-library .work/maa-core/install/libMaaCore.dylib --maa-core-resource "$HOME/Library/Application Support/com.loong.maa" --maa-core-user-dir "$HOME/Library/Application Support/com.loong.maa" --audit-log .work/admin-validation/audit.jsonl --instance-lock .work/admin-validation/instance.lock --admin-token <READ> --admin-write-token <WRITE>`（两个 token 为本次随机生成，仅存 `.work/admin-validation/tokens.env`）。

| 检查项 | 结果 |
| --- | --- |
| `GET /healthz` 免鉴权 | 启动后返回 200 `{"ok":true,"daemon_version":"0.1.0","loading_state":"loading"}`；约 2.8s 后 `loading_state -> ready`（daemon 日志 1797845012753 → 1797845015511），200 `ready`。 |
| `/admin/` 控制台页面 | `GET /admin/` → 200 `text/html; charset=utf-8`，10,597 字节；内嵌「抓取截图」按钮及 `/admin/*` 各端点 |
| 鉴权矩阵 | `GET /admin/overview` 无 token → 401 `UNAUTHORIZED`；错 token → 401；`READ_TOKEN` → 200。`READ_TOKEN` `POST /admin/devices/playcover/connect` → 403 `FORBIDDEN`（read-only admin token cannot perform write actions）；`WRITE_TOKEN` → 200。 |
| 总览 / 设备 | overview：`daemon_version=0.1.0`、`loading_state=ready`、`guards={allow_copilot:false,fight_stone_locked:true}`、`capabilities.core_version=stone-guard-6ee63e2`、`resource_version=2026-12-09 11:41:06.000`、`device_counts={ready:1}`、`job_counts={}`。`GET /admin/devices`（start-game 后）：`playtools_address=127.0.0.1:1717`、`playtools_reachable=true`、`state=ready`。 |
| 写操作 | `WRITE_TOKEN` `POST /admin/devices/playcover/start-game` → 200 `{"state":"started","elapsed_ms":5177,"address":"127.0.0.1:1717"}`；`POST /admin/devices/playcover/connect` → 200 `state:ready`。 |
| 实时截图 | `GET /admin/devices/playcover/screenshot` → 200 `image/png`，1280×720，1,064,102 字节；为游戏标题页（start-game 后），并非黑图。 |
| 日志 | `/admin/logs/maacore?lines=120` → 200，120 行、`truncated:true`；1000 行检查：0 条含 `/Users/icechestnut`，13 条含 `$HOME`（已脱敏）。`/admin/logs/daemon?limit=20` → 200，5 条（start、loading→ready、admin 动作）。`/admin/logs/audit?limit=5` → 200，MCP `maa_get_device_status` 调用后 `total:1`，条目含 `tool`/`arguments_digest`/`is_error`/`ts_ms`。 |
| 配置 | `GET /admin/config` 200：`admin_token_configured=true`、`admin_write_token_configured=true`、`allow_copilot=false`、`audit_log_configured=true`；响应正文不含任何 token 明文。 |
| 安装 / 任务 | `/admin/install` → `{configured:true, installed:false, record:null, resource_version:null}`；`/admin/jobs` → `{jobs:[],total:0}`。 |

结论：交接文档 §3 的 5 项检查全部通过（2026-12-21）。

原始文件（未入库）：`.work/admin-validation/report.json`、`screenshot-1.png`、`screen-after-startup.png`、`screen-after-fight1.png`、`screen-after-toggle2.png`、`screen-after-lowsanity.png` 等。

注：本记录采集于 M2-03 验收前，因此 `guards.allow_copilot=false`；2026-12-21 晚 M2-03 验收后默认 `allow_copilot` 已改为 `true`（见 [m2-03-validation.md](m2-03-validation.md)）。
