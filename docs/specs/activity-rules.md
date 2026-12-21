# 活动与周期任务规则（设计稿）

**离线模型已实现** · 2026-12-21 · 已落地 `src/rules.rs`、`src/stall.rs`、`src/penguin.rs` 及 `tests/rules.rs` 确定性测试；真实 `Depot`/`OperBox`/`StageDrops` 对接见 [Mac 交接文档](../handoff-mac.md)。

## 设计原则

1. **规则与状态落盘，不靠模型记忆**：活动类型、历史首通、本轮复刻任务、商店提醒是否发送、故事集解锁与剿灭首通领奖状态均由 Harness 持久化保存。
2. **区分能力边界**：`MaaCore` 公开 C API 无任意点击/通用识别原语（见 [maa-mcp.md](maa-mcp.md)）。凡需自由点击/阅读剧情/兑换商店/领取成就的操作，首版一律标记为 `manual_required` 并汇总通知用户处理；视觉自动化作为可选二期（需 `MaaFramework`），不混入 `maa-tool`。
3. **安全红线不变**：所有推图/抄作业仍强制禁碎石、三星候选须经 `copilot::verify_job_events` 原始事件核验、连续 3 次失败熔断锁定。

## 四类活动 / 周期规则

### 1. SideStory 大型活动 · 首开（`event_kind: "sidestory_first_run"`）

- **关卡分类**：`stage_kind = normal | ex | ex_challenge | tr | story`。
- **目标与执行**：
  - `normal` / `ex` / `ex_challenge`：抄作业首通三星（原始事件核验）。
  - `tr`（教学关）/ `story`（剧情关）：标记 `manual_required`，合并通知用户手动完成，用户确认后闭环。
- **日常切换**：全部目标关卡达成首通三星后，才将日常刷图目标切换至活动高收益材料关（如 `EV-8`）。
- **商店提醒**：挂在活动结束边界上（如结束前 48h / 24h / 6h 阶梯提醒），用 `shop_reminded_stages` 去重，提醒用户手动兑换活动商店。

### 2. SideStory 大型活动 · 复刻（`event_kind: "sidestory_rerun"`）

- **双状态分离**（不可合并为一个布尔值）：
  - `prior_cleared_3star`：历史上是否已首通三星。
  - `rerun_mission_cleared`：本轮复刻是否已再通关一次。
- **执行优先级**：
  1. 优先补齐所有 `prior_cleared_3star == false` 的关卡（首通三星为首要目标）；
  2. 再将本轮全部 **普通关（非 EX）** 与 **`EX-8` 突袭** 各通关一遍，以完成复刻凭证任务；
  3. 同样挂载复刻结束前的**商店兑换提醒**。

### 3. 故事集小活动（`event_kind: "vignette"`）

- **不切换日常刷图**：刷普通关卡（如 `1-7`、芯片本）即可获得活动代币，因此 **不执行 `update_maa_daily_config` 切图**，保持 `P-06` 备料/常规选关策略。
- **必做目标**：
  1. 通关一遍全部活动关卡拿源石（`normal` / `ex` / `ex_challenge` 走 Copilot 首通三星；`tr` / `story` 标 `manual_required` 通知）；
  2. 标记 **`story_collection_unlocked`** 待办，通知用户手动**解锁“故事集”**以领取成就/奖励；
  3. 活动结束前挂载**商店兑换提醒**（去重）。

### 4. 周期性新剿灭地图（`annihilation_maps`）

- 维护每张剿灭地图状态：`map_id`、`released_at`、`status`（`pending` / `cleared` / `manual_required`）、`reward_notified`、`reward_claimed`。
- 检测到新图且 `status == "pending"` 时，生成抄作业首通任务（禁碎石）。
- 通关确认后发**一次**「请领取剿灭首通奖励」通知，记录 `reward_notified = true`；用户确认已领（`reward_claimed = true`）后闭环。

### 5. 公开招募词条优先级（`recruit_policy`）

- **默认规则**：严格按最高可保底星数优先（6★ > 5★ > 4★ > 3★ > 1★）。
- **1★ 潜能例外**：当 **(3★ 或 4★ 词条组合)** 与 **1★ 词条组合**（如「支援机械」）同时出现时：
  - 若配置的 `prefer_1star_for_potential = true` 且仍有未满潜的 1★ 干员（或 `pending_1star_potential = true`），优先选择 **1★ 词条组合**（或发通知由用户确认是否切 1★）。
  - 绝不影响 5★ / 6★ 词条组合（如「资深干员」「高级资深干员」永远优先于 1★）。
  - 1★ 潜能全部补齐后自动恢复默认星数优先。

### 6. 材料记账与干员养成提醒（`inventory_and_promotion`）

- **记账策略**：
  - **平时增量**：每次 `Fight` 结束后从 `maa_get_job_events` 解析 `StageDrops` 作为掉落估算增量；不假定 `Copilot` 一定发出完整 `StageDrops`。
  - **定期对账**：定期（或活动切换、缺口接近达标时）执行只读 `Depot` 任务作为权威库存快照覆盖校准（覆盖漏识、任务奖励、商店兑换、合成与养成消耗）。
- **养成材料达标提醒**：
  - 当某干员目标练度（`P-06` 精二 20 级备料目标，或 `M2-05a` 单人养成解锁目标）的**全部所需材料（含芯片合成前置）均已凑齐**时，发送一次通知请用户手动养成。
  - 通知内容包含：干员名、目标练度、是否需先合成芯片、以及**养成后可解锁的作业数量/关卡**（来自 `M2-05a`）。
  - **绝不自动养成**：实际升级/精二/专精/合成芯片必须由用户手动确认。
  - 提醒去重：同一 `(operator_id, target_milestone)` 只发一次；若材料再次缺货或下次 `Depot`/`OperBox` 确认已养成后，状态自动刷新闭环。

## 必须人工处理与通知汇总

| 场景 | 处理方式 | 去重键 |
| --- | --- | --- |
| `tr` 教学关 / `story` 剧情关 | 跳过自动推图，发 `manual_required` 汇总通知 | `(event_id, stage_code)` |
| 活动结束前兑换商店 | 按 48h / 24h / 6h 阶梯提醒 | `(event_id, reminder_window)` |
| 故事集解锁拿成就 | 通关或开活动后发一次待办通知 | `(event_id, "story_collection_unlock")` |
| 新剿灭图首通领奖 | 抄作业通关确认后发一次领奖通知 | `(map_id, "first_clear_reward")` |
| 1★ 与 3★/4★ 公招词条同现（可选确认） | 存在未满潜 1★ 时按策略选 1★ 或通知确认 | `(recruit_slot, tag_combo)` |
| 干员养成材料凑齐 | 材料达标后通知手动养成（附解锁作业收益） | `(operator_id, target_milestone)` |

## 后续离线实现清单

1. 扩展活动状态模型：区分 `event_kind`（`sidestory_first_run` / `sidestory_rerun` / `vignette`）、`stage_kind`、`prior_cleared_3star` 与 `rerun_mission_cleared`。
2. 扩展日历/调度输出：为 `sidestory_*`、`vignette` 挂接商店兑换提醒窗口；为 `vignette` 跳过日常切图并生成 `story_collection_unlock` 待办。
3. 新增 `annihilation_maps` 跟踪与通知去重。
4. 为以上 4 类规则补齐确定性离线测试（覆盖首开含 TR/剧情、复刻补首通+重打普通+EX-8 突袭、故事集不切图+解锁提醒、新剿灭图出图与领奖去重）。
