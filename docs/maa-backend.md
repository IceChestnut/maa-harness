# MAA 推图与日常切换的接口选择

2026-12-15 核对 [maa-cli v0.7.8](https://github.com/MaaAssistantArknights/maa-cli/releases/tag/v0.7.8) 和 [MaaAssistantArknights v6.23.4](https://github.com/MaaAssistantArknights/MaaAssistantArknights/releases/tag/v6.23.4) 的源码及随版资源。未在模拟器上实测。

**建议用独立子进程调用 MaaCore，保留 maa-cli 做诊断和运行既有日常。** [C 接口](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/include/AsstCaller.h#L53-L85) 的 `AsstCreateEx` 可注册原始消息回调，`AsstAppendTask` 返回任务 ID，便于按次记录和核验。按 [README §5.2](../README.txt) 的原文，当前版本缺少 Copilot 显式禁碎石开关，真实推图应保持关闭。更换调用方式也无法补上该开关。

## 禁碎石的边界

- **Fight** 接受 `stone`，表示允许使用的源石数量上限。将最终参数固定为整数 `0`，Core 会把该上限应用到 `StoneConfirm`。[协议](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/docs/zh-cn/protocol/integration.md#L182-L187) · [实现](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Task/Interface/FightTask.cpp#L169-L187)
- **Copilot** 的 [CLI 参数](https://github.com/MaaAssistantArknights/maa-cli/blob/v0.7.8/crates/maa-cli/src/run/preset/copilot.rs#L79-L136) 和 [Core 协议](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/docs/zh-cn/protocol/integration.md#L1192-L1291) 均无对应开关。`use_sanity_potion=false` 只控制理智药。CLI 会合并默认配置，漏传开关仍可能继承 `true`。[配置合并](https://github.com/MaaAssistantArknights/maa-cli/blob/v0.7.8/crates/maa-cli/src/run/preset/copilot.rs#L204-L254) · [用药控制](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Task/Interface/CopilotTask.cpp#L198-L205)
- Harness 应拒绝非法参数，且不能靠追加未受支持的 `stone: 0` 或 `use_stone: false` 通过检查。CLI 明示不会全面校验自定义参数。[自定义任务说明](https://github.com/MaaAssistantArknights/maa-cli/blob/v0.7.8/crates/maa-cli/docs/zh-CN/config.md#L11-L26)

## 如何取得三星证据

1. **区分调用模式。** `maa copilot <作业绝对路径或 maa://编号> --formation --batch` 在单关普通模式下生成 `filename`，Core 关闭等待战斗结束。建议通过 Core 每次传仅一项的 `copilot_list`，省略顶层 `filename`，使用已校验的本地文件和 `is_raid=false`。列表模式才启用带三星检查的 `Copilot@WaitUntilEndOfAction`。[CLI 分支](https://github.com/MaaAssistantArknights/maa-cli/blob/v0.7.8/crates/maa-cli/src/run/preset/copilot.rs#L224-L272) · [Core 分支](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Task/Interface/CopilotTask.cpp#L96-L152) · [结算检查](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Task/Interface/CopilotTask.cpp#L230-L246)
2. **绑定本次尝试。** 对同一实例、任务 ID 和 `taskchain=Copilot`，核对 `CopilotListLoadTaskFileSuccess` 的作业文件及关卡标识。该消息发在导航之前，仅证明装载了作业。[列表插件](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Task/Miscellaneous/MultiCopilotTaskPlugin.cpp#L43-L71) · [回调字段](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/docs/zh-cn/protocol/callback-schema.md#L259-L317)
3. **核对完成事件。** 普通关候选证据为 `SubTaskCompleted`、`subtask=ProcessTask`、`details.task=StageDrops-Stars-3`，随后同一任务链正常完成。Core 对外去掉最后一个 `@` 及此前的前缀。资源另有 `StageDrops-Stars-Adverse` 分支，普通关不要混用。该判据依赖资源版本，应经真实回调回放验证。缺失或冲突时保留未确认状态，禁止切换日常，不能据此推断二星或理智不足。[资源](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/resource/tasks/tasks.json#L5533-L5566) · [事件发送](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Task/ProcessTask.cpp#L374-L432) · [前缀处理](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Task/AbstractTask.cpp#L141-L151)

[协议中的 `StageDrops.details.stars`](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/docs/zh-cn/protocol/callback-schema.md#L448-L460) 来自针对 [Fight 结算的插件](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/src/MaaCore/Task/Fight/StageDropsTaskPlugin.cpp#L21-L39)，不能假定 Copilot 也会发出。CLI 默认向 stderr 输出 Warn 级日志，Trace 会打印部分未知消息，但直接丢弃 `SubTaskCompleted`，处理 `StageDrops` 时只汇总掉落。没有发现通用的原始回调导出选项。退出码和 `Copilot Completed` 都不足以确认三星。[日志说明](https://github.com/MaaAssistantArknights/maa-cli/blob/v0.7.8/crates/maa-cli/docs/zh-CN/usage.md#L74-L92) · [CLI 回调实现](https://github.com/MaaAssistantArknights/maa-cli/blob/v0.7.8/crates/maa-cli/src/run/callback/mod.rs#L303-L364) · [运行选项](https://github.com/MaaAssistantArknights/maa-cli/blob/v0.7.8/crates/maa-cli/src/run/mod.rs#L32-L93)

## Windows 与日常配置

- Windows 可用 `winget install maa-cli`，命令名为 `maa-cli`。另需安装匹配架构的 VC++ 运行库、MaaCore 和资源，显式配置模拟器的 `adb_path` 与 `address`，避免连到其他设备。[安装](https://github.com/MaaAssistantArknights/maa-cli/blob/v0.7.8/crates/maa-cli/docs/zh-CN/install.md#L44-L56) · [依赖](https://github.com/MaaAssistantArknights/maa-cli/blob/v0.7.8/crates/maa-cli/docs/zh-CN/install.md#L146-L160) · [命令名](https://github.com/MaaAssistantArknights/maa-cli/blob/v0.7.8/crates/maa-cli/docs/zh-CN/usage.md#L1-L9) · [连接](https://github.com/MaaAssistantArknights/maa-cli/blob/v0.7.8/crates/maa-cli/docs/zh-CN/config.md#L307-L318)
- 若计划任务运行 `maa-cli run daily`，可将 `maa-cli dir config` 所示目录下的 `tasks/daily.json` 作为明确管理的目标。先备份、验证唯一的 `Fight` 和实际生效的 `params.stage`、`params.stone`，再原子替换。遇到条件变体或同名不同格式文件时先消除歧义。此方案只覆盖该 CLI 任务。[文件结构](https://github.com/MaaAssistantArknights/maa-cli/blob/v0.7.8/crates/maa-cli/docs/zh-CN/config.md#L3-L26) · [条件变体](https://github.com/MaaAssistantArknights/maa-cli/blob/v0.7.8/crates/maa-cli/docs/zh-CN/config.md#L63-L80) · [运行方式](https://github.com/MaaAssistantArknights/maa-cli/blob/v0.7.8/crates/maa-cli/docs/zh-CN/usage.md#L70-L72)
- 三星之外还要确认关卡能被 `Fight` 导航。该版本文档列出当期 SS 活动后三关，并要求加载活动导航资源。应检查 [StageActivityV2](https://api.maa.plus/MaaAssistantArknights/api/gui/StageActivityV2.json) 中本服当前支持的关卡，避免直接采用示例 `EX-8`。[导航范围](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.23.4/docs/zh-cn/protocol/integration.md#L143-L160)

## 后续设计

基于以上接口边界，[ADR-013](decisions/013-maa-core-mcp-daemon.md) 与 [P-08 规格](specs/maa-core-mcp.md) 记录了以常驻 HTTP MCP daemon 共享 MaaCore 的设计（尚未实现）。
