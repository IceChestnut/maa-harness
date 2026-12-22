//! Offline cache and parser for Arknights official promotion recipes
//! from `Kengxxiao/ArknightsGameData`.
//!
//! Fetches `gamedata_const.json` (LMD costs), `character_table.json` (per-phase
//! `maxLevel` and `evolveCost` materials including class dualchips and T4/T5
//! materials), and `item_table.json` (official Chinese item display names).

use crate::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;

pub const DEFAULT_CONST_URL: &str = "https://raw.githubusercontent.com/Kengxxiao/ArknightsGameData/master/zh_CN/gamedata/excel/gamedata_const.json";
pub const DEFAULT_CHAR_URL: &str = "https://raw.githubusercontent.com/Kengxxiao/ArknightsGameData/master/zh_CN/gamedata/excel/character_table.json";
pub const DEFAULT_ITEM_URL: &str = "https://raw.githubusercontent.com/Kengxxiao/ArknightsGameData/master/zh_CN/gamedata/excel/item_table.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvolveItem {
    pub item_id: String,
    pub required: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvolvePhase {
    /// Target elite phase (`1` = E0→E1, `2` = E1→E2).
    pub target_elite: u8,
    /// Required level of the *previous* elite phase (`target_elite - 1`) before promoting.
    pub prereq_level: u8,
    /// Official LMD (`4001`) cost from `gamedata_const.json`'s `evolveGoldCost`.
    pub gold: u32,
    /// Exact item materials from `character_table.json`'s `phases[target].evolveCost`.
    pub items: Vec<EvolveItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperatorRecipe {
    pub id: String,
    pub name: String,
    pub rarity: u8,
    pub phases: Vec<EvolvePhase>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GameDataCache {
    pub synced_at_ms: u64,
    /// Keyed by operator display name (and looked up by `id` via `by_id` fallback).
    pub operators: BTreeMap<String, OperatorRecipe>,
    #[serde(default)]
    pub operators_by_id: BTreeMap<String, String>,
    #[serde(default)]
    pub item_names: BTreeMap<String, String>,
}

impl GameDataCache {
    pub fn find_operator(&self, id: Option<&str>, name: &str) -> Option<&OperatorRecipe> {
        if let Some(op_id) = id
            && let Some(mapped_name) = self.operators_by_id.get(op_id)
            && let Some(rec) = self.operators.get(mapped_name)
        {
            return Some(rec);
        }
        self.operators.get(name)
    }
}

/// Compute the combined promotion requirements from `current_elite` to `target_elite`.
///
/// Returns `(prereq_elite, prereq_level, combined_materials_including_lmd)`.
pub fn promotion_requirements(
    recipe: &OperatorRecipe,
    current_elite: u8,
    target_elite: u8,
) -> Option<(u8, u8, Vec<EvolveItem>)> {
    if target_elite <= current_elite {
        return None;
    }
    let mut totals: BTreeMap<String, u32> = BTreeMap::new();
    let mut prereq_elite = target_elite - 1;
    let mut prereq_level = 0u8;
    for step in (current_elite + 1)..=target_elite {
        let phase = recipe.phases.iter().find(|p| p.target_elite == step)?;
        if step == target_elite {
            prereq_elite = step - 1;
            prereq_level = phase.prereq_level;
        }
        if phase.gold > 0 {
            *totals.entry("4001".to_owned()).or_insert(0) += phase.gold;
        }
        for item in &phase.items {
            *totals.entry(item.item_id.clone()).or_insert(0) += item.required;
        }
    }
    // Put LMD (`4001`) last for nicer display order.
    let mut items: Vec<EvolveItem> = totals
        .into_iter()
        .map(|(item_id, required)| EvolveItem { item_id, required })
        .collect();
    items.sort_by_key(|i| (i.item_id == "4001", i.item_id.clone()));
    Some((prereq_elite, prereq_level, items))
}

fn parse_rarity(v: Option<&Value>) -> Option<u8> {
    match v? {
        Value::Number(n) => {
            let raw = n.as_u64()?;
            if raw <= 5 {
                Some((raw + 1) as u8)
            } else {
                None
            }
        }
        Value::String(s) => s.strip_prefix("TIER_")?.parse::<u8>().ok(),
        _ => None,
    }
}

/// Build a compact [`GameDataCache`] from raw `gamedata_const`, `character_table`,
/// and `item_table` JSON payloads.
pub fn build_cache_from_raw(
    const_val: &Value,
    char_val: &Value,
    item_val: &Value,
    synced_at_ms: u64,
) -> Result<GameDataCache> {
    let gold_table = const_val
        .get("evolveGoldCost")
        .and_then(Value::as_array)
        .ok_or("gamedata_const.json 缺少 evolveGoldCost")?;

    let chars = char_val
        .as_object()
        .ok_or("character_table.json 顶层必须是对象")?;

    let mut operators = BTreeMap::new();
    let mut operators_by_id = BTreeMap::new();

    for (id, entry) in chars {
        if !id.starts_with("char_") {
            continue;
        }
        let Some(name) = entry.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(rarity) = parse_rarity(entry.get("rarity")) else {
            continue;
        };
        let Some(raw_phases) = entry.get("phases").and_then(Value::as_array) else {
            continue;
        };
        let mut phases = Vec::new();
        for target_elite in 1..raw_phases.len() {
            let Some(prev_max) = raw_phases[target_elite - 1]
                .get("maxLevel")
                .and_then(Value::as_u64)
            else {
                continue;
            };
            let gold = gold_table
                .get(usize::from(rarity.saturating_sub(1)))
                .and_then(Value::as_array)
                .and_then(|row| row.get(target_elite - 1))
                .and_then(Value::as_i64)
                .filter(|&g| g > 0)
                .unwrap_or(0) as u32;
            let Some(raw_costs) = raw_phases[target_elite]
                .get("evolveCost")
                .and_then(Value::as_array)
            else {
                continue;
            };
            let items: Vec<EvolveItem> = raw_costs
                .iter()
                .filter_map(|c| {
                    let item_id = c.get("id")?.as_str()?.to_owned();
                    let count = c.get("count")?.as_u64()?;
                    let required = u32::try_from(count).ok()?;
                    Some(EvolveItem { item_id, required })
                })
                .collect();
            if !items.is_empty() || gold > 0 {
                phases.push(EvolvePhase {
                    target_elite: target_elite as u8,
                    prereq_level: prev_max.min(255) as u8,
                    gold,
                    items,
                });
            }
        }
        if !phases.is_empty() {
            operators_by_id.insert(id.clone(), name.to_owned());
            operators.insert(
                name.to_owned(),
                OperatorRecipe {
                    id: id.clone(),
                    name: name.to_owned(),
                    rarity,
                    phases,
                },
            );
        }
    }

    let mut item_names = BTreeMap::new();
    if let Some(items_obj) = item_val.get("items").and_then(Value::as_object) {
        for (item_id, item) in items_obj {
            if let Some(name) = item.get("name").and_then(Value::as_str) {
                item_names.insert(item_id.clone(), name.to_owned());
            }
        }
    }

    Ok(GameDataCache {
        synced_at_ms,
        operators,
        operators_by_id,
        item_names,
    })
}

fn fetch_json(agent: &ureq::Agent, url: &str) -> Result<Value> {
    let mut resp = agent.get(url).call()?;
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_vec()?;
    let val: Value = serde_json::from_slice(&bytes)?;
    Ok(val)
}

/// Fetch official Arknights promotion recipes and item names from `ArknightsGameData`.
/// Honors standard proxy env vars (`HTTPS_PROXY` etc.).
pub fn fetch_gamedata(synced_at_ms: u64) -> Result<GameDataCache> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .proxy(ureq::Proxy::try_from_env())
        .build();
    let agent: ureq::Agent = config.into();
    let const_val = fetch_json(&agent, DEFAULT_CONST_URL)?;
    let char_val = fetch_json(&agent, DEFAULT_CHAR_URL)?;
    let item_val = fetch_json(&agent, DEFAULT_ITEM_URL)?;
    build_cache_from_raw(&const_val, &char_val, &item_val, synced_at_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_real_schema_and_sums_multistep_promotion() {
        let const_val = json!({
            "evolveGoldCost": [[-1, -1], [-1, -1], [10000, -1], [15000, 60000], [20000, 120000], [30000, 180000]]
        });
        let char_val = json!({
            "char_350_surtr": {
                "name": "史尔特尔",
                "rarity": "TIER_6",
                "phases": [
                    {"maxLevel": 50, "evolveCost": null},
                    {"maxLevel": 80, "evolveCost": [{"id": "3221", "count": 5}, {"id": "30012", "count": 12}]},
                    {"maxLevel": 90, "evolveCost": [{"id": "3223", "count": 4}, {"id": "30115", "count": 4}, {"id": "30054", "count": 5}]}
                ]
            },
            "token_10001_foo": {
                "name": "召唤物",
                "rarity": "TIER_6",
                "phases": []
            }
        });
        let item_val = json!({
            "items": {
                "3223": {"name": "近卫双芯片"},
                "30115": {"name": "聚合剂"}
            }
        });

        let cache = build_cache_from_raw(&const_val, &char_val, &item_val, 1234).unwrap();
        assert_eq!(cache.operators.len(), 1);
        assert_eq!(
            cache.item_names.get("3223").map(String::as_str),
            Some("近卫双芯片")
        );

        let rec = cache
            .find_operator(Some("char_350_surtr"), "史尔特尔")
            .unwrap();
        let (pe, pl, items) = promotion_requirements(rec, 1, 2).unwrap();
        assert_eq!((pe, pl), (1, 80));
        assert!(items.contains(&EvolveItem {
            item_id: "3223".into(),
            required: 4
        }));
        assert!(items.contains(&EvolveItem {
            item_id: "4001".into(),
            required: 180_000
        }));

        // E0 -> E2 sums both transitions.
        let (pe0, pl0, items0) = promotion_requirements(rec, 0, 2).unwrap();
        assert_eq!((pe0, pl0), (1, 80));
        assert!(items0.contains(&EvolveItem {
            item_id: "4001".into(),
            required: 210_000
        }));
        assert!(items0.contains(&EvolveItem {
            item_id: "3221".into(),
            required: 5
        }));
        assert!(items0.contains(&EvolveItem {
            item_id: "3223".into(),
            required: 4
        }));
    }
}
