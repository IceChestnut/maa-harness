# Mac 真机验证与收尾交接文档

更新于 2026-12-21 · 所有不依赖真机的开发、单测与文档均已完成并推送至 `main`。本文件供具备 **macOS PlayCover + 真实 `libMaaCore.dylib` + 联网 Cargo 环境** 的设备接手完成最终验收。

## 1. 当前仓库状态一览

| 模块 | 已完成（离线 / mock / CI） | 待 Mac / 联网验收 |
| --- | --- | --- |
| `crates/maa-tool` | 设备状态机、独占租约、幂等、`Engine::list_jobs()`、心跳重连、worker 崩溃自动重启（`auto_restart_delay`）、`MaaCoreBackend` 薄封装与 mock 契约测试 | 真实长跑稳定性、崩溃/断线重连实机演练 |
| `crates/maa-mcp` | Streamable HTTP `/mcp`（11 工具）、M2-03 已验收（Copilot 默认放开、`Fight stone=0`）、PlayCover `maa_start_game`、`installer`、`P-08a` 全三阶段 `/healthz` + `/admin/*`（只读诊断 + `--admin-write-token` 受控写操作 + 内嵌 HTML 控制台 `GET /admin/`） | `zip` 升级消除 `cargo audit` 红灯、`/admin/` 控制台实机核验、`installer` 真实下载 |
| `maa-harness` | M0/M1/M2-01/M2-02a/M2-04a/M2-05a/P-06/P-07a~f 全部验收；`P8-13`（`copilot::verify_job_events`）；`P-09` 活动/周期/公招/养成提醒规则（`src/rules.rs`）；静默循环检测器（`src/stall.rs`）；企鹅物流快照排序器（`src/penguin.rs`）；LLM 预算感知与软着陆（`src/llm.rs`）；真实 LLM + Mock 后端 3 场景实测通过 | 真实 `Depot`/`OperBox` 回调采样、M2-03 解禁验收、日常链整链复测 |

---

## 2. 第一步：消除 `cargo audit` 红灯（✅ 已完成）

`crates/maa-mcp/Cargo.toml` 已升级至 `zip = "9"`（并适配 `entry.name()` 返回 `Result`），`main`（`644c8e9`）的 **`Rust CI`（run `50760273162`）已全绿通过**：`fmt`、`clippy`、全量测试、`cargo audit` 及 `windows-x64` / `macos-x64` / `macos-arm64` 打包与校验和全部成功。Mac 端直接 `git pull origin main` 即可开始真机验收。

---

## 3. 第二步：启动 `maa-mcp` 并验收 `/admin/` 控制台

启动前请先开启防熄屏（display sleep 会导致 PlayTools 的 `SCScreenshotManager` 返回 `-3811` 黑图）：

```bash
caffeinate -d -i -t 7200 &

maa-mcp \
  --listen 127.0.0.1:8765 \
  --playcover playcover=com.hypergryph.arknights@127.0.0.1:1717 \
  --maa-core-library "/path/to/libMaaCore.dylib" \
  --maa-core-resource "/path/to/resource" \
  --maa-core-user-dir "/path/to/user_dir" \
  --audit-log "./audit.jsonl" \
  --admin-token "<READ_TOKEN>" \
  --admin-write-token "<WRITE_TOKEN>"
```

验收检查项：
- [x] `GET http://127.0.0.1:8765/healthz` 免鉴权返回 `200`，`loading_state` 从 `loading` 变为 `ready`。（2026-12-21 已通过）
- [x] 浏览器打开 `http://127.0.0.1:8765/admin/`，填入 `<READ_TOKEN>` 后能看到总览、设备（含 `playtools_reachable`）、任务/事件、安装状态、脱敏配置。
- [x] 点击「抓取」实时截图（`/admin/devices/playcover/screenshot`）能正常显示游戏画面（非黑图）。
- [x] `asst.log` tail（`/admin/logs/maacore?lines=120`）和 Daemon 日志、审计日志均正常显示且 `$HOME` 已脱敏。
- [x] 权限隔离：用 `<READ_TOKEN>` 调 `POST /admin/devices/playcover/connect` 返回 `403`；用 `<WRITE_TOKEN>` 可正常执行。

2026-12-21 实机验收记录见 [docs/specs/maa-mcp-admin-validation.md](specs/maa-mcp-admin-validation.md)。

---

## 4. 第三步：`M2-03` 禁碎石解禁验收（PlayCover 真机）

仅用于受控验证时临时加 `--allow-copilot`：

1. **准备工作**：先通过 `Fight 1-7` 导航至 `1-7` 关卡界面，并手动关闭「代理指挥」复选框（防止弹出接管确认框）。
2. **用单元素 `copilot_list` 重跑 `1-7` 作业**（不要用 `filename` 单作业模式，该模式不触发三星检查）：
   ```json
   {
     "type": "Copilot",
     "params": {
       "copilot_list": [{ "id": 31701, "filename": "<abs path>", "is_raid": false }],
       "formation": true,
       "use_sanity_potion": false,
       "stone": 0
     }
   }
   ```
3. **核验原始事件**：从 `maa_get_job_events` 拉取全部事件，保存 JSON 并用 `maa_harness::copilot::verify_job_events` 核验：
   - [x] 确认出现有序序列：`TaskChainStart` → `CopilotListLoadTaskFileSuccess` → `SubTaskCompleted (StageDrops-Stars-3)` → `TaskChainCompleted`（可选单个尾部 `AllTasksCompleted`）。（2026-12-21 job-3，`verify_job_events` → `candidate_3star`）
   - [x] 刷到理智不足（`<5`）后以 `stone: 0` 再跑一次 Copilot：确认无 `StoneConfirm`/`UseStone` 的 `SubTaskStart`，源石数量不变，弹窗未被确认。（2026-12-21 job-5，理智 2/210）
   - [x] 采样通过后更新 [docs/specs/m2-03-validation.md](specs/m2-03-validation.md) 与 [docs/specs/m2-maacore.md](specs/m2-maacore.md)，决定是否放开默认门禁。（2026-12-21 四类样本齐全：三星候选、1-1 非三星二星、理智不足、中断；M2-03 已验收；用户确认后已放开默认门禁）

---

## 5. 第四步：只读 `Depot` / `OperBox` 真实回调采样

不要盲猜 schema，直接在 Mac 上提交两次无副作用只读任务并保存原始 `maa_get_job_events` 输出：

- [x] `{"type": "Depot", "params": {}}` → 保存含 `SubTaskExtraInfo` 的完整 JSON 样本（2026-12-21 job-6：37 events，7 × `DepotInfo`，`done=true` 为完整 90-key 表；见 [real-callback-samples.md](specs/real-callback-samples.md)）。
- [x] `{"type": "OperBox", "params": {}}` → 保存完整 JSON 样本（2026-12-21 job-7：139 events，41 × `OperBoxInfo`，`all_opers` 473 / `own_opers` 429；见 [real-callback-samples.md](specs/real-callback-samples.md)）。

---

## 6. 第五步：日常链路复测与环境验收

- [x] 检查是否有 `2026-12-09` 之后的 MaaResource 更新；验证 `QuickSwitch/Infrast.png` 在新版资源下是否仍需 `maskRange: [0, 255]` workaround。（v6.23.5 资源 `2026-12-18`，QuickSwitch.json 与旧版逐字节同 → 仍需要；dev-v2 12-19 已修，见 [daily-flow-validation.md](specs/daily-flow-validation.md)）
- [x] 串联跑通 `StartUp → Recruit → Infrast → Mall → Award`，检查 `Fight` 的 `StageDrops` 事件样本并保存一份供增量记账解析器使用。（2026-12-22 `job-2` 整链 `succeeded`，547674ms / 821 events，见 [daily-flow-validation.md](specs/daily-flow-validation.md)；`StageDrops` 样本与 `src/callbacks.rs` 解析器已就绪，见 [real-callback-samples.md](specs/real-callback-samples.md)）
- [x] 验收 `maa-mcp install / update --check / verify --deep` 对真实 manifest 的下载与校验。（v6.23.5 安装、deep verify ok；见 [installer-validation.md](specs/installer-validation.md)）
- [ ] 长跑 soak 测试：验证防熄屏、心跳探活、断线重连和 `/admin/` 日志回看均稳定。

## 7. 相关文档索引

- 进度总览：[docs/README.md](README.md)
- MCP daemon 规格：[docs/specs/maa-mcp.md](specs/maa-mcp.md)
- 管理与诊断控制台规格：[docs/specs/maa-mcp-admin.md](specs/maa-mcp-admin.md)
- `P-09` 玩法与周期规则：[docs/specs/activity-rules.md](specs/activity-rules.md)
- `M2-03` 实机验证记录：[docs/specs/m2-03-validation.md](specs/m2-03-validation.md)
- 日常链实机验证记录：[docs/specs/daily-flow-validation.md](specs/daily-flow-validation.md)
