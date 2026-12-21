# maa-mcp installer Mac 实机验收（2026-12-21）

环境：`main` `91855dc` 之后的工作树（`cargo build --locked --offline -p maa-mcp`）· 网络经本地 HTTP 代理 `127.0.0.1:10809`。真实 manifest 为 `https://api.maa.plus/MaaAssistantArknights/api/version/stable.json`。

- `maa-mcp update --check --root .work/maa-mcp-root`（未安装）→ `{"available":"v6.23.5","current":null}`。
- `maa-mcp install --root /tmp/maa-mcp-install-test` → exit 0，26.5s：下载 `MAA-v6.23.5-macos-runtime-universal.zip` 200,956,145 bytes，sha256 `30a5bd436f4312a1d26d9e5a58d916a8d35996658871c8213d81f0a3fac72760`，`version: "6.23.5"`、`channel: "stable"`、`include_resource: true`、`previous: null`。
- `maa-mcp status --root ...` → 同上记录；`maa-mcp update --check`（已安装）→ `already up to date: v6.23.5`。
- `maa-mcp verify --deep --root ...` → exit 0：`{"ok":true,"version":"6.23.5","library":"/tmp/maa-mcp-install-test/versions/6.23.5/lib/libMaaCore.dylib","resource":true,"deep_version":"v6.23.5","message":"ok"}`。
- 坑 1：`UreqClient::new` 原来写死 `.proxy(None)` 不读代理环境变量，直连 GitHub 大文件 ~23 KB/s、120s 全局超时（2 分钟失败）；改为 `ureq::Proxy::try_from_env()` 后，经本地代理 26.5s 完成（改动在 `crates/maa-mcp/src/installer.rs`）。
- 坑 2：把 `--root` 放在 NAS 的 `.work` 时解压 stage 超过 10 分钟超时（SMB 慢，目录 481 MB 未完成）；换本机 `/tmp` 后成功（仅限测试，未改默认 install root）。
