# maa-tool

MaaCore 状态管理与调用封装的底层库，契约见 [P-08 规格](../../docs/specs/maa-core-mcp.md)。

当前实现的是与后端无关的核心：

- 设备状态（`Idle` / `Connecting` / `Ready` / `Running` / `Stopping` / `Disconnected`）
- 每设备同时只允许一个活跃 job 的独占租约
- job 生命周期（`queued` / `running` / `succeeded` / `failed` / `cancelled` / `unknown`）
- 幂等提交、有界等待（`wait_job`）、游标分页的原始事件（`events`）、取消
- `EngineConfig`：job 保留期、job 数上限、每 job 事件上限、任务数/参数大小上限与单 job 超时
- `Backend` 接缝与测试用的 `FakeBackend`

真正的 MaaCore 原生适配器（运行时加载 `AsstCaller.h`）尚未接入。本 crate 不包含 MCP/HTTP 传输，也不包含 harness 策略或禁碎石规则。
