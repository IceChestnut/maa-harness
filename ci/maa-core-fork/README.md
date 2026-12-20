# maa-core fork：上游自动同步（GitHub Actions 模板）

用于 `IceChestnut/MaaAssistantArknights`（MaaCore fork）。把 [upstream-sync.yml](upstream-sync.yml) 复制到 fork 的 `.github/workflows/upstream-sync.yml`。

## 它做什么

- `schedule`（每天 03:23 UTC / 11:23 CST）或手动 `workflow_dispatch`（可传 `ref`，留空 = 最新 `v*` tag）
- `git fetch --tags upstream` → 解析目标（tag 或 branch）→ 若当前分支已包含则直接结束
- `git merge --no-ff` 到 `stone-guard` 分支：
  - 干净：推到 `sync/upstream-<ref>` 分支，开/更新 PR `Upstream sync: <ref>`，尝试 `gh pr merge --auto --merge`
  - 冲突：`git merge --abort`，建/评论 issue `Upstream sync conflict: <ref>`（列出冲突文件），job 失败
- 并发组 `sync-upstream`，不会重叠运行

## 一次性设置

1. **Fork** `MaaAssistantArknights/MaaAssistantArknights` 到自己的账号（上游默认分支是 `dev-v2`，许可证 AGPL-3.0-only，fork 和分发的二进制都要保留许可证并公开修改）。
2. 在 fork 里从 tag `v6.23.4`（当前基线）建 `stone-guard` 分支，把 Copilot 禁碎石补丁提交在上面。
3. 把本目录的 `upstream-sync.yml` 放到 `stone-guard` 分支的 `.github/workflows/upstream-sync.yml`。
4. **把 fork 的默认分支设为 `stone-guard`**（Settings → Branches → Default branch）。定时 workflow 只从默认分支读取；fork 默认分支原来是 `dev-v2`，不改的话定时任务不会跑（`workflow_dispatch` 也只能对默认分支上的 workflow 用）。
5. Actions 页启用 workflows（fork 默认禁用）。
6. Settings → General → Pull Requests → 勾选 **Allow auto-merge**（否则 `gh pr merge --auto` 只会打 warning，需要手动点合并）。
7. Settings → Actions → General → Workflow permissions 设为 **Read and write permissions**（workflow 里也声明了 `permissions:`）。
8. 建议给 `stone-guard` 加 branch protection：Require a pull request before merging + Require status checks to pass（fork 自己的 CI 检查名），这样自动合并只在 CI 绿了之后生效。

## `SYNC_TOKEN`（重要）

`GITHUB_TOKEN` 创建的事件**不会再触发其它 workflow**（GitHub 防递归规则）：用它推的分支、开的 PR 不会跑 fork 的 CI，`--auto` 就会在没检查的情况下直接合并。

做法：建一个 fine-grained PAT，只授权这个 fork 仓库：

- Contents: Read and write
- Pull requests: Read and write
- Issues: Read and write
- Workflows: Read and write（合并会改 `.github/workflows` 下的文件时需要）

加到 fork 的 Settings → Secrets and variables → Actions → New repository secret：`SYNC_TOKEN`。workflow 里用 `SYNC_TOKEN || github.token` 兜底；没有 secret 也能跑，只是 PR 不会触发 CI。

## 冲突时

workflow 不推任何东西，会开 issue 并失败。本地：

```sh
git fetch upstream --tags
git checkout stone-guard
git merge v6.23.5
# 解决冲突（主要可能在 CopilotTask.cpp / CopilotTask.h）
git push
```

## 注意

- GitHub 会在 fork 里默认禁用定时 workflow；且 60 天无仓库活动会停用定时任务（本 workflow 会定期推分支/开 PR，属于活动）。
- 如果不想走 PR，把 `Open or update the sync pull request` 这步改成 `git push origin HEAD:refs/heads/${BASE_BRANCH}` 即可直推；同样建议用 `SYNC_TOKEN`，否则推送不会触发 CI。
- 目前只跟踪稳定 tag（`v*`）；要跟 `dev-v2` 可在手动触发时传 `ref: dev-v2`，或把 `ref` 的默认解析改成 `dev-v2`。
- 补丁分支的构建/测试 CI（MaaCore 是 C++/CMake 项目）还需要在 fork 里另加；本模板只负责「上游更新 → 合并 → PR → 自动合并」。
- 每次合并后，`maa-harness` 侧要更新钉住的 fork commit / dylib 校验和（`docs/specs/m2-03-stone-audit.md` 的「待做」）。
- PR 的创建/更新改用 REST API（`curl` + `jq`）：刚改默认分支的 fork 上 `gh pr create`（GraphQL）会报 "No commits between ..."，REST 的 `POST /pulls` 可以。原生 auto-merge 被拒时（checks 排队时 merge state 是 `unstable`），workflow 会直接 `PUT /pulls/{n}/merge` 重试合并。

## 已落地补丁

`stone-guard.patch` 是当前 `stone-guard` 分支上的 Copilot 禁碎石补丁（commit `6ee63e2`）：`CopilotTask::set_params` 增加 `stone` 参数（默认 0）并对所有 ProcessTask 子任务设置 `StoneConfirm`/`UseStone` 的 times limit。

## CI 现实：用 Release Pipeline，不是 Unit Tests

上游 `Unit Tests` workflow 最后一次运行是 2026-04-10，已经废弃（且 v6.23.5 没有 `unit_test/` 目录，workflow_dispatch 的 selector 会 FileNotFoundError）。上游活跃 CI 是 `Release Pipeline`（`.github/workflows/ci.yml`，有 `workflow_dispatch`）：在 stone-guard 上手动 dispatch，16 分钟给出结果，Android/Ubuntu/Windows 构建成功，macOS runner 可能排队超时被 cancel。`ci.yml` 的 pull_request 触发只匹配 base `dev-v2`，对 `stone-guard` 的 PR 不会自动跑——手动 workflow_dispatch 或用后续补的 fork 专属 CI。
