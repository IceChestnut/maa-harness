# ADR-003 · 直接接收 MaaCore 回调并独立核验结算

**已采纳** · 2026-12-16 归档 · 真实执行待验证

## 背景

安全切换日常需要确认本次作业、对应关卡和三星结算。已核对的 maa-cli v0.7.8 会忽略 `SubTaskCompleted`，MaaCore v6.23.4 的单文件 Copilot 默认也可能在结算前结束。详见[接口调研及一手来源](../maa-backend.md)。

## 决策

预定由独立 Worker 加载 MaaCore，按一次尝试一个 `copilot_list` 条目接收原始回调。优先验证官方仓库中的 [Rust 绑定](https://github.com/MaaAssistantArknights/maa-cli/tree/v0.7.8/crates/maa-core)。先用离线事件验证判据，将普通关三星候选与未知结果区分开，再验证实机样本。

Harness 必须核对实例、任务、作业和关卡身份。任务链结束、进程退出码和模型文字都不能单独作为三星证明。证据不足时保持未确认，不能猜测二星或理智不足。

## 备选与代价

解析 maa-cli 输出可减少原生依赖管理，但无法稳定获得上述完成事件。进程内绑定可减少进程通信成本，却会让原生崩溃连带中止调度。Worker 增加打包与生命周期管理成本，接入前还需核对运行库、资源版本与许可证兼容性。

## 影响

`Fight.stone = 0` 适用于 Fight。Copilot 的 `use_sanity_potion` 只管理理智药。按现行要求，未能显式保证禁碎石时，真实 Copilot 入口保持关闭。即便取得三星候选，也不能直接修改配置。[M2 验收条件](../specs/m2-maacore.md)分别覆盖这些风险。
