//! Offline parser and ranker for cached Penguin Statistics `/result/matrix` snapshots.
//!
//! Core planning never hits the network directly: callers fetch and cache the
//! matrix JSON separately (respecting CC BY-NC 4.0 and rate limits), then pass
//! it here with explicit sample thresholds and AP costs.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;

pub const DEFAULT_MATRIX_URL: &str = "https://penguin-stats.io/PenguinStats/api/v2/result/matrix";

/// Fetch and validate a Penguin Statistics `/result/matrix` snapshot.
/// Honors standard proxy env vars (`HTTPS_PROXY` etc.).
pub fn fetch_matrix(url: &str) -> crate::Result<MatrixSnapshot> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .proxy(ureq::Proxy::try_from_env())
        .build();
    let agent: ureq::Agent = config.into();
    let mut resp = agent.get(url).call()?;
    let bytes = resp.body_mut().read_to_vec()?;
    let snapshot: MatrixSnapshot = serde_json::from_slice(&bytes)?;
    Ok(snapshot)
}

/// Built-in AP costs for common permanent stages used when ranking cached
/// Penguin Statistics snapshots.
pub fn default_ap_costs() -> BTreeMap<String, u32> {
    [
        ("main_01-07", 6),
        ("main_02-04", 12),
        ("main_04-06", 21),
        ("main_06-05", 18),
        ("main_07-15", 18),
        ("main_08-08", 18),
        ("main_09-04", 18),
        ("main_10-06", 18),
        ("main_11-15", 18),
        ("main_12-12", 18),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MatrixSnapshot {
    pub matrix: Vec<MatrixEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MatrixEntry {
    #[serde(rename = "stageId")]
    pub stage_id: String,
    #[serde(rename = "itemId")]
    pub item_id: String,
    pub quantity: u64,
    pub times: u64,
    #[serde(default)]
    pub start: Option<u64>,
    #[serde(default)]
    pub end: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StageEfficiency {
    pub stage_id: String,
    pub item_id: String,
    pub drop_rate: f64,
    pub sanity_per_item: f64,
    pub samples: u64,
}

/// Rank open stages that drop `item_id` by lowest expected sanity per item,
/// ignoring stages with fewer than `min_samples` reports or unknown AP cost.
pub fn rank_stages_for_item(
    snapshot: &MatrixSnapshot,
    item_id: &str,
    ap_costs: &BTreeMap<String, u32>,
    min_samples: u64,
) -> Vec<StageEfficiency> {
    let mut ranked: Vec<StageEfficiency> = snapshot
        .matrix
        .iter()
        .filter(|entry| {
            entry.item_id == item_id && entry.times >= min_samples && entry.quantity > 0
        })
        .filter_map(|entry| {
            let cost = *ap_costs.get(&entry.stage_id)?;
            if cost == 0 {
                return None;
            }
            let drop_rate = entry.quantity as f64 / entry.times as f64;
            let sanity_per_item = cost as f64 / drop_rate;
            Some(StageEfficiency {
                stage_id: entry.stage_id.clone(),
                item_id: entry.item_id.clone(),
                drop_rate,
                sanity_per_item,
                samples: entry.times,
            })
        })
        .collect();
    ranked.sort_by(|a, b| {
        a.sanity_per_item
            .total_cmp(&b.sanity_per_item)
            .then_with(|| b.samples.cmp(&a.samples))
            .then_with(|| a.stage_id.cmp(&b.stage_id))
    });
    ranked
}
