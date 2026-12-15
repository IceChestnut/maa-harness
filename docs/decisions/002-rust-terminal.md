# ADR-002 · Rust 实现执行循环，CLI 与 TUI 共用它

**已采纳** · 2026-12-16 归档

## 背景

需要在 Windows 和 macOS 运行，既能批处理，又能暂停并检查某次工具调用。学习 Rust、终端交互和原生库的生命周期管理也是项目目标。

## 决策

采用 Rust Edition 2024，版本由 [rust-toolchain.toml](../../rust-toolchain.toml) 固定。CLI 连续调用 `Session::advance`，Ratatui 和 Crossterm 以计时器或按键驱动相同入口。TUI 重演使用内存，CLI 通过带排他锁的 JSON 存档恢复进度。JSONL 用于回看实际发生的调用。

## 备选与代价

.NET 10 同样覆盖两种操作系统，且有 MAA 官方 GUI 的互操作代码可参考。Python 适合快速验证模型协议。选择 Rust 是为了结合终端生态、类型约束以及现有 MaaCore 封装，代价是初始编译时间和所有权学习成本。构建放到 [GitHub Actions](004-cloud-builds.md)。

## 影响

现阶段单进程、单活动、单写入者即可覆盖演练。当需要关闭终端后继续工作，或并发管理多个长期目标时，再决定守护进程、IPC 与数据库的边界。当前没有将 SQLite、Tokio 或 MCP 设为启动条件。
