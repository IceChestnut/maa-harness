# ADR-014 · 自写 MaaCore C API 薄封装

**已采纳** · 2026-12-20 · 实现中（`crates/maa-tool/src/maacore.rs`，mock 动态库契约测试）

## 背景

`maa-tool::Backend` 需要真实的 MaaCore 实现，但 FFI 方案一直未定：是复用 maa-cli 的 Rust 绑定，还是自写薄封装。[P-08 规格](../specs/maa-mcp.md) 还要求 MaaCore 在运行时动态加载，CI 不需要安装原生库。

- maa-cli 的 `maa-core`（Safe Wrapper for MaaCore，约 1,100 行）+ `maa-sys`（原始 FFI）：安全、成熟，但带来 `maa-core`、`maa-sys`、`maa-types`、`maa-ffi-string`、`maa-ffi-types`、`thiserror` 等一串依赖，并沿用其全局静态状态与线程假设；**maa-cli workspace 的 license 是 AGPL-3.0-only**，本仓库尚未声明 license，直接依赖或拷贝有 copyleft 合规成本。
- 自写薄封装：只用 `libloading` 运行时 `dlopen`，按官方 `AsstCaller.h` 手写 `extern "C"` 声明，调用方自己负责 ABI 边界。

## 决策

采用**自写薄封装**，落在 `crates/maa-tool/src/maacore.rs`：

- 用 `libloading` 在运行时加载 `MaaCoreConfig::library_path` 的库（服务端配置，客户端不可传）；不建立链接期依赖。
- 只声明 v6.23.4 `AsstCaller.h` 中 `Backend` 用到的子集：`AsstSetUserDir`、`AsstLoadResource`、`AsstGetVersion`、`AsstCreateEx`、`AsstDestroy`、`AsstSetInstanceOption`、`AsstConnect`、`AsstAppendTask`、`AsstStart`、`AsstStop`、`AsstConnected`、`AsstGetImage`。
- `AsstCreateEx` 的 `AsstApiCallback(msg, details_json, custom_arg)` 以 `Arc<DeviceRuntime>` 裸指针作 `custom_arg`；trampoline 用 `catch_unwind`，把 `AsstMsg` 数字枚举映射为 `BackendEvent.kind`，并把 task chain 事件转成 `task_state`。
- 每设备一个 `AsstHandle`；`MaaCoreBackend::load` 只做一次 `AsstSetUserDir` / `AsstLoadResource`。`MaaCoreDeviceConfig::playcover` 预设给 `adb_path` 留空、使用 `MacPlayTools` touch mode。
- 契约测试用 C 写的小 mock 动态库（`crates/maa-tool/tests/fixtures/mock_maa_core.c`），测试时用系统 `cc` 编译为 dylib/so 后经 `libloading` 加载，走 `Engine` 全流程验证；不链接真实 MaaCore。

## 备选与代价

- 复用 maa-cli 的 Rust 绑定（`maa-core`/`maa-sys`）：省事但依赖重、受上游 API 与全局状态约束，且 AGPL-3.0-only 带来许可合规成本，不采用。
- 链接期内嵌 MaaCore：需要本机安装原生库，不符合 P8-1「CI 无需原生库」。
- 薄封装的代价：要自己维护 ABI 声明、`CString` 边界、回调 trampoline 与 buffer 两段调用；ABI 以固定 MaaCore v6.23.4 的 header 为准，升级版本时必须重新核对。

## 影响

- 新增一个依赖 `libloading`；`maa-tool` 仍不含 MCP/HTTP 与 harness 策略。
- 真实 MaaCore 库已接入并通过 PlayCover 只读与 StartUp 验证；只有 Copilot 任务受 M2-03 门禁阻塞，普通日常链路可独立验证。
