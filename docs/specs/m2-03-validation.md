# M2-03 实机验证记录（已验收 · 2026-12-21）

2026-12-21 · 环境：PlayCover/Arknights（本机）· MaaCore = fork stone-guard `6ee63e2` 本机构建（`core_version=stone-guard-6ee63e2`）· 资源 = 2026-12-09 11:41:06.000 · `maa-mcp --allow-copilot`（仅本次受控验证用的 opt-in）

## 已做

| 步骤 | 结果 |
| --- | --- |
| 09:52 启动游戏 + `maa_connect` | `maa_start_game state=started` 5.1s → `maa_connect ready`；截图 lobby：理智 119/210、至纯源石 87 |
| job-1 `StartUp`（client_type=Official） | succeeded，elapsed 27320ms；到主界面 |
| job-3 Copilot 31701（`filename` + formation=true，但「代理指挥」还开着） | failed `task_chain_error` 22637ms：先点开始行动 → 弹「确认要接管作战吗?」→ BattleFormationInvalid → BattleStartAll 找不到 → 失败（未进入战斗） |
| job-4 `Fight` 1-7 ×1（`stone` 被 maa-mcp 强制 0） | succeeded，elapsed 112939ms；截图：理智 114/210；回到 1-7 关卡画面 → **「代理指挥」自动勾上** |
| job-5 再次 31701（代理指挥仍开） | failed task_chain_error 22004ms（同上，弹接管框） |
| PlayTools 触摸 X 关掉「确认要接管作战吗?」→ 画面到 PAUSED 代理指挥中 → 点 ▶ 恢复 → 自动代理打完 41/41 → 「行动结束」（三星）→ 点掉 → 1-7 关卡画面（理智 109/210） | 通过；点「代理指挥」复选框把它关了（截图确认变空框） |
| job-6 Copilot 31701（`filename`, formation=true, use_sanity_potion=false, stone=0）在 1-7 关卡画面 | **succeeded**，elapsed 114960ms，84 events。但**不满足 V1**：没有 `CopilotListLoadTaskFileSuccess`，没有 `SubTaskCompleted details.task=StageDrops-Stars-3`；只有 CopilotAction/BattleFormation 等 |

## 关键发现

1. Copilot 要求已位于目标关卡的详情/开始行动画面（`maa-cli` 也提示 please navigate to the stage manually）。用 `Fight` 1-7×1 可以自动导航并消耗理智。
2. `Fight` 结束后「代理指挥」是勾上的；Copilot 点「开始行动」会弹「确认要接管作战吗?」。必须先在关卡界面点掉「代理指挥」复选框（这次用 PlayTools TCP 的 TUCH 触摸协议直接点坐标）。
3. **`filename` 单作业模式不启用 `Copilot@WaitUntilEndOfAction`（三星检查）**——CopilotTask 只有 `copilot_list` 分支才 `m_stop_task_ptr->set_enable(true)`，且 `m_battle_task_ptr->set_wait_until_end(true)`。所以 job-6 虽 succeeded 但不算三星证据。下一次必须用**单元素 `copilot_list`**：
   `{"type":"Copilot","params":{"copilot_list":[{"id":31701,"filename":"<abs path>","is_raid":false}],"formation":true,"use_sanity_potion":false,"stone":0}}`
4. 第一次 Copilot 成功跑（job-6）后 PlayTools screencap 立刻变成 `invalid image size`（size=0），`maa_screenshot` 返回黑图；`maa_connect` 也因 `AsstConnect failed` 失败。已 kill 掉 game/PlayCover/daemon 重启（含先开 PlayCover 主窗口再 `maa_start_game`）仍复现：game 进程在（CPU ~100%）但没有 CGWindow、screencap 0。**当前卡在这里，需用户看 PlayCover 窗口/手动点两下恢复**。
5. 理智从 119 → 114（Fight 1 次）→ 109（被接管后自动代理成功 1 次）。1-7 每次约 5 理智，要自然到 <5 还需约 22 次（可一次 `Fight` 的 `times` 调大来刷）。尚远未「理智不足」。

## 下一步

1. 恢复 PlayCover 窗口（用户协助）：重开 PlayCover → 点游戏图标进入 → 应回到主界面。
2. 用 `copilot_list` 单元素重跑 31701（formation=true, stone=0, use_sanity_potion=false），核对 V1：`TaskChainStart` → `CopilotListLoadTaskFileSuccess`（stage/file 匹配）→ `SubTaskCompleted StageDrops-Stars-3` → `TaskChainCompleted`（后无事件）。
3. 三星/非三星/中断：分别采样；接着用 `Fight 1-7 times=N` 把理智刷到 <5，然后跑 Copilot（stone=0）验证「理智不足」样本：确认没有 `StoneConfirm`/`UseStone` 的 SubTaskStart，源石数 87 不变，截图弹窗没被确认。
4. 通过后更新 m2-maacore.md 的 M2-03 证据并解禁。

## 原始文件（.work/m2-03-validation/，未入库）

`audit.jsonl` · `daemon.log` · `mcpclient.py` · `playtools_touch.py` · `job-{3,4,5,6}-*.json` · `screen-*.png` · `copilot-1-7/31701`（PRTS）等。

## 2026-12-21 17:20–17:50 · `copilot_list` 单元素重采：三星候选与理智不足

`git pull` 到 `03e662a`、重建 `maa-mcp` 后，重新用 `--allow-copilot` 受控验证；MaaCore/resource 同前。

| 步骤 | 结果 |
| --- | --- |
| `maa_start_game` + `maa_connect` | started 5.2s → `playtools_reachable=true` → ready；截图标题页 |
| job-1 `StartUp` | succeeded 20346ms；标题页 → 主界面，理智 29/210、至纯源石 87 |
| job-2 `Fight` 1-7 ×1 | succeeded 110191ms；回到 1-7 关卡界面，「代理指挥」自动勾上 |
| PlayTools 触摸 (1150,590) | 「代理指挥」复选框变空框（截图确认） |
| job-3 `Copilot` 单元素 `copilot_list`（id 31701, `formation:true`, `use_sanity_potion:false`, `stone:0`） | **succeeded 109942ms，92 events** |
| job-4 `Fight` 1-7 ×3 | succeeded 281956ms；理智 2/210（<5） |
| PlayTools 触摸 (1150,590) | 再次关掉「代理指挥」 |
| job-5 `Copilot` 同参数（理智不足） | **failed `task_chain_error` 22926ms，13 events** |

### job-3（三星候选）

- 事件 seq：1 `TaskChainStart` → 3 `SubTaskExtraInfo`（`what=CopilotListLoadTaskFileSuccess`，`details.stage_name=main_01-07`、`details.file_name=.../copilot-1-7/prts-31701.json`）→ 80 `SubTaskCompleted`（`details.task=StageDrops-Stars-3`，score 0.993526）→ 91 `TaskChainCompleted` → 92 `AllTasksCompleted`（单个尾部，兼容）。
- `maa_harness::copilot::verify_job_events("playcover", 3, "main_01-07", <file_name>, &events)` → `{"evidence":"candidate_3star","reason":"matched_sequence"}`（`is_ignorable_noise` 修复后，见下）。
- **真实回调噪声**（`verify_job_events` 原实现会在两处 Err/Unconfirmed，已修）：seq 4 `SubTaskError` 的 `first=["NotUsePrts"]`（`MultiCopilotTaskPlugin.cpp:67` 的 `set_ignore_error(true)` 探针，正常流程必发）；seq 48–49 `SubTaskStart/Completed` 的 `taskid:0`（`BattleQuickFormationSkill-SwipeToTheDown`）。`src/copilot.rs` 的 `is_ignorable_noise` 只跳过这两类已知噪声；新增 `tests/copilot.rs::p8_13_verify_job_events_tolerates_real_maacore_noise`，`cargo test --test copilot` 8 passed。
- job-4 的 129 events、job-1(18)/job-2(81) 无任何 `StoneConfirm`/`UseStone`/「石」事件。

### job-5（理智不足）

- 13 events：1 TaskChainStart → 2 SubTaskStart MultiCopilotTask → 3 CopilotListLoadTaskFileSuccess → 4 SubTaskError(NotUsePrts) → 6–7 BattleStartPre（点「开始行动」）→ 8–9 BattleFormationTask → 10–11 BattleStartAll → **12 SubTaskError BattleStartAll → 13 TaskChainError**，state failed。
- 全部事件中 **没有任何 `StoneConfirm`/`UseStone` 的 `SubTaskStart`**（0 条）；截图 `screen-after-lowsanity.png`（1280×720）是「使用药剂恢复 / 使用至纯源石恢复」弹窗（“是否花费以上理智合剂提升 80 理智？”），**未被确认**；随后用 PlayTools 触摸 (775,530) 点 X 关闭（截图确认回到 1-7 关卡页）。
- 源石数不变：17:27 主界面截图 87（右上）、17:49 回主界面截图仍 87（`crop-startup-topright.png` / `crop-after-home-topright.png`）。

### 结论

本轮补采到「三星候选」与「理智不足」两类真实样本；**未采**「非三星」「中断」。`verify_job_events` 已兼容真实回调噪声（见上）。`allow_copilot` 默认门禁**暂不放开**：仍需补齐另外两类样本后再更新 m2-maacore 的 M2-03 证据与解禁。

原始文件（`.work/admin-validation/`）：`handoff-copilot-events.json`、`handoff-copilot-lowsanity-events.json`、`verify-job-3.json`、`screen-after-lowsanity.png` 等。`job-1..job-5` 的提交/终态分别见 `handoff-*-submit.json` / `handoff-*-final.json`。

## 2026-12-21 21:20–21:36 · 1-1 非三星样本（用户协助）

用户建议用 1-1（允许漏 10 只怪）并在最后几只怪时手动撤掉干员：既不会失败、也不会三星。取 PRTS 37698 的 1-1 作业（单「山」：SpeedUp → Deploy 山 [5,3] Left → SkillDaemon；`copilot-1-1/prts-37698.json`）。

- 先 `Fight 1-1 ×1` 导航到 1-1 关卡界面（sanity 37→31，job-1 succeeded 270260ms，136 events），用 PlayTools 触摸 (1150,590) 把「代理指挥」关成空框；第一次 Copilot 因把消息和提交挤在一起，用户没来得及撤（job-2 succeeded 111123ms、38 events：seq 26 `SubTaskCompleted StageDrops-Stars-3` → `verify_job_events` = `candidate_3star`）——弃作非三星，反证 1-1 的普通三星仍是 candidate。
- 重新点 1-1 节点回详情页（「代理指挥」保持空框，sanity 26/210），用户回复「开始」后提交 job-3（同参数，`idempotency_key=m2-03-handoff-copilot-list-non3star-2`）：**failed `task_chain_error` 118660ms，26 events**。用户在最后几只怪时手动撤退干员，`screen-after-non3star-attempt2.png` 是「行动结束」结算：2 个亮星 + 1 个灰星（二星）。
- 事件 seq：1 `TaskChainStart` → 3 `CopilotListLoadTaskFileSuccess`（main_01-01）→ ... → 24 `SubTaskCompleted EndOfAction`（之后不再匹配 `StageDrops-Stars-3`）→ 25 `SubTaskError`（first `Copilot@WaitUntilEndOfAction`）→ 26 `TaskChainError`。全程无 `StageDrops-Stars-*` 完成事件，无 `StoneConfirm`/`UseStone` 关键字。
- `verify_job_events("playcover", 3, "main_01-01", <file>, &events)` → `{"evidence":"unconfirmed","reason":"interrupted","event_number":24}`，**不是 candidate_3star**。
- 状态：至此已采「三星候选」「非三星」「理智不足」；**剩「中断」未采**，`allow_copilot` 默认门禁仍关闭。

## 2026-12-21 21:32–21:34 · 1-1 中断样本（`maa_cancel_job`）

- 重启 daemon 加 `--allow-copilot`、`admin connect`，回到 1-1 详情页（代理指挥空框）后提交同 1-1 作业（PRTS 37698），`idempotency_key=m2-03-handoff-copilot-list-interrupt-1` → job-1。
- 等 30s（`maa_wait_job` timeout，state running，events_cursor 19）后调 `maa_cancel_job(job_id=job-1)` → job `cancelled`，elapsed 30288ms，21 events。
- 事件 seq：... → 20 `SubTaskCompleted BattleProcessTask` → **21 `TaskChainStopped`**（无 `TaskChainCompleted`/`AllTasksCompleted`），无 `StoneConfirm`/`UseStone` 关键字。
- `verify_job_events("playcover", 1, "main_01-01", <file>, &events)` → `{"evidence":"unconfirmed","reason":"interrupted","event_number":20}`，**不是 candidate_3star**。
- 取消后 MaaCore 已停止回调，客户端对局仍继续并稍后自行打到三星结算（`screen-after-interrupt.png`）；job 仍 cancelled，无新增事件。

## 四类真实样本汇总（2026-12-21）

| 样本 | job | 终态 / 耗时 | `verify_job_events` |
| --- | --- | --- | --- |
| 三星候选（1-7） | job-3 | succeeded 109942ms，92 events | `candidate_3star` / `matched_sequence` |
| 三星候选（1-1） | job-2 | succeeded 111123ms，38 events | `candidate_3star` / `matched_sequence` |
| 非三星（1-1 二星，用户撤干员） | job-3 | failed task_chain_error 118660ms，26 events | `unconfirmed` / `interrupted` |
| 理智不足（1-7，2/210） | job-5 | failed task_chain_error 22926ms，13 events | `unconfirmed` / `interrupted` |
| 中断（1-1，30s 时 cancel） | job-1 | cancelled 30288ms，21 events | `unconfirmed` / `interrupted` |

所有样本的原始事件中 `StoneConfirm`/`UseStone` 的 `SubTaskStart` 为 0 条；源石 87 前后不变；理智不足弹窗未被确认。**四类样本齐全，M2-03 实机验证完成，M2-03 已验收**。2026-12-21 经用户确认放开默认门禁：`ServerConfig::default().allow_copilot = true`（`main.rs` 的 `Options` 默认同）；显式 `allow_copilot=false` 仍可收回；`--allow-copilot` 兼容保留；`Fight stone=0` 不变。
