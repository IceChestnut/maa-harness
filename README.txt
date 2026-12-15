# MAA Activity Harness — 技术规格与实现指南 (Tech Spec)

> **文档用途**：本规格书用于直接指导编程 Agent 实现一个轻量级、确定性优先（Deterministic-First）的 **MAA（MaaAssistantArknights）活动推图与日常切换 Agent Harness**。
> **设计原则**：零重型 Agent 框架依赖；严格隔离“LLM 非结构化决策”与“确定性代码执行”；内置 Dry-Run / Mock 模式以便无模拟器环境下进行自动化测试。

---

## 1. 项目目标与边界

### 1.1 核心目标

构建一个独立的 CLI / 后台运行程序（Harness），自动化完成《明日方舟》新活动期间的以下闭环：

1. **感知活动**：获取当前开启的活动信息、关卡列表及推荐刷取材料关卡。
2. **检索作业**：结合本地干员练度清单（Box），从 MAA 作业站检索匹配度最高的作业（Copilot JSON）。
3. **自动推图与验收**：调用 MAA 执行作业，解析确定性结算日志验证是否 **3 星通关**；失败则自动切换备选作业重试，超限则熔断通知。
4. **切换日常**：目标刷取关卡确认 3 星解锁后，安全修改 MAA 日常配置文件，将每日自动刷图切换至该活动关。

### 1.2 明确的非目标（Non-Goals）

* **禁止**引入重型编排框架（如 LangChain、AutoGen、CrewAI 等），必须使用原生 HTTP 或标准 OpenAI 兼容 SDK 手写 Agent Loop。
* **禁止**实现任何图像识别、截屏或 ADB 模拟点击逻辑——所有游戏内操作 100% 委托给 MAA（`maa-cli` 或 MAA 接口）。
* **禁止**在未经代码层硬拦截的情况下允许消耗源石（碎石）或覆盖未备份的 MAA 配置文件。

---

## 2. 系统架构与目录结构

### 2.1 分层架构

1. **LLM Client Layer**：兼容 OpenAI Chat Completions 协议（支持 Function Calling / Structured Outputs），可通过配置无缝切换云端模型或本地推理服务（如 `llama.cpp` / Ollama）。
2. **Agent Loop & Context Manager**：维护受控 `while` 循环、消息历史（`messages`）、工具返回值长度截断（Truncation）与外部状态注入。
3. **Guardrails Middleware（确定性护栏层）**：在工具执行前后拦截非法参数、校验配置 Schema、强制执行步数与重试熔断。
4. **Tool / Adapter Layer**：封装 MAA 执行、作业站 API、活动信息抓取与配置文件读写；阶段 3 可平滑暴露为独立 MCP Server。
5. **State & Observability Layer**：持久化断点状态（`state.json`）与结构化执行轨迹（`trace.jsonl`）。

### 2.2 推荐目录结构

```text
maa-harness/
├── config/
│   ├── harness.config.json     # LLM 端点、MAA 路径、熔断阈值、Webhook 配置
│   └── box.json                # 用户干员练度清单（用于作业匹配过滤）
├── state/
│   └── activity_state.json     # 运行期持久化状态（断点续传）
├── logs/
│   └── traces/                 # 每次运行的 JSONL 决策轨迹
├── src/
│   ├── core/
│   │   ├── llm_client.*        # OpenAI 兼容客户端
│   │   ├── agent_loop.*        # 核心 ReAct/Tool-Calling 循环
│   │   ├── context_manager.*   # Prompt 组装与工具输出裁剪
│   │   └── guardrails.*        # 前置拦截器、Schema 校验、熔断器
│   ├── state/
│   │   └── state_store.*       # activity_state.json 原子读写
│   ├── tools/
│   │   ├── registry.*          # 工具注册与 JSON Schema 导出
│   │   ├── event_detector.*    # 活动与关卡感知
│   │   ├── copilot_fetcher.*   # maa.plus 作业检索与过滤
│   │   ├── maa_runner.*        # MAA 调用与结算日志解析（Verifier）
│   │   ├── config_switcher.*   # MAA 配置备份、修改与校验
│   │   └── notifier.*          # 异常熔断通知（Webhook/控制台）
│   ├── observability/
│   │   └── tracer.*            # JSONL Trace 记录器
│   └── main.*                  # CLI 入口（支持 --dry-run / --eval）
└── tests/
    ├── mocks/                  # 真实公告、作业站响应、MAA 日志 Mock 数据
    └── test_harness.*          # 单元测试与离线回放评测

```

---

## 3. 核心数据模型

### 3.1 持久化状态：`state/activity_state.json`

用于将“长期任务进度”与“短期对话上下文”解耦，支持理智耗尽或程序重启后的断点续传。

```json
{
  "event_id": "act_2026_winter",
  "event_name": "示例活动名称",
  "target_farm_stage": "EX-8",
  "stages": {
    "EX-1": { "status": "cleared_3star", "tried_copilots": ["10001"], "attempts": 1 },
    "EX-2": { "status": "in_progress", "tried_copilots": ["10023"], "attempts": 1 },
    "EX-3": { "status": "pending", "tried_copilots": [], "attempts": 0 }
  },
  "daily_config_switched": false,
  "last_updated": "2026-12-15T12:00:00Z"
}

```

* **关卡状态枚举**：`pending` | `in_progress` | `cleared_3star` | `failed_blocked`

### 3.2 结构化轨迹：`logs/traces/<run_id>.jsonl`

每一步交互追加一行 JSON，用于排错与离线评测：

```json
{
  "run_id": "20261215_120000",
  "step": 2,
  "timestamp": "2026-12-15T12:00:05Z",
  "type": "tool_call",
  "tool_name": "run_maa_copilot",
  "arguments": { "stage_code": "EX-2", "copilot_id": "10023" },
  "guardrail_passed": true,
  "result_summary": { "outcome": "failed_2star", "reason": "漏怪" },
  "tokens": { "prompt": 1120, "completion": 85 },
  "latency_ms": 42300
}

```

---

## 4. 工具层接口规范（Tool Contracts）

所有工具必须向 LLM 暴露严格的 JSON Schema，并在返回给 LLM 前由 `context_manager` 执行**长度截断（默认上限 2000 字符）**，只保留关键结构化字段。

| 工具名 | 职责 | 关键入参 | 结构化返回值（摘要） |
| --- | --- | --- | --- |
| `detect_active_event` | 获取当前活动公告、关卡列表及社区推荐刷取关 | `{}` | `{ event_id, event_name, stages: string[], raw_announcement_snippet: string }` |
| `fetch_copilots` | 按关卡名和本地 `box.json` 检索匹配度 Top 3 作业 | `{ stage_code: string, exclude_ids: string[] }` | `{ copilots: [{ id, title, missing_operators: string[], rating }] }` |
| `run_maa_copilot` | 调用 MAA 执行指定作业并解析结算日志（确定性 Verifier） | `{ stage_code: string, copilot_id: string, use_stone: false }` | `{ outcome: "cleared_3star" | "failed_2star" | "failed_defeat" | "no_sanity" | "timeout", log_excerpt: string }` |
| `update_maa_daily_config` | 备份并修改 MAA 日常刷图关卡配置 | `{ target_stage: string }` | `{ success: boolean, backup_path: string, error?: string }` |
| `notify_and_halt` | 发送人工接管通知并正常终止本次循环 | `{ level: "info" | "warning" | "error", message: string }` | `{ delivered: boolean }` |

---

## 5. 核心循环与确定性护栏规范

### 5.1 Agent Loop 执行逻辑

1. **初始化**：加载 `harness.config.json` 与 `activity_state.json`。将当前状态摘要注入 System Prompt，**不**加载历史对话。
2. **受控循环**：`for step in 1..MAX_STEPS`（默认 `MAX_STEPS = 15`）：
* 调用 `llm_client.chat(messages, tools)`。
* 若模型无 `tool_calls` 且输出最终结论，验证任务是否真正达成，否则退出。
* 遍历 `tool_calls`：
1. 经过 **Guardrails 前置拦截**。若被拦截，不执行工具，直接将明确报错作为 `tool` 消息返回给模型。
2. 执行工具，捕获异常。
3. 若工具为 `run_maa_copilot` 或 `update_maa_daily_config`，由代码**自动同步更新** `activity_state.json`（不依赖模型口头汇报来改状态）。
4. 对工具返回值做裁剪后追加到 `messages`，并写入 `trace.jsonl`。
5. 若返回 `no_sanity` 或触发 `notify_and_halt`，立即跳出循环。




3. **兜底熔断**：若达到 `MAX_STEPS` 仍未结束，强制触发 `notify_and_halt(level="warning", message="达到最大步数上限，已中止")`。

### 5.2 硬编码护栏规则（Guardrails Middleware）

以下规则必须在代码层强制执行，绝不依赖 Prompt 约束：

1. **禁止碎石铁律**：`run_maa_copilot` 调用中，若参数包含任何允许消耗源石的标志，或底层 MAA 命令未显式禁用碎石，直接拒绝执行。
2. **单关重试上限**：读取 `activity_state.json`，若某关卡 `attempts >= 3`（可配置），禁止再次调用 `run_maa_copilot`，直接返回错误提示模型调用 `notify_and_halt` 并将该关标记为 `failed_blocked`。
3. **禁止重复抄同一份失败作业**：若 `copilot_id` 已存在于当前关卡的 `tried_copilots` 中，拦截并要求模型更换其他作业 ID。
4. **配置修改前置条件**：调用 `update_maa_daily_config(target_stage)` 前，代码层必须校验 `state.stages[target_stage].status == "cleared_3star"`；写入前必须先备份原文件至 `*.bak`，且新配置必须通过 JSON 合法性与结构校验。

---

## 6. 分阶段实现计划（Milestones）

请编程 Agent 严格按以下四个里程碑推进，**每个里程碑完成后必须通过对应验收标准再进入下一阶段**：

### 里程碑 1：最小循环与 Mock 跑通（Core Loop + Dry-Run）

* 实现 `llm_client`、`agent_loop`、`context_manager`（含超长输出截断）与 `state_store`。
* 为全部 5 个工具实现 **Mock 模式**（通过 `--dry-run` 开启），模拟“第 1 份作业漏怪 → 自动换第 2 份作业 3 星通关 → 切换日常配置”的完整链路。
* **验收标准**：`--dry-run` 模式下，完整跑通 2 个关卡的推图与配置切换，`activity_state.json` 状态准确更新。

### 里程碑 2：确定性护栏与真实 MAA 适配（Guardrails + Real Adapter）

* 实现 5.2 节中全部 4 条硬编码护栏规则。
* 实现 `maa_runner`（对接真实 `maa-cli` 子进程调用与日志正则/结构化解析）与 `config_switcher`（含备份与校验）。
* 实现 `copilot_fetcher` 与 `event_detector` 的真实网络请求适配器。
* **验收标准**：编写单元测试验证 4 条护栏均能 100% 拦截非法调用；真实环境下可成功调用 MAA 执行单次作业并正确解析 3 星/失败状态。

### 里程碑 3：工具层 MCP 协议化（可选解耦扩展）

* 将 `src/tools/` 下的工具封装为独立的 **MCP (Model Context Protocol) Server**（Stdio 传输）。
* 将 `src/core/` 中的工具调用层重构为 **MCP Client**，实现执行层与调度层解耦。
* **验收标准**：Harness 通过 MCP 协议连接工具集并复现里程碑 1 的完整 `--dry-run` 链路。

### 里程碑 4：可观测性与离线评测（Observability + Offline Eval）

* 完善 `tracer` 模块，确保每步决策、Token 消耗与耗时均完整落盘至 `logs/traces/*.jsonl`。
* 实现 `--eval` 离线回放脚本：基于 `tests/mocks/` 中的固定场景数据集（如：理智不足、连续 3 次失败熔断、复杂公告识别推荐关卡），批量运行并输出通过率与平均 Token 消耗报告。
* **验收标准**：一键运行 `--eval` 可输出清晰的评测汇总表，支持对比不同模型或 Prompt 版本的表现。

---

## 7. 给编程 Agent 的执行指令

1. **先确认技术栈**：在编写业务代码前，先根据当前工作区环境确认实现语言（推荐 Python 3.11+、TypeScript/Node 20+ 或 C#/.NET 8+，优先选择当前项目已有或最易维护的栈），并初始化项目依赖与基础配置。
2. **先写接口与测试，再写实现**：优先落地 `activity_state.json` Schema、工具接口定义与 Mock 夹具，确保从里程碑 1 起即可在无游戏环境下自动化运行测试。
3. **保持代码精简透明**：核心 `agent_loop` 逻辑控制在 150 行以内，所有护栏拦截与状态变更必须有清晰日志输出，便于人类开发者阅读和学习 Harness 内部机制。
