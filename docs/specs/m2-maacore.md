# M2 · MaaCore 接入与执行验收

目标是让真实工具提供可追溯的结算结果，并且在任何证据不足的情况下保留原日常配置。进度维护在[工作表](../README.md)。接口选择与版本依据见 [ADR-003](../decisions/003-maacore-evidence.md)。

## M2-01 · 离线核验一次普通关尝试

**范围**　新增只读命令 `maa-harness verify-copilot <FILE>`。读取一份 UTF-8 JSON 文件并输出一行 JSON。输入是 Harness 定义的单次尝试记录，使用合成样本。它与 M1 的工具调用轨迹不同，也不能直接当作 MaaCore 原始日志。

**输入**

- `expected` 由调用方给出 `instance_id`、正整数 `task_id`、`stage_name` 和 `file_name`。实例 ID 由采集端分配，关卡标识和文件名使用回调原值。
- `events` 按采集顺序排列，每项包括 `instance_id`、回调名称 `kind` 和回调对象 `payload`。要求预先按尝试分流，同一文件内所有事件都必须匹配实例、`payload.taskid` 和 `payload.taskchain = Copilot`。
- 只接受单份普通关作业。未知扩展字段可以保留，但不能替代必要字段。

| 顺序 | 必须观察到的事件 | 核验内容 |
| --- | --- | --- |
| 1 | `TaskChainStart` | 本次任务开始 |
| 2 | `SubTaskExtraInfo` | `what = CopilotListLoadTaskFileSuccess`，且 `details.stage_name` 与 `details.file_name` 均与预期一致 |
| 3 | `SubTaskCompleted` | `subtask = ProcessTask` 且 `details.task = StageDrops-Stars-3` |
| 4 | `TaskChainCompleted` | 本次任务正常结束，后面没有其他事件 |

**输出与验收**

| 编号 | 样本 | 输出 |
| --- | --- | --- |
| V1 | 顺序和身份均匹配，允许中间穿插普通进度消息 | `candidate_3star`，退出 0 |
| V2 | 仅任务完成、缺少任一必要事件、星级乱序、重复装载或回调截断 | `unconfirmed`，退出 3 |
| V3 | 实例、任务、任务链、作业文件或关卡不一致 | `unconfirmed`，退出 3 |
| V4 | 突袭星级、其他冲突星级、停止、报错或完成后追加事件 | `unconfirmed`，退出 3 |
| V5 | 文件不可读、非法 JSON、缺失必要结构或空身份 | 报错并退出 1，命令参数错误退出 2 |

返回候选或未确认时需给出可诊断的原因。无论结果如何，命令都不得联网、启动 MaaCore、写入活动存档或改变日常配置。保守拒绝会漏掉部分有效记录，后续须用真实样本确认哪些中间事件可以安全放行。

### 复验 M2-01

在仓库根目录用[两个合成样本](../../examples/copilot)复现。下面假设可执行文件在当前目录。

```sh
./maa-harness verify-copilot examples/copilot/normal.json
./maa-harness verify-copilot examples/copilot/missing-stars.json
```

第一条应返回 `{"evidence":"candidate_3star","reason":"matched_sequence"}`。第二条应返回 `{"evidence":"unconfirmed","reason":"missing_stars","event_number":3}`。事件编号从 1 开始，表示判定失败的位置。文件结束仍缺少后续事件时，原因是 `incomplete_sequence`，没有对应事件编号。

[核验器](../../src/copilot.rs)限制单个文件最大为 8 MiB。必要的外层字段缺失或类型错误为输入错误。已识别的装载事件若没有匹配的关卡和文件，按证据不足处理。未知回调类型也会阻止通过。当前不处理突袭关、多作业批次、M1 JSONL、截图或原始设备日志。

[验收测试](../../tests/copilot.rs)的名称前缀与 V1–V5 对应。在装有工具链的环境执行 `cargo test --locked --test copilot`，或查看托管工作流的测试结果。

## M2-02 至 M2-05 · 实机前后的验证顺序

| 编号 | 工作与完成条件 | 失败行为 |
| --- | --- | --- |
| M2-02 | 独立 Worker 报告库与资源版本。验证缺库、加载失败、回调转发、超时和退出。先使用模拟事件源，实机加载单独验收 | 主进程存活，保留存档，不自动重放未确认的执行 |
| M2-03 | 固定版本并验证真实 Copilot 不可能消费源石。获得可审计的底层禁用保障后，才允许受控实机尝试，采集脱敏的三星、非三星、理智不足和中断样本复核 V1–V4 | 仅靠提示词、理智药参数或未支持的字段都不合格。无法证明时保持停用 |
| M2-04 | 确认实际使用的配置文件和唯一目标任务。仅对已验收的三星、可代理、可导航关卡执行切换，先备份、验证结构、原子替换并回读。用临时目录注入写入失败 | 保留或恢复原文件，验证备份可用，不标记切换成功 |
| M2-05 | 真实活动与作业站适配器按 Box 筛选，区分未知练度。前述条件全部通过后再做一次真实任务验收 | 缺少可信数据时保留原计划并说明原因 |

M2-01 可以独立验证。M2-02 的模拟部分和 M2-04 的临时文件测试可在 M2-03 受阻时推进。程序不能通过回放合成样本解锁实机能力。
