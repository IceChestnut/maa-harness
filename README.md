# MAA Harness

[![Rust CI](https://github.com/IceChestnut/maa-harness/actions/workflows/ci.yml/badge.svg)](https://github.com/IceChestnut/maa-harness/actions/workflows/ci.yml)

以《明日方舟》日常和活动任务为场景，用 Rust 实现可独立运行的 Agent Harness。计划自行实现工具调用循环、调度、状态恢复和安全检查，通过 MaaCore 执行游戏操作，并在 TUI 中查看执行过程。

**当前阶段为构建验证。** 可执行程序支持 `--help` 和 `--version`。TUI、模型调用和游戏操作尚未接入。

## 直接下载

打开 [Rust CI](https://github.com/IceChestnut/maa-harness/actions/workflows/ci.yml)，选择最近一次成功的 `main` 构建，在 **Artifacts** 中按平台下载。需要登录 GitHub。构建产物保留 14 天。

| 平台 | 文件 |
| --- | --- |
| macOS · Apple Silicon | `maa-harness-macos-arm64.tar.gz` |
| macOS · Intel | `maa-harness-macos-x64.tar.gz` |
| Windows · x64 | `maa-harness-windows-x64.zip` |

同一构建的 `SHA256SUMS` 文件列出三个压缩包的校验值。解压后，在对应目录运行 `./maa-harness --version`（macOS）或 `.\maa-harness.exe --version`（Windows PowerShell）。这些是未签名的开发构建，不包含 MaaCore 或个人配置。

## 构建与发布

- 提交到 `main` 或提交拉取请求后，GitHub 托管机执行格式检查、Clippy、测试和依赖审计。Windows 和 Intel Mac 会运行原生测试。为缩短排队时间，日常构建在 Intel Mac 交叉编译 Apple Silicon 程序及测试，并用 `lipo` 校验架构。
- 如需在 Apple Silicon 上实际运行测试，请在 Actions 的 **Rust CI** 页面选择 **Run workflow**。手动运行和版本标签都使用三种原生运行器。
- 推送与 `Cargo.toml` 版本一致的 `vX.Y.Z` 标签，会在全部检查通过后创建包含三个安装包和 `SHA256SUMS` 的 GitHub Release 草稿，由维护者检查后发布。
- 本地开发可选。安装 rustup 后，项目通过 `rust-toolchain.toml` 选择工具链。运行 `cargo test --locked` 执行测试。

原始[活动推图规格](README.txt)和 [MaaCore 接口调研](docs/maa-backend.md)记录了设计背景。请勿提交账号资料、密钥、Box、存档或运行日志。
