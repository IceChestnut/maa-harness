# MAA Harness

[![Rust CI](https://github.com/IceChestnut/maa-harness/actions/workflows/ci.yml/badge.svg)](https://github.com/IceChestnut/maa-harness/actions/workflows/ci.yml)

以《明日方舟》为例，用 Rust 实现一个可独立运行的 Agent Harness。可以在终端中观察策略如何选择工具、执行检查、处理失败和恢复进度。

[开发进度与 ADR 索引](docs/README.md) · [产品规格](docs/specs/product.md) · [策略评测](docs/specs/evaluation.md) · [唤醒建议](docs/specs/wake.md) · [多日计划](docs/specs/multiday.md) · [多日回放](docs/specs/virtual-clock.md) · [备料与选关](docs/specs/reserves.md)

**M1 · 离线演练** 已实现两关推图、换作业重试、三星验收、模拟日常切换和可选的模型决策。五个工具仅操作模拟数据，不启动游戏、不运行 MaaCore、不发送通知、不修改真实日常配置。默认无需模型、网络、Hermes 或模拟器。

**M2 · 离线验证** 可匹配干员与作业、分析养成收益、核验合成结算记录、复现子进程故障和演练配置回滚。当前程序不提供真实游戏执行入口。

## 直接下载

打开 [Rust CI](https://github.com/IceChestnut/maa-harness/actions/workflows/ci.yml)，选择最近一次成功的 `main` 构建，在 **Artifacts** 中按平台下载。需要登录 GitHub。构建产物保留 14 天。

| 平台 | 文件 |
| --- | --- |
| macOS · Apple Silicon | `maa-harness-macos-arm64.tar.gz` |
| macOS · Intel | `maa-harness-macos-x64.tar.gz` |
| Windows · x64 | `maa-harness-windows-x64.zip` |

同一构建的 `SHA256SUMS` 文件列出三个压缩包的校验值。解压后，在对应目录运行 `./maa-harness --version`（macOS）或 `.\maa-harness.exe --version`（Windows PowerShell）。这些是未签名的开发构建，不包含 MaaCore 或个人配置。

## 观察一次决策

在解压目录的交互式终端运行 `./maa-harness tui`。PowerShell 也可以用 `.\maa-harness.exe tui`。建议终端至少 74 列、22 行。

按空格暂停，按 `N` 单步执行，按上下箭头查看某次请求和工具结果。左侧进度始终显示当前状态。按 `R` 重演，按 `Q` 退出。界面使用独立的内存数据，切换场景不会修改命令行存档。

| 按键 | 场景 | 可以观察到什么 |
| --- | --- | --- |
| `1` | 换作业 | 第 3 步两星。第 4 步排除 10001，第 5 步用 10002 拿到三星。两关完成后模拟切换至 EV-2 |
| `2` | 理智不足 | 立即暂停，尝试次数保持不变 |
| `3` | 连续失败 | 同一关用完三份作业后锁定，模拟通知并终止 |
| `B` | 阵容与养成 | 暂停并查看内置 Box 匹配报告。上下键选择作业，按 `B` 或 Esc 返回，按空格继续 |
| `P` | 备料与选关 | 暂停并查看独立储备样本。按 Tab 对比活动期与无活动期，按 `P` 或 Esc 返回 |
| `T` | 多日时间线 | 暂停并查看 7 天回放。Tab 切换时间线与材料任务，上下键逐条查看，Home / End 跳至首尾，按 `T` 或 Esc 返回 |
| `E` | 离线评测 | 上下键切换对照场景，Tab 切换样本天数、7 天和 30 天，按 `E` 或 Esc 返回 |

## 比较固定上线与动态唤醒

```sh
./maa-harness evaluate
./maa-harness evaluate --days 30 --json
./maa-harness evaluate examples/evaluation/demo.json --days 7
```

前两条直接使用内置的[合成场景](examples/evaluation/demo.json)。第三条可指定自己的评测文件。在 Windows 上可将程序名换成 `.\maa-harness.exe`。

两组从相同的首次上线开始。固定组每天按预设时刻上线，动态组每次根据**模拟作战后的理智和基建期限**计算下一次上线。每组独立扣理智和加库存。结果按场景并列展示，差值均为动态减固定。满理智和基建超期分钟数越低越好，上线次数则代表操作成本。

在「小理智池与稀疏上线」场景中，固定组一天上线 2 次，刷到 8 枚芯片。动态组上线 6 次，刷满目标 12 枚，转刷固源岩。这个结果依赖样本中的固定产出与零耗时假设，不能直接推断真实账号收益。

使用 `--json` 查看每次上线的理智、关卡、消耗、掉落和下一次上线时间。评测中的 `grants` 只表示外部奖励。请勿直接使用含历史消耗和掉落的回放文件。详见[评测口径与输入契约](docs/specs/evaluation.md)。

## 估算下次上线时间

```sh
./maa-harness next-wake
./maa-harness next-wake --json
./maa-harness next-wake examples/wake/demo.json
```

前两条直接使用内置的[合成快照](examples/wake/demo.json)。示例在 12:10 结束本次上线，剩余 72/135 理智，预计 18:28 回满。基建最晚 18:40 收取。按提前 10 分钟、相邻 20 分钟内合并的设置，建议 **18:18** 一次处理。

可在本地修改观察时刻、允许时段和固定上线点。若部分信息缺失或过期，程序同时考虑可用信号与固定点。两项都不可用则回退到允许时段内的固定点。如果最短间隔或允许时段导致无法准时处理，会报告预计超期分钟数。见[唤醒规格](docs/specs/wake.md)。

此命令只计算建议。它不会读取系统账号、唤醒设备、创建定时任务或修改 Hermes。基建截止时刻由输入提供。TUI 时间线、普通回放和多日计划均会展示当时能算出的建议，实际回放仍按样本规定的时刻进行。

## 离线回放 7 天或 30 天

运行 `simulate` 可以直接推进虚拟时间，查看活动截止、芯片轮换、库存和理智如何变化。命令只读输入，不启动游戏、不访问网络，也不修改已有演练的进度。[游戏日历](docs/specs/calendar.md)使用可配置的合成排班，未查询真实服务器。

```sh
./maa-harness simulate
./maa-harness simulate --days 30 --json
./maa-harness simulate examples/timeline/calendar.json --days 2
```

前两条使用内置样本。第三条在仓库根目录读取同一份[可编辑的日历时间线](examples/timeline/calendar.json)。样本按 UTC+8 每天 04:00 刷新，08:00、14:00、20:00 上线。凌晨 03:59 仍属于上一个游戏日。旧的[手写时间线](examples/timeline/demo.json)也可继续使用。

在 TUI 中按 `T`，查看刷新标记、活动边界、当前游戏日与芯片排班。对比下面三个时间点，可以分清临时回退和完成储备。

| 样本时间（UTC+8） | 更新 | 当次建议 |
| --- | --- | --- |
| 12 月 17 日 14:00 | 先锋芯片组入库 4 枚，另两种芯片仍缺，关卡关闭 | 暂刷 1-7 |
| 12 月 18 日 08:00 | PR-D-1 已在 04:00 重新开放 | 补近卫芯片 |
| 12 月 19 日 08:00 | 近卫芯片组补齐，待补芯片种类为 0 | 回到 1-7 |

输入中的 `inventory` 是库存新值，`drops` 是新增数量，`spent` 是已消耗理智。程序只对显式记录的行为记账，推荐关卡本身不产生消耗或掉落。延长回放会继续生成刷新、星期轮换和上线点，不会自动重复消耗或掉落。详见[时间规则](docs/specs/virtual-clock.md)与[理智口径](docs/specs/sanity.md)。

## 查看多日任务计划

```sh
./maa-harness simulate --plan
./maa-harness simulate --plan --days 2 --json
```

普通回放按时间显示环境变化和上线建议。`--plan` 按游戏日汇总上线建议，再按材料列出跨日任务。上面的两天样本中，先锋芯片组入库 4 枚后达标。近卫芯片还缺 5 枚，关卡关闭期间刷 1-7 不会让这项任务消失。想看缺口的每一次变化，在 TUI 时间线按 Tab 选择材料，或查看 JSON 中对应任务的 `updates`。

在[多日计划](docs/specs/multiday.md)的 JSON 中，`days` 保留每个上线点当时的建议和缺口，`tasks` 记录每种材料在期末的状态和历次变化。没有掉落路线的物品单独标为人工处理，不会自动兑换。计划基于输入数据，不预测掉率或承诺完成日期。

## 活动结束后刷什么

先为已持有的六星干员规划精二 20 级所需的剩余材料。能解锁更多作业的干员优先，暂无作业需求的六星也纳入储备。**备料不触发培养**。活动期优先积攒限时可刷材料，无活动时优先补开放且能代理的晋升芯片。没有更高优先级的可刷缺口时，才考虑 1-7 搓玉。

```sh
./maa-harness plan-farm --period event
./maa-harness plan-farm --period off
./maa-harness plan-farm --period off --json
```

同一份[合成样本](examples/reserves/demo.json)在活动期建议 EV-8，无活动期建议 PR-C-2。星砂还需要 4 枚先锋双芯片，已有 1 枚。剩余 3 枚要用 6 枚先锋芯片组，扣去已有 2 枚后还缺 4 枚。即使补齐这 4 枚，初禾仍需要近卫芯片。

可复制样本到 Git 忽略的 `config/reserves.local.json`，按[快照格式](docs/specs/reserves.md)调整成本、库存和关卡，再运行 `./maa-harness plan-farm config/reserves.local.json`。样本数值仅用于演练。规划器只读本地数据，不会主动推图、合成、扣库存或切换日常，也不会读取现有的游戏配置。

## 筛选作业与分析养成缺口

直接运行以下命令即可分析内置的[合成样本](examples/box/demo.json)，无需游戏账号或网络。

```sh
./maa-harness match-copilots
./maa-harness match-copilots --exclude 10001 --json
```

EV-1 的 10006 评分最高，但明澈的 X 模组等级未知，暂不执行。10001 的第一个位置可选青岚或星砂，第二个位置只接受青岚。匹配器会安排星砂和青岚分别上阵。排除 10001 后，前三名变为 10002、10003、10004。

报告还会逐人列出能新增的作业。样本中的远灯若将 S3 专精从 1 提到 3，可解锁 EV-1 的 10005。若将精二等级从 30 提到 60，可解锁 EV-2 的 20004。收益是模拟结果，不会自动培养干员。

要试自己的数据，请复制样本到 Git 忽略的 `config/box.json`，按[离线输入规格](docs/specs/m2-box.md)编辑，再运行 `./maa-harness match-copilots config/box.json`。这个命令只读本地 JSON，不访问作业站、不调用模型、不改变模拟任务。TUI 和 `run --dry-run` 只使用内置样本。请勿把个人清单放进公开的 examples 目录。

## 离线核验 Copilot 回调

M2-01 提供只读命令，帮助检查一次作业的结算证据。把[完整样本](examples/copilot/normal.json)和[缺少星级的样本](examples/copilot/missing-stars.json)另存到程序所在目录，再运行以下命令。

```sh
./maa-harness verify-copilot normal.json
./maa-harness verify-copilot missing-stars.json
```

第一条返回 `candidate_3star`，第二条返回 `unconfirmed`，原因是 `missing_stars`。两个文件都有任务链完成事件。对比两份记录，可以看到只有第一份包含普通关三星子任务的完成事件。

输入是[约定格式](docs/specs/m2-maacore.md)的单次尝试记录。命令不读取演练存档或 MAA 日志，不会启动游戏、写入进度或切换日常。三星候选仍需真实样本验证。

## 看一次 Worker 故障

下面的命令内置合成样本，无需下载其他文件。每次启动一个独立的模拟子进程，父进程检查退出状态和回调证据后打印 JSON。

```sh
./maa-harness worker-check normal
./maa-harness worker-check crash
./maa-harness worker-check timeout
```

三个场景使用相同的普通关回调。后两个场景在发完消息后分别模拟异常退出和挂起。即使看到了结束标记，父进程也只在正常退出且证据完整时返回 `candidate_3star`。故障演练返回 `unconfirmed` 和退出码 3，不会重试或修改存档。

还可以试用 `missing-stars`、`missing-library`、`load-error`、`wrong-id`、`malformed`。版本号与加载错误都是模拟值。详见 [Worker 协议与验收场景](docs/specs/m2-maacore.md)。

## 保存进度与轨迹

以下命令在可写目录下运行。首次运行选用新的数据目录，之后沿用同一目录即可续跑。

```sh
./maa-harness run --dry-run
./maa-harness run --dry-run --scenario no-sanity --data-dir ./state/pause --json
./maa-harness run --dry-run --data-dir ./state/pause --json
./maa-harness run --dry-run --scenario defeat --data-dir ./state/defeat
```

- `--dry-run` 是必需参数，允许省略 `run`。默认场景为 `retry`。只加 `--json` 会改变输出格式，仍需指定 `--dry-run`。
- 数据目录默认是当前工作目录。进度写入 `state/activity_state.json`，每次运行的工具调用写入 `logs/traces/<run_id>.jsonl`，时间戳为 Unix 毫秒。同一目录只允许一个写入者。
- 已完成的存档再次执行为 0 步。因连续失败锁定的关卡不会在重启后自动重试。若要从头演练，请指定新的 `--data-dir`。
- 退出码 `0` 表示完成，`1` 表示运行错误，`2` 表示参数错误，`3` 表示暂停或终止。理智不足的示例会先返回 `3`，下一条命令演示恢复。

## 演练配置回滚与续跑

在一个全新的数据目录里，先注入故障，再沿用该目录正常切换。第一条命令预期退出 3，请分开执行。

```sh
./maa-harness run --dry-run --switch-check rollback --data-dir ./state/recovery --json
./maa-harness run --dry-run --switch-check normal --data-dir ./state/recovery --json
```

第一次应看到 `outcome = switch_failed`、`switch_check.restored = true` 和 `daily_config_switched = false`。第二次应看到 `steps = 2`、`switch_check.readback_verified = true` 和 `daily_config_switched = true`。这两步是重新确认活动和切换模拟日常，已完成的作业不会重打。

`--data-dir` 指定演练存档与日志的位置。合成日常配置和备份单独放在程序创建的临时目录，每次检查结束后释放。命令不接受真实配置文件路径。若已有完成的存档，命令返回 0 步，`switch_check` 为 `null`。

## 可选的模型决策

仅在命令行显式加上 `--llm` 时才会调用配置的 OpenAI 兼容服务，可能产生费用。请通过进程环境设置 `MAA_LLM_BASE_URL`（例如 `http://127.0.0.1:11434/v1`）、`MAA_LLM_MODEL` 和可选的 `MAA_LLM_API_KEY`。非回环地址需要 HTTPS。模型须支持 Chat Completions、工具调用及严格 JSON Schema。

```sh
./maa-harness run --dry-run --llm --data-dir ./state/model
```

程序将演练状态、工具定义、本次会话的调用与裁剪后的结果发给模型。每轮只接受一个工具调用，最多 15 轮，超限后由程序追加一次停机通知。模型只能提议操作。即使模型声称已经通关，也不能据此修改状态。

## 阅读源码

1. 从 [Session::advance](src/agent.rs) 开始，观察离线策略和模型策略怎样共享执行循环。
2. 对照 [工具定义和消息构造](src/llm.rs) 与 [参数检查和模拟执行](src/tools.rs)，查找允许碎石的提议在哪一步被拒绝。
3. 查看 [存档校验](src/activity.rs)、[文件锁和原子替换](src/store.rs) 以及[重启测试](tests/agent.rs)，理解为什么失败过的作业不会被重复使用。
4. [TUI](src/tui.rs) 每次计时或单步调用一次相同的循环。[HTTP 测试](tests/llm.rs) 用回环服务验证拦截信息会回到模型，不需要真实密钥。
5. 对照 [Worker](src/worker.rs) 和[临时配置事务](src/switch.rs)，观察两个不同的完成条件。前者需要子进程正常退出、协议完整和回调匹配，后者需要回读验证成功。
6. [整队分配](src/matching.rs)在多名干员可替代时尝试重新安排位置。[养成试算](src/matching/training.rs)复用同一判据，检查只补齐一名干员的缺口能新增哪些作业。
7. [日历](src/timeline/calendar.rs)只给已有时间线增加刷新和活动边界。[多日计划](src/timeline/agenda.rs)把同一条时间线中的建议与物品需求变化关联起来。实现背景见 [M1](docs/specs/m1-offline.md) 与 [M2](docs/specs/m2-maacore.md)。
8. [评测入口](src/timeline/evaluation.rs)冻结初始目标，构造相同场景。[执行循环](src/timeline/evaluation/runner.rs)让两组分别更新库存和理智，动态组在作战结算后才决定何时再次上线。

## 构建与发布

- 在 `dev/**` 分支推送开发提交会触发 [Rust development](.github/workflows/prepare.yml)。托管机解析依赖、运行 rustfmt，并提供保留 3 天的 `formatted-source` 产物。未安装 Rust 时，下载对应提交的产物，比对源码后把格式调整及 `Cargo.lock` 一起提交。工作流只读仓库，不会自行推送代码。
- 提交到 `main` 或提交拉取请求后，GitHub 托管机执行格式检查、Clippy、测试和依赖审计。Windows 和 Intel Mac 会运行原生测试。为缩短排队时间，日常构建在 Intel Mac 交叉编译 Apple Silicon 程序及测试，并用 `lipo` 校验架构。
- 如需在 Apple Silicon 上实际运行测试，请在 Actions 的 **Rust CI** 页面选择 **Run workflow**。手动运行和版本标签都使用三种原生运行器。
- 推送与 `Cargo.toml` 版本一致的 `vX.Y.Z` 标签，会在全部检查通过后创建包含三个安装包和 `SHA256SUMS` 的 GitHub Release 草稿，由维护者检查后发布。
- 本地开发可选。安装 rustup 后，项目通过 `rust-toolchain.toml` 选择工具链。运行 `cargo test --locked` 执行测试。

原始[活动推图规格](README.txt)和 [MaaCore 接口调研](docs/maa-backend.md)记录了设计背景。请勿提交账号资料、密钥、Box、存档或运行日志。
