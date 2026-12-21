# 真实回调样本：Depot / OperBox（2026-12-21）

从主界面提交两次只读任务，原始 `maa_get_job_events` 输出保存在 `.work/admin-validation/`（未入库）。环境同 [M2-03 实机记录](m2-03-validation.md)（MaaCore `stone-guard-6ee63e2`、资源 `2026-12-09 11:41:06.000`、PlayCover，`maa-mcp --allow-copilot` 会话）。

| job | 任务 | 结果 | events | SubTaskExtraInfo |
| --- | --- | --- | --- | --- |
| job-6 | `{"type":"Depot","params":{}}` | succeeded 14567ms | 37 | 7 × `what=DepotInfo` |
| job-7 | `{"type":"OperBox","params":{}}` | succeeded 62561ms | 139 | 41 × `what=OperBoxInfo` |

## DepotInfo（job-6）

`payload.details = { "data": "<JSON 字符串>", "done": false|true }`。

- `data` 解码后是 `{ "<item_id>": <count> }` 的字符串键整数表，逐步累计（增量回调）：7 条 `Done=false` 的 key 数 21 → 42 → 60 → 81 → 85 → 90，最后一条 `seq=34 done=true` 为完整表（90 个 key）。
- 每条回调都是当时的全量快照（后面覆盖前面），**只有 `done=true` 那一条是权威完整库存**。示例 key：`2001: 77000`、`2004: 342`、`30011: 5993`；含 `mod_unlock_token`、`mod_update_token_1`、`mod_update_token_2` 等非材料键，解析时要按数值过滤。
- 用于 P-06/P-09 的材料库存解析。原始文件：`handoff-depot-events.json`。

## OperBoxInfo（job-7）

`payload.details = { "all_opers": [...], "own_opers": [...], "done": false|true }`。

- `all_opers` 473 项：`{id, name, name_en, name_jp, name_kr, name_tw, own, rarity}`；`own` 的布尔值标记是否已拥有。
- `own_opers` 429 项：`{id, name, own, rarity, elite, level, potential}`，例 `{"id":"char_1046_sbell2","name":"圣聆初雪","own":true,"rarity":6,"elite":2,"level":90,"potential":1}`。
- **重名边界**：真实 `all_opers` 存在 10 个重名干员（阿米娅 3 种形态，以及集成战略干员/预备干员 `Pith`、`Touch`、`Sharp`、`Stormeye`、`暮落`、`郁金香`、`预备干员-*`）。`src/callbacks.rs` 的 `to_matching_operators` 会按 `name` 确定性去重（优先已拥有，再按更高 `(elite, level)` 保留），避免 `matching::analyze` 报「干员重名」。
- 41 条 `OperBoxInfo` 中前面 `done=false`（渐进），最后一条 `done=true` 是完整结果。`all_opers`/`own_opers` 只在最后为全量。
- 用于 M2-05a 干员练度与作业匹配。原始文件：`handoff-operbox-events.json`。

## StageDrops（job-2 / job-4）

来自 `Fight` 任务的 `SubTaskExtraInfo`（`what = "StageDrops"`），每次作战结算产生一条：

`payload.details = { "stage": { "stageCode": "1-7", "stageId": "main_01-07" }, "stars": 3, "drops": [...], "stats": [...] }`。

- `drops` 为**当次结算掉落**：`{ "dropType", "itemId", "itemName", "quantity" }`。
- `stats` 为**本 job 累计掉落**：`{ "addQuantity", "itemId", "itemName", "quantity" }`（`quantity` 为累计总量，`addQuantity` 为当次增量）。
- 已由 `src/callbacks.rs` 的 `parse_stagedrops_events` / `sum_stagedrops` 解析，用于 P-09 增量记账。原始文件：`handoff-events-job-2.json`（1 次）、`handoff-events-job-4.json`（3 次连续 `1-7`）。
