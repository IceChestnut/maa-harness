# M2-03 实机验证记录（进行中）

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
