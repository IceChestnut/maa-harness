//! Parsers for real MaaCore / `maa-mcp` read-only callback event streams.
//!
//! Schemas match the real PlayCover samples documented in
//! `docs/specs/real-callback-samples.md`:
//! - `DepotInfo`: progressive `SubTaskExtraInfo` snapshots whose `details.data`
//!   is a JSON-encoded map of `{ "<item_id>": <count> }`. Only `done: true` is
//!   treated as the authoritative complete inventory.
//! - `OperBoxInfo`: progressive `SubTaskExtraInfo` snapshots containing
//!   `all_opers` and `own_opers`. Only `done: true` is accepted as complete.
//! - `StageDrops`: per-clear `SubTaskExtraInfo` snapshots from `Fight` tasks
//!   containing `stage`, `stars`, per-run `drops`, and cumulative `stats`.

use crate::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Complete material inventory snapshot from a `Depot` task (`done: true`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DepotSnapshot {
    /// All integer-valued entries in `details.data`, including non-numeric keys
    /// such as `mod_unlock_token` and `mod_update_token_*`.
    pub items: BTreeMap<String, u32>,
}

impl DepotSnapshot {
    /// Return only entries whose key is an ASCII decimal item ID (e.g. `"30011"`).
    pub fn material_items(&self) -> BTreeMap<String, u32> {
        self.items
            .iter()
            .filter(|(k, _)| !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()))
            .map(|(k, v)| (k.clone(), *v))
            .collect()
    }

    /// Map numeric material counts to `reserves` inventory keys using an optional
    /// `item_id -> display_name` table (unknown IDs keep their raw ID string).
    pub fn to_inventory(&self, id_to_name: &BTreeMap<String, String>) -> BTreeMap<String, u32> {
        self.material_items()
            .into_iter()
            .map(|(id, count)| {
                let key = id_to_name.get(&id).cloned().unwrap_or(id);
                (key, count)
            })
            .collect()
    }
}

/// Entry from `OperBoxInfo.details.all_opers`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllOperator {
    pub id: String,
    pub name: String,
    pub own: bool,
    pub rarity: u8,
}

/// Entry from `OperBoxInfo.details.own_opers`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnedOperator {
    pub id: String,
    pub name: String,
    pub own: bool,
    pub rarity: u8,
    pub elite: u8,
    pub level: u8,
    pub potential: u8,
}

/// Complete operator roster snapshot from an `OperBox` task (`done: true`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperBoxSnapshot {
    pub all_opers: Vec<AllOperator>,
    pub own_opers: Vec<OwnedOperator>,
}

impl OperBoxSnapshot {
    /// Returns `true` if any 1★ operator is unowned or below max potential (6).
    /// Feeds `rules::select_recruit_combo`'s `has_unmaxed_1star` flag.
    pub fn has_unmaxed_1star(&self) -> bool {
        let unowned_1star = self.all_opers.iter().any(|op| op.rarity == 1 && !op.own);
        let unmaxed_owned = self
            .own_opers
            .iter()
            .any(|op| op.rarity == 1 && op.potential < 6);
        unowned_1star || unmaxed_owned
    }

    /// Convert to the `operators` array shape accepted by `matching` / `reserves`.
    ///
    /// - Real `OperBoxInfo` contains duplicate display names (e.g. Amiya's 3 class
    ///   forms and Integrated Strategies reserve operators). Since `matching` keys
    ///   by `name`, duplicates are collapsed deterministically (preferring owned
    ///   entries, then highest `(elite, level)`).
    /// - `OperBoxInfo` does not carry skill mastery or module levels, so those maps
    ///   are intentionally left omitted (`matching` then reports them as `unknown`).
    pub fn to_matching_operators(&self) -> Vec<Value> {
        let owned_by_id: BTreeMap<&str, &OwnedOperator> = self
            .own_opers
            .iter()
            .map(|op| (op.id.as_str(), op))
            .collect();
        let mut by_name: BTreeMap<&str, ((bool, u8, u8), Value)> = BTreeMap::new();
        for op in &self.all_opers {
            let owned = if op.own {
                owned_by_id.get(op.id.as_str()).copied()
            } else {
                None
            };
            let elite = owned.filter(|o| o.elite <= 2).map(|o| o.elite);
            let level = owned
                .filter(|_| elite.is_some())
                .filter(|o| (1..=90).contains(&o.level))
                .map(|o| o.level);
            let score = (op.own, elite.unwrap_or(0), level.unwrap_or(0));

            let mut obj = json!({
                "name": op.name,
                "owned": op.own,
                "rarity": op.rarity,
            });
            if let Some(e) = elite {
                obj["elite"] = json!(e);
                if let Some(l) = level {
                    obj["level"] = json!(l);
                }
            }

            match by_name.get(op.name.as_str()) {
                Some((prev_score, _)) if *prev_score >= score => {}
                _ => {
                    by_name.insert(op.name.as_str(), (score, obj));
                }
            }
        }
        by_name.into_values().map(|(_, obj)| obj).collect()
    }
}

/// Parse the authoritative `DepotSnapshot` from raw `maa_get_job_events` entries.
///
/// Progressive callbacks with `done: false` are ignored; the last
/// `SubTaskExtraInfo` with `what == "DepotInfo"` and `done == true` is parsed.
pub fn parse_depot_events(raw_events: &[Value]) -> Result<DepotSnapshot> {
    let details = find_done_extra_info(raw_events, "DepotInfo")
        .ok_or("未找到 done=true 的 DepotInfo 回调")?;
    let data_str = details
        .get("data")
        .and_then(Value::as_str)
        .ok_or("DepotInfo 缺少字符串字段 data")?;
    let raw_map: BTreeMap<String, Value> = serde_json::from_str(data_str)?;
    let mut items = BTreeMap::new();
    for (key, value) in raw_map {
        if let Some(count) = value.as_u64() {
            let count = u32::try_from(count).map_err(|_| "DepotInfo 物品数量超出 u32 范围")?;
            items.insert(key, count);
        }
    }
    Ok(DepotSnapshot { items })
}

/// Parse the authoritative `OperBoxSnapshot` from raw `maa_get_job_events` entries.
///
/// Progressive callbacks with `done: false` are ignored; the last
/// `SubTaskExtraInfo` with `what == "OperBoxInfo"` and `done == true` is parsed.
pub fn parse_operbox_events(raw_events: &[Value]) -> Result<OperBoxSnapshot> {
    let details = find_done_extra_info(raw_events, "OperBoxInfo")
        .ok_or("未找到 done=true 的 OperBoxInfo 回调")?;
    let all_opers: Vec<AllOperator> = match details.get("all_opers") {
        Some(v) => serde_json::from_value(v.clone())?,
        None => return Err("OperBoxInfo 缺少字段 all_opers".into()),
    };
    let own_opers: Vec<OwnedOperator> = match details.get("own_opers") {
        Some(v) => serde_json::from_value(v.clone())?,
        None => return Err("OperBoxInfo 缺少字段 own_opers".into()),
    };
    Ok(OperBoxSnapshot {
        all_opers,
        own_opers,
    })
}

fn find_done_extra_info<'a>(raw_events: &'a [Value], what: &str) -> Option<&'a Value> {
    raw_events.iter().rev().find_map(|event| {
        if event.get("kind").and_then(Value::as_str) != Some("SubTaskExtraInfo") {
            return None;
        }
        let payload = event.get("payload")?;
        if payload.get("what").and_then(Value::as_str) != Some(what) {
            return None;
        }
        let details = payload.get("details")?;
        if details.get("done").and_then(Value::as_bool) != Some(true) {
            return None;
        }
        Some(details)
    })
}

/// Stage metadata inside a `StageDrops` callback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageRef {
    #[serde(rename = "stageCode")]
    pub stage_code: String,
    #[serde(rename = "stageId")]
    pub stage_id: String,
}

/// One dropped item entry inside `StageDrops.details.drops`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DropEntry {
    #[serde(rename = "dropType")]
    pub drop_type: String,
    #[serde(rename = "itemId")]
    pub item_id: String,
    #[serde(rename = "itemName")]
    pub item_name: String,
    pub quantity: u32,
}

/// Cumulative item stat inside `StageDrops.details.stats`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DropStat {
    #[serde(rename = "addQuantity")]
    pub add_quantity: u32,
    #[serde(rename = "itemId")]
    pub item_id: String,
    #[serde(rename = "itemName")]
    pub item_name: String,
    pub quantity: u32,
}

/// One battle clear reported by a `SubTaskExtraInfo` (`what == "StageDrops"`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageDropRun {
    pub stage: StageRef,
    pub stars: u8,
    #[serde(default)]
    pub drops: Vec<DropEntry>,
    #[serde(default)]
    pub stats: Vec<DropStat>,
}

/// Extract all `StageDrops` entries from a raw `maa_get_job_events` stream.
pub fn parse_stagedrops_events(raw_events: &[Value]) -> Result<Vec<StageDropRun>> {
    let mut runs = Vec::new();
    for event in raw_events {
        if event.get("kind").and_then(Value::as_str) != Some("SubTaskExtraInfo") {
            continue;
        }
        let Some(payload) = event.get("payload") else {
            continue;
        };
        if payload.get("what").and_then(Value::as_str) != Some("StageDrops") {
            continue;
        }
        let details = payload
            .get("details")
            .ok_or("StageDrops 缺少字段 details")?;
        let run: StageDropRun = serde_json::from_value(details.clone())?;
        runs.push(run);
    }
    Ok(runs)
}

/// Sum per-run `drops` across `StageDrops` events keyed by `item_id` for
/// incremental inventory accounting (`P-09` rule 6).
pub fn sum_stagedrops(runs: &[StageDropRun]) -> BTreeMap<String, u32> {
    let mut totals = BTreeMap::new();
    for run in runs {
        for drop in &run.drops {
            *totals.entry(drop.item_id.clone()).or_insert(0u32) += drop.quantity;
        }
    }
    totals
}
