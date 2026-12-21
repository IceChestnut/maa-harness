# 普通日常链路实机验证（2026-12-21）

目的：不经过 Copilot，验证 `StartUp → Recruit → Infrast → Mall → Award` 这个最普通的日常任务链能否通过 `maa_submit_job` 串联。环境同 [M2-03 实机记录](m2-03-validation.md)：fork `stone-guard` dylib（`core_version=stone-guard-6ee63e2`）、PlayCover、`maa-mcp --allow-copilot` 仅作受控验证。

## 结果：部分通过，卡在 Infrast 的 QuickSwitch 模板匹配

**job-1（整条链，idempotency `m2-03-daily-chain-1`）** 提交：

| task | 结果 |
| --- | --- |
| `StartUp`（client_type=Official） | ✅ succeeded |
| `Recruit`（select=[4,5], confirm=[3,4,5], times=4, refresh=true） | ✅ succeeded |
| `Infrast`（facility=9 类全部，drones=_NotUse，默认 mode=0） | 运行 ~13 分钟后 **cancel**（无限 QuickSwitch 循环） |
| `Mall` | pending，随取消变 cancelled（未跑到） |
| `Award` | pending，随取消变 cancelled（未跑到） |

Infrast 一共产生 ~1156 events：有 8×`InfrastConfirmButton`、8×`EnterFacility`、10×`ProductOfFacility`（确实在干活，8 个设施进出成功）；之后从 seq ~370 起反复 `SubTaskStart/Completed ... details.task=Open`，`template: QuickSwitch/Menu.png` 的 `exec_times` 从 1 涨到 334 直到取消。`asst.log` 显示同一帧 `QuickSwitch/Infrast.png` 最高分 0.690315，而 `QuickSwitch@Base.templThreshold = 0.7`（`resource/tasks/UiTheme/QuickSwitch.json`）——差 0.01 失败，于是 `/QuickSwitch@ToInfrast@Open` → `next` 还是它自己，永久重试（该任务 `max_times=2147483647`，没有失败上限）。

### 手工验证 + 重试

- 取消后截图是 QuickSwitch 菜单；用 PlayTools TUCH 点「基建」→ 进入 `制造站B102` 设施页
- job-2（Infrast-only，从设施页）：运行 184s、283 events，同样进 QuickSwitch/Menu 循环，cancel
- 按左上返回 → 到「基建总览」页，job-3（Infrast-only，从总览页）：前 20s 正常（45 events，无循环），到 330s 501 events 时又回到 QuickSwitch/Menu 循环（exec_times 67），cancel
- 结论：不管从哪进，Infrast 只要进入 `Infrast@MainThemes` / QuickSwitch 这条识别路径就会命中这个阈值；不是 mcp 层问题
- 取消后设备 state 回 `ready`，`maa_get_job` → cancelled，`maa_get_device_status` OK

## 建议下一步

1. **先修资源门槛**：`QuickSwitch@Base` 的 templThreshold 0.7 对当前 UI 的 `QuickSwitch/Infrast.png` 实测仅 0.69。试 0.65（临时 local 改 resources/tasks/UiTheme/QuickSwitch.json 验证）；或先检查有没有 12-09 之后的新资源（resource_version 2026-12-09 11:41:06.000）→ 用 `maa-mcp install/update` 更新后重试
2. 修好后重跑：`StartUp → Recruit → Infrast → Mall → Award`，看能否整条 `succeeded`、每 task 的 state/finish 是否连续
3. Mall、Award 完全没跑到（pending）。在 Infrast 修复前，可单独 submit `Mall`、`Award` 两个小任务验证（不依赖 Infrast 的循环）
4. 此链路和 Copilot 完全独立；没有用 M2-03 闸门阻塞它。`--allow-copilot` 不是这条日常链所需

原始文件：`.work/m2-03-validation/daily-chain-1-events.json`、`daily-chain-1-final.json`、`job-7-submit.json`、`screen-after-daily-cancel*.png`、`screen-after-click-infrast-entry.png`、`screen-after-back-from-station.png`。

## 2026-12-21 11:08 · 试 issue #19176 的 maskRange workaround（未完成）

- 备份 `~/Library/Application Support/com.loong.maa/resource/tasks/UiTheme/QuickSwitch.json` → `QuickSwitch.json.m2-03-bak`
- 给 `QuickSwitch@ToInfrast@Entry` 加 `"maskRange": [0, 255]`（继承自 `QuickSwitch@Base` 的 [150,255] 是 issue #19176 定位的根因）
- 重启 maa-mcp 后 `maa_connect` 返回 `BACKEND_ERROR AsstConnect failed`；`asst.log`: `Cannot get screencap: invalid image size`（之前 kill daemon/restart 后也出现过，需等 PlayCover 窗口恢复）
- 也 kill 了游戏重 `maa_start_game`，60s 后仍 connect 失败 → **maskRange 效果尚未验证**

## 2026-12-21 12:22 解锁后：锁屏假设被证实，maskRange workaround 生效，日常链跑通

- 12:22 屏幕锁解除（此前 `ioreg`: `CGSSessionScreenIsLocked=Yes`，`CGSSessionScreenLockedTime=1797822476`=11:07:56；`cua.getCapabilities().sessionLocked=true`）；**无其他改动**，`maa_connect` 立即 `ready` + 截图正常 → 锁屏确实会让 PlayTools `SCRN` 返回 0（asst.log: invalid image size）。解锁后先 `caffeinate -d -i -t 7200` 防止再锁。
- 12:23 `StartUp`（client_type=Official）succeeded（189.8s）。
- 12:26 `Infrast`（同样 9 类 facility、drones=_NotUse、mode=0）在 `maskRange:[0,255]` override 下：**succeeded**，elapsed 649426ms，1017 events。日志 `QuickSwitch/Infrast.png score: 0.979731 rect:[660,50,50,47]`（原 0.690315）——workaround 生效，不再无限点 QuickSwitch/Menu。
- 12:37 `Mall → Award` 一条 job：**succeeded**，elapsed 129849ms，181 events，两 task 均 succeeded。
- 结论：日常链 `StartUp → Recruit → Infrast → Mall → Award` 各环节可串联（Recruit 在 10:30 job-1 已 succeeded；Infrast 需要 maskRange workaround；Mall/Award 亦成功）。上游 issue #19176 的 maskRange [0,255] 是对症的。
- 注意 MAA 桌面客户端 strings 有 `Disable screen sleep:` / `MAA is running; sleep is disabled.` / `MAAPreventSystemSleeping` / `NoDisplaySleepAssertion` 等 —— 它开了防熄屏 assertion，长时间后台不易触发锁屏；这解释了用户观察到的「客户端没问题」。

## PlayCover/PlayTools 源码核对（锁屏 → screencap 失效）

- MAA 的 fork：`hguandl/PlayCover`（branch `MaaTools`）与 `hguandl/PlayTools`（branch `MaaTools`）。
- 截图链路：`PlayTools/Utils/MaaTools.swift:192-216` — TCP `SCRN` → `screenshot()` → `AKInterface.shared?.windowImage()`；返回 nil 就 `data = Data()`，于是 `screencap()` 发的是**4 字节 0 的 length** → MaaCore 读到 image_size=0 → `Cannot get screencap: invalid image size`。
- `AKPlugin.swift:192-204` `windowImage()`：在 macOS 14.4+/iOS18.2+（sckAvailable=true）走 ScreenCaptureKit `SCScreenshotManager.captureImage`（`captureImage`, 164-189）；**catch 只 log 后 return nil，不会 fallback 到旧的 CGWindowListCreateImage 分支**。
- 锁屏时的实际错误：unified log `subsystem == "PlayTools"` → `ScreenCaptureKit current-process capture failed: Error Domain=com.apple.ScreenCaptureKit.SCStreamErrorDomain Code=-3811`（SCStreamErrorCode.internalError），随后 `Failed to fetch CGImage`。无额外锁屏特判，是 SCK 在锁屏时给 -3811。
- 时间相关性（`log show process == loginwindow` 的 setScreenIsLocked）：lock 10:06:01.9→10:19:04 / 10:46:15→10:48:20 / 11:02:56→12:20:59；PlayTools SCK 错误分钟正好 [10:06-10:08]、[10:46-10:48]、[11:08-11:12]；解锁 12:20:59 后 connect 即成功。**锁屏与 SCK 报错完全对齐，锁屏是充分触发。**
- 另一种无关的失败：`AKPlugin.swift:152-155` 的 `Invalid height: inner 831.000000, outer 774.000000`（windowContentRect.height > CGWindowList windowBounds.height）→ return nil。出现在 game 被 kill 后重启（10:09、11:13）；不是锁屏。
- MAA 桌面客户端避免：同证书/同资源，但 `/Applications/MAA.app/Contents/MacOS/MAA` strings 有 `Disable screen sleep:` / `MAA is running; sleep is disabled.` / `MAAPreventSystemSleeping` / `NoDisplaySleepAssertion` → 它阻止 display sleep，所以长时间后台不会锁屏；若手动锁屏它也会遇到同一 SCK -3811。

## 补充：display sleep vs screen lock（2026-12-21 14:06）

- 本次三次 `CGSSessionScreenIsLocked=1` 全是 display sleep 触发：loginwindow log 紧邻 `[com.apple.SkyLight:display] [Display:Power] Event: Will Sleep` → `LWDisplayWillSleepCallback` → `startScreenLock` `kLWLockFromDisplayDim (5)`。所以更精确的表述是 **display asleep 导致 SCScreenshotManager 失败**，screen lock 是其结果。
- Apple DTS 论坛帖 827059 明确：display asleep 时 SCScreenshotManager 无法截窗口（"no direct way ... while the display is asleep"）；未说 "屏幕亮着但锁屏密码界面" 会失败。
- PlayTools 源码没有任何 `CGSSessionScreenIsLocked`/锁定判断，只调用 SCK；「display on + password lock screen」是否可截只能实测（未测；全部观测的锁屏都来自 display sleep）。需要手动锁屏（Ctrl+Cmd+Q 或 CGSession -suspend）再调 SCRN 验证，解完锁再测。

## 2026-12-21 22:00 · 新版资源 v6.23.5 检查：QuickSwitch workaround 仍需要

- 已装 resource `version.json`：`last_updated=2026-12-09 11:41:06.000`（activity 星星不愿入睡）。MaaResource main 的 `version.json`：`last_updated=2026-12-18 13:01:48.000`（activity 未许之地·复刻），12-09 后有 14 个提交，有更新；`maa-mcp install` 的 v6.23.5 包内 resource/version.json 也是 2026-12-18 13:01:48.000。
- 安装 v6.23.5 到 `/tmp/maa-mcp-install-test` 后比对：`tasks/UiTheme/QuickSwitch.json` sha256 `8ca2e30f…` 与 2026-12-09 的 `.m2-03-bak` **完全一致**；`template/QuickSwitch/Infrast.png` sha256 `fbff43ae…` 也一致 → 稳定版新资源仍有 `QuickSwitch@Base.templThreshold 0.7` + `maskRange [150,255]`、`QuickSwitch@ToInfrast@Entry` 无 override，**仍需要 maskRange [0,255] workaround**（0.690315 < 0.7）。
- 上游 `MaaAssistantArknights` dev-v2 已修（在 v6.23.5 发布之后，未含在此包）：`3493cb14` 移除 `QuickSwitch@Base.maskRange`、`127720c4` 移除 `templThreshold` 用默认 0.8。下次资源/版本再验证。

## 2026-12-22 · 完整日常链整链串联实测通过（`job-2`）

- **自动启动**：`maa_start_game` → `started`（`3490ms`，`127.0.0.1:1717`），`maa_connect` → `ready`。
- **窗口焦点/失焦现象（`job-1`）**：冷启动后直接提交 `StartUp`，`MatchTemplate` 连续 **114 次**以 `score: 0.97153` 命中 `GameStart.png`（`rect: [611, 652, 58, 58]`）并执行 `ClickSelf`，画面停在 `START` 界面（535s 后 cancel 释放租约）。用户手动点击后可进入游戏；取消后直接 `maa_screenshot` 一度返回纯黑帧，执行 `open -b com.hypergryph.arknights` 将窗口拉到前台后截图立即恢复正常（`开始唤醒` 界面）。
- **整链串联通过（`job-2`）**：窗口在前台时提交单 job `StartUp → Recruit → Infrast → Mall → Award`（沿用 `maskRange: [0, 255]` workaround，开启 `caffeinate -d -i -t 7200`）：
  - **状态**：`succeeded`，`elapsed_ms: 547674`（约 9.1 分钟），共 **821 条事件**。
  - **逐 task 结果**：`StartUp` / `Recruit` / `Infrast` / `Mall` / `Award` 全部 `succeeded`（`finished_tasks: [6, 7, 8, 9, 10]`），结尾 `AllTasksCompleted`。
- 原始记录：`.work/daily-chain-2/job-1-events.json`、`job-2-final.json`、`job-2-events.json`、`screen-after-cancel.png`、`screen-after-focus.png`。
