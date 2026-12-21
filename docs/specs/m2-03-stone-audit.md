# M2-03 · Copilot 禁碎石可达性审计（MaaCore v6.23.4）

**草稿** · 2026-12-20 · 审计对象：MaaCore `v6.23.4`（tag）与其 `resource/tasks/tasks.json`；参考 maa-cli `v0.7.8`

## 结论

**仍没有可审计的底层「显式禁用」保障，Copilot 入口保持关闭。**

- `CopilotTask::set_params` 没有 `stone` / `use_stone` 参数；可传的只有 `use_sanity_potion`、`formation` 等（[CopilotTask.cpp:71](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Task/Interface/CopilotTask.cpp#L71)）。v6.23.5 与 dev-v2 的同一文件也没有该参数。
- Copilot 子任务里，**唯一**能走到碎石确认任务的是 `m_medicine_task_ptr`，它只在 `use_sanity_potion=true` 时启用（[CopilotTask.cpp:200](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Task/Interface/CopilotTask.cpp#L200)），任务列表为 `BattleStartPre@UseMedicine`、`BattleStartPre@BattleQuickFormation`（[CopilotTask.cpp:37](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Task/Interface/CopilotTask.cpp#L37)）。
- 按资源数据，`StoneConfirm` 的 `maxTimes` 为 **0**（[tasks.json:1591](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/resource/tasks/tasks.json#L1591)），前缀任务继承该值，`ProcessTask::run_task` 在 `exec_times >= max_times` 时直接 `Runout` → `exceededNext: CloseStonePage`，**不会点击确认**。但这是资源字段的默认值，不是显式开关；资源更新改掉 `maxTimes` 就可能失效。
- `MedicineConfirm` 与 `StoneConfirm` **共用同一模板** `MedicineConfirm.png`、同一 ROI `[1000,500,200,150]`（[tasks.json:1511](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/resource/tasks/tasks.json#L1511)），存在模板误判风险；上游 issue #18155 属于这类现象（最后被判定为升级回满，不是真的碎石），说明该路径值得盯。

## 可达路径（静态）

1. `CopilotTask` 构造的 ProcessTask 子任务（[CopilotTask.cpp:30-60](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Task/Interface/CopilotTask.cpp#L30-L60)）：`BattleStartPre` → `m_medicine_task_ptr`（`BattleStartPre@UseMedicine` / `BattleStartPre@BattleQuickFormation`）→ `BattleStartAll` → `SkipForbiddenOperConfirm` → `BattleProcessTask` → `Copilot@WaitUntilEndOfAction`。
2. 前缀任务 `next` 会按前缀展开（`TaskData::append_prefix`，[TaskData.cpp:1013](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Config/TaskData.cpp#L1013)）：
   `BattleStartPre@UseMedicine`（base `UseMedicine.next = [StartButton1, OfflineConfirm, CloseStonePage]`）→ `BattleStartPre@StartButton1` → `BattleStartPre@UseStone` → `BattleStartPre@StoneConfirm`。
3. `BattleStartPre@StoneConfirm` 无独立 JSON 定义，由 base `StoneConfirm` 生成；`maxTimes` 继承 0（`generate_task_info` 的 `ASST_TASKDATA_GET_VALUE_OR("maxTimes", max_times)`，[TaskData.cpp:527](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Config/TaskData.cpp#L527)）。`ProcessTask::calc_time_limit` 按 `BattleStartPre@StoneConfirm` → `StoneConfirm` 逐级剥前缀查找（[ProcessTask.cpp:501](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Task/ProcessTask.cpp#L501)）；Copilot 未对 `StoneConfirm` 调用 `set_times_limit`。
4. `ProcessTask::run_task` 在 `exec_times(0) >= max_times(0)` 且 `Pre` 时 `Runout`（[ProcessTask.cpp:359](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Task/ProcessTask.cpp#L359)），转到 `exceededNext` = `BattleStartPre@CloseStonePage`。
5. `grep -rn "StoneConfirm\|UseStone\|NoStone" src/MaaCore` 只命中 Fight 相关：`FightTask.cpp`、`FightTimesTaskPlugin.cpp`、`DrGrandetTaskPlugin.cpp`、`MedicineCounterTaskPlugin.cpp`、`SideStoryReopenTask.cpp`、`StageDropsTaskPlugin.cpp`。Copilot 的 `BattleStartAll` / `BattleStart` / `BattleProcessTask` 不引用这些任务。
6. 对照：`FightTask` 用 `set_times_limit("StoneConfirm", stone)` 显式控制（[FightTask.cpp:173](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Task/Interface/FightTask.cpp#L173)），默认 `stone=0`；这是 Fight 的显式开关，Copilot 没有对应物。

## 为什么这还不算「底层禁用」

- 规范要求「仅靠提示词、理智药参数或未支持的字段都不合格」「获得可审计的底层禁用保障后，才允许受控实机尝试」（[m2-maacore.md](m2-maacore.md)）。
- 目前的「不会点」依赖资源里的 `maxTimes: 0` 与继承规则，不是调用方可断言、可测试的显式约束；资源更新、模板歧义（`MedicineConfirm` 同一模板）都可能改变结果。
- 还需要真实样本：三星、非三星、理智不足、中断，复核 V1–V4。

## 推进候选

| 方案 | 做法 | 评价 |
| --- | --- | --- |
| A. MaaCore 补丁（首选） | 给 `CopilotTask` 加 `stone`（或 `use_stone`，默认 0/false）参数；`set_params` 对 `m_medicine_task_ptr` 等 Copilot 的 ProcessTask 调 `set_times_limit("StoneConfirm", 0)`（会匹配到 `BattleStartPre@StoneConfirm`）与 `set_times_limit("UseStone", 0)`；>0 拒绝。向上游提 issue/PR，或 fork 固定 commit 自建 dylib + checksum | 显式、可测试；需要上游或自维护构建 |
| B. 资源层 guard | 利用 `AsstLoadResource` 可重复调用（[AsstCaller.cpp:55](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/AsstCaller.cpp#L55)；maa-cli 按 base→global→platform_diff→user 逐层加载）和 `TaskData::lazy_parse` 的同名任务字段覆盖（[TaskData.cpp:70](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Config/TaskData.cpp#L70)，带 `baseTask` 则整体替换），最后加载一层把 `UseStone`/`StoneConfirm` 改成不点击/终止 | 快、不改 C++；依赖任务名与 schema，资源更新需维护 |
| C. 运行时守卫 | 监听原始回调，`SubTaskStart.details.task` 以 `StoneConfirm`/`UseStone` 结尾就 `AsstStop`；或截图 OCR 到「使用至纯源石」弹窗立刻停 | 只能纵深防御，事后止损，不能作为验收依据 |

**已选 A：fork maa-core。** 上游自动同步的 GitHub Actions 模板与设置说明见 [`ci/maa-core-fork/`](../../ci/maa-core-fork/README.md)（`upstream-sync.yml`：每天拉 upstream 最新 `v*` tag → 合并 `stone-guard` → 开 PR → 自动合并；冲突则开 issue）。

2026-12-20 已配置：fork `IceChestnut/MaaAssistantArknights`，`stone-guard` 分支从 `v6.23.4` 起步并设为默认分支，`.github/workflows/upstream-sync.yml` 已提交（workflow_dispatch 跑通），`SYNC_TOKEN` 已设；首次同步把 `v6.23.5` 经 PR #1 合入 `stone-guard`。下一步：把 Copilot 的 `stone` 参数补丁提交到 `stone-guard`。

2026-12-20 已提交 `stone-guard` 的 Copilot 补丁 commit `6ee63e2`：`CopilotTask::set_params` 新增 `stone`（默认 0，负数拒绝），并对所有 ProcessTask 子任务 `set_times_limit("StoneConfirm", stone)` / `set_times_limit("UseStone", stone)`（前缀任务靠 `calc_time_limit` 后缀匹配生效）；`docs/zh-cn/protocol/integration.md` 补字段。补丁文件见 `ci/maa-core-fork/stone-guard.patch`。尚未实机验证。

2026-12-20 编译验证：上游 `Unit Tests` workflow 自 2026-04-10 后没再运行（且 v6.23.5 无 `unit_test/`，照它跑 selector 会 FileNotFound）；活跃 CI 是 `Release Pipeline` (`ci.yml`，累计 4279 次)。已 workflow_dispatch 到 `stone-guard`（run `50644627289`）：meta 成功，Android aarch64/x86_64、Ubuntu aarch64/x86_64、Windows arm64/x64 六个构建 **success** → 补丁可编译；两个 macOS Core 构建 15:35:34 起 15 分钟无 runner 被 cancelled（无日志，非编译错误，已 rerun failed）。

## 已落地的输入闸门（maa-mcp）

2026-12-20 在拿到 A/B 的保障之前，先挡住客户端入口（`crates/maa-mcp/src/server.rs` 的 `apply_task_guards`）。**2026-12-21 M2-03 验收后已放开默认门禁。**

- **已放开：`ServerConfig.allow_copilot` 默认 `true`，CLI `Options` 默认同；Copilot 族不再需要 `--allow-copilot`（该 flag 兼容保留）。显式 `allow_copilot=false` 仍可恢复拒绝闸门。** 2026-12-20 验收前默认 `false`：任务类型名含 `copilot`（不区分大小写）直接 `INVALID_PARAMS` 拒绝。
- `Fight` 的 `stone` 强制为整数 `0`（缺省/`null` 时写入 `{"stone":0}`）；传非 0 值直接 `INVALID_PARAMS`，不静默改写。
- 测试：`crates/maa-mcp/tests/mcp.rs::m2_03_copilot_allowed_by_default_and_gate_can_still_be_closed`。

## 待做

- 底层显式禁用已按 A 落地（fork 的 `stone-guard`），待编译与真实设备受控验证。
- 真实设备受控验证：把理智花到不足（不碎石），用 `use_sanity_potion=true` 跑 Copilot 到「理智不足」弹窗；检查原始回调没有 `StoneConfirm` 的 `SubTaskStart`（或只有 `ExceededLimit`），截图确认弹窗未被确认，源石数量前后不变；采集四类样本复核 V1–V4。
- 全部通过后更新 [m2-maacore.md](m2-maacore.md) 的 M2-03 证据，再解禁 `allow_copilot`。


2026-12-21 本机 macOS arm64 构建（在 NAS 工作区 `.work/maa-core`，避免占本地盘）：`stone-guard` `6ee63e2` + cmake preset `macos-publish-arm64` + MaaDeps v2.15.2 + AppleClang 21 + CMake 4.4.3 + ninja 1.13.2，`MAA_HASH_VERSION=stone-guard-6ee63e2`；`install/libMaaCore.dylib` 10,912,752 字节，SHA-256 `38a426839f502c23b1f9f4b1a7f9a7e6585fff62e021559f65371eefed3fbbde`。用 maa-mcp 加载该 dylib + 旧 resource：`loading_state: ready`、`core_version: stone-guard-6ee63e2`（`AsstLoadResource` 返回 1）。补丁的 `CopilotTask.cpp` 编译无错。

## 实机验收结论（2026-12-21）

四类真实样本（三星候选、1-1 非三星二星、理智不足、中断）已补齐并通过 [m2-03-validation.md](m2-03-validation.md)：全部样本无 `StoneConfirm`/`UseStone` 的 `SubTaskStart`，源石 87 前后不变；只有三星候选为 `candidate_3star`，其余均 `unconfirmed`。**M2-03 已验收**；2026-12-21 已放开 `allow_copilot` 默认门禁。
