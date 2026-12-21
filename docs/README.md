# 开发进度

更新于 2026-12-21 · **M2-03、P-08a、P-07f 已验收** · **P-08 / P-08a 离线与管理控制台能力已全部实现**（含 `maa-tool` 自动重启、`maa-mcp` 只读/受控写 `/admin/*` 与内嵌 HTML 面板、`P8-13` `verify_job_events`）。剩余为 handoff §6 环境验收。

从这里查看进度和下一步。操作命令见[项目首页](../README.md)，长期目标见[产品规格](specs/product.md)。[最初的技术规格](../README.txt)保留立项时的需求，后续变更由下方决策记录和分阶段验收表说明。

## 里程碑

| 编号 | 状态 | 完成条件 | 证据或当前缺口 |
| --- | --- | --- | --- |
| M0 工程基础 | 已验收 | 不在开发机编译也能获取 Windows、两种 macOS 构建及摘要 | [构建记录](https://github.com/IceChestnut/maa-harness/actions/runs/49548287283) · [ADR-004](decisions/004-cloud-builds.md) |
| M1 离线演练 | 已验收 | 五个工具跑通两关，能换作业、暂停、恢复和熔断，TUI 可逐步检查 | [验收表](specs/m1-offline.md) · [18 项测试所在提交](https://github.com/IceChestnut/maa-harness/commit/deeb9b56e29158845da0396f323a9eca0a1ddffc) · [正式 CI](https://github.com/IceChestnut/maa-harness/actions/runs/49563839285) |
| M2 执行与验收 | 进行中 | 能关联本次作业的真实回调、证明资源安全并可恢复地更新日常 | [分项规格](specs/m2-maacore.md) · 真实推图受禁碎石条件阻塞 |
| M3 MCP（可选） | 未排期 | 如需跨进程复用工具，经 MCP 重跑 M1 场景并比较结果 | 先确认调用方与协议需求 |
| M4 离线评测 | 待办 | 对固定数据集批量回放，比较通过率、耗时和 Token 消耗 | 现有 JSONL 记录可供分析，尚无批量评测命令 |

## 当前工作

| 编号 | 状态 | 验收结果或下一项可验证的结果 |
| --- | --- | --- |
| M2-01 | 已验收 | [V1–V5 合成回放](../tests/copilot.rs)区分普通关三星候选与证据不足，不写游戏状态。[开发分支测试与 Clippy](https://github.com/IceChestnut/maa-harness/actions/runs/49595595996)通过 |
| M2-02a | 已验收 | [W1–W5 子进程测试](../tests/worker.rs)和[协议边界测试](../src/worker.rs)通过，[开发分支记录](https://github.com/IceChestnut/maa-harness/actions/runs/49599342054) |
| M2-02b | 进行中 | 真实库 v6.23.4 加载、资源、PlayCover 连接、截图及单个 StartUp 开始唤醒通过（2026-12-20）；回调转发 28 条已核；失败路径（缺库/资源加载失败/连接超时/启动失败）mock 覆盖；真实 Copilot 作业仍受 M2-03 门禁阻塞；普通日常链路可独立验证 |
| M2-03 | 已验收 | 固定版本的 Copilot 具备可验证的禁碎石保障（fork `stone-guard-6ee63e2` 的 stone 参数 + `set_times_limit`）；[禁碎石可达性审计](specs/m2-03-stone-audit.md) 与 maa-mcp 输入闸门已落地；[实机验证记录](specs/m2-03-validation.md)：2026-12-21 四类样本齐全——三星候选（`candidate_3star`）、1-1 非三星二星（用户撤干员，`unconfirmed`）、理智不足（无 StoneConfirm、源石 87 不变、弹窗未确认）、中断（cancel 后 `TaskChainStopped`，`unconfirmed`）；默认门禁已放开（`allow_copilot` 默认 true） |
| M2-04a | 已验收 | [C1–C5 临时文件测试](../src/switch.rs)与[回滚续跑测试](../tests/switch.rs)通过，演练确认回滚后无需重打 |
| M2-04b | 待办 | 明确真实配置归属、实际生效的任务、代理与导航条件 |
| M2-05a | 已验收 | [B1–B7](specs/m2-box.md) 覆盖整队匹配、排序、历史排除和单人养成试算。[343 种组合](../tests/matching.rs)与穷举结果一致，[修改练度](../tests/box_report.rs)后新增作业与报告一致 |
| M2-05b | 待办 | 完成真实活动、Box、作业站适配和受控的真实环境验收 |
| P-06 | 已验收 | [R1–R7](specs/reserves.md) 覆盖六星精二 20 级备料、作业优先级、芯片合成和跨活动选关。[计算测试](../tests/reserves.rs)与[只读命令测试](../tests/farm_cli.rs)通过 |
| P-07a | 已验收 | [T1–T7](specs/virtual-clock.md) 可注入时钟、跨日事件顺序和 30 天确定性回放。[离线测试](https://github.com/IceChestnut/maa-harness/actions/runs/49751691886)通过 |
| P-07b | 已验收 | [S1–S6](specs/sanity.md) 理智自然恢复、满理智时长和显式消耗、掉落增量。[逐分钟对照](../src/timeline/sanity.rs)和[整周结余检查](../tests/sanity.rs)通过 |
| P-07c | 已验收 | [K1–K8](specs/calendar.md) 自动生成每日刷新、活动边界与芯片排班。[新旧样本对照及界面测试](https://github.com/IceChestnut/maa-harness/actions/runs/49830596813)通过 |
| P-07d | 已验收 | [D1–D6](specs/multiday.md) 将材料缺口与每日上线建议关联。[跨日进度、补齐与重新缺货](../tests/agenda.rs)及 [TUI 任务页](../src/tui/history.rs)通过离线验证 |
| P-07e | 已验收 | [E1–E7](specs/wake.md) 覆盖理智、基建、固定时刻兜底、跨午夜与信息时效。[4,320 种窗口投影对照](../src/timeline/wake.rs)与[回放一致性验证](../tests/wake_cli.rs)通过 |
| P-07f | 已验收 | [F1–F8](specs/evaluation.md) 比较固定与动态上线的资源消耗、满理智时长、基建超期和目标达成。[10 项评测测试](../tests/evaluation.rs)通过（`aff1e36` CI 测试全绿） |
| P-08 | 进行中 | [设计稿](specs/maa-mcp.md) 与 [ADR-013](decisions/013-maa-mcp-daemon.md) 已归档；`crates/maa-tool` 核心（设备状态、独占租约、job/幂等/事件、fake backend）已实现并通过测试，2026-12-20 加固核心契约；`crates/maa-mcp` 首版 Streamable HTTP daemon 已落地（含 PlayCover `maa_start_game`，依赖 `maa-tool`，可切 MaaCoreBackend）；MaaCore 原生薄封装已落地并完成 PlayCover 只读与 StartUp 真机验证；`maa-mcp` 内建资源安装/更新/校验（installer.rs，本地 fixture 测试）；loading 状态、心跳/重连与 Restarting 已补 |
| P-08a | 已验收 | [管理与诊断端点规格](specs/maa-mcp-admin.md)：第一至三阶段 `/healthz`、`/admin` 内嵌 HTML 控制台、只读诊断与独立 `--admin-write-token` 受控写操作已全部实现；[Mac 实机验收记录](specs/maa-mcp-admin-validation.md) 通过，Rust CI 全绿 |
| P-09 | 已验收（离线） | [活动与周期任务规则](specs/activity-rules.md)：[规则模型](../src/rules.rs)、[静默循环检测](../src/stall.rs)、[企鹅物流快照排序](../src/penguin.rs)、[真实回调解析与桥接](../src/callbacks.rs)（`DepotInfo`/`OperBoxInfo`/`StageDrops`）、[规则测试](../tests/rules.rs) 与 [回调解析测试](../tests/callbacks.rs) 已落地 |

**下一步** `main` 的 **`Rust CI`（含 `cargo audit` 与三平台打包）已全绿**。M2-03 已验收并已放开默认 `allow_copilot` 门禁（[记录](specs/m2-03-validation.md)）。按 [Mac 真机验证与收尾交接文档](handoff-mac.md) §6 推进：① 资源更新检查（v6.23.5 仍需 maskRange workaround）；② 日常链整链串联已通过（2026-12-22 `job-2`，[记录](specs/daily-flow-validation.md)），`DepotInfo`/`OperBoxInfo`/`StageDrops` 真实回调解析器已落地（`src/callbacks.rs`）；③ `maa-mcp install / update --check / verify --deep` 已通过（[记录](specs/installer-validation.md)）；④ 剩余长跑 soak 与 PlayCover 失焦/静默死循环防护。

## 决策索引

| 编号 | 已采用的决策 | 影响 |
| --- | --- | --- |
| [ADR-001](decisions/001-independent-harness.md) | 独立实现 Harness，Hermes 仅作可选通知渠道 | 调度、状态、策略和安全检查由本项目掌握 |
| [ADR-002](decisions/002-rust-terminal.md) | Rust CLI 与 Ratatui 共用单步循环 | 两种入口的执行规则一致，存档互不影响 |
| [ADR-003](decisions/003-maacore-evidence.md) | 选择 MaaCore 原始回调，按证据验收 | 真实运行仍需解决禁碎石和实机验证 |
| [ADR-004](decisions/004-cloud-builds.md) | GitHub 托管构建，区分交叉编译与原生验收 | 低磁盘开发机可直接下载产物 |
| [ADR-005](decisions/005-offline-boundaries.md) | 用隔离的模拟进程和临时配置验证边界 | 回放候选不能授权配置写入 |
| [ADR-006](decisions/006-box-matching.md) | 用整队匹配和单人试算评估作业 | 明确区分缺失、未知与可用替代者 |
| [ADR-007](decisions/007-reserve-planning.md) | 按目标储备、分时段选关 | 活动结束后先查芯片缺口，实际培养独立确认 |
| [ADR-008](decisions/008-virtual-clock.md) | 将业务时间与真实耗时分开 | 离线推进时间不会改变 Worker 超时与界面刷新 |
| [ADR-009](decisions/009-game-calendar.md) | 按游戏日及活动窗口生成事件 | 日历与维护状态、可代理条件共同限制选关 |
| [ADR-010](decisions/010-resource-agenda.md) | 按材料缺口跟踪跨日任务 | 建议次数不算实际进度 |
| [ADR-011](decisions/011-wake-policy.md) | 分离唤醒建议与实际调度 | 回放只用当时已知的信号，不改变实际执行时间 |
| [ADR-012](decisions/012-offline-comparison.md) | 用独立模拟状态比较上线策略 | 两组共用外部条件，由各自的实际模拟行动改变库存 |
| [ADR-013](decisions/013-maa-mcp-daemon.md) | 用常驻 HTTP MCP daemon 共享 MaaCore | 状态与设备归 daemon；异步 job；底层库 maa-tool；harness 暂不改 |
| [ADR-014](decisions/014-maa-core-ffi.md) | 自写 MaaCore C API 薄封装 | libloading 运行时加载；不引入 maa-cli 的 AGPL Rust 绑定 |

## 怎样更新

1. 开工前先给工作项分配稳定编号，在对应规格里写清输入、输出、失败行为和验收方法。
2. 工作项使用「待办、进行中、受阻、已验收」四种状态。受阻时记录解除条件，已验收时链接测试、提交或运行记录，并注明验证环境。
3. 变更架构时添加递增编号的 ADR，在旧记录标明替代关系。日常状态只在本页维护，规格描述行为与验收，避免几处进度互相矛盾。
4. 每次交付同步更新本页的下一步。提交号或 CI 链接尚未生成时，可先引用同次提交里的测试文件。
