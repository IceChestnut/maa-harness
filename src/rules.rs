//! Deterministic P-09 activity, periodic, recruit and promotion notification rules.
//!
//! These rules are pure functions over persisted snapshots. They never perform
//! I/O, never spend stones, never auto-upgrade operators and never trust a
//! daemon `succeeded` flag in place of verified stage completion.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    SidestoryFirstRun,
    SidestoryRerun,
    Vignette,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageKind {
    Normal,
    Ex,
    ExChallenge,
    Tr,
    Story,
}

impl StageKind {
    pub fn is_manual_only(self) -> bool {
        matches!(self, Self::Tr | Self::Story)
    }

    pub fn is_rerun_mission_target(self) -> bool {
        matches!(self, Self::Normal | Self::ExChallenge)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventStage {
    pub code: String,
    pub kind: StageKind,
    #[serde(default)]
    pub prior_cleared_3star: bool,
    #[serde(default)]
    pub rerun_mission_cleared: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventSnapshot {
    pub event_id: String,
    pub kind: EventKind,
    pub target_farm_stage: Option<String>,
    pub stages: Vec<EventStage>,
    pub hours_until_end: Option<u32>,
    #[serde(default)]
    pub shop_reminded_windows: BTreeSet<String>,
    #[serde(default)]
    pub story_collection_unlocked: bool,
    #[serde(default)]
    pub story_collection_notified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notification {
    pub dedupe_key: String,
    pub category: String,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventPlan {
    pub first_clear_targets: Vec<String>,
    pub rerun_mission_targets: Vec<String>,
    pub manual_stages: Vec<String>,
    pub switch_daily_to: Option<String>,
    pub notifications: Vec<Notification>,
}

const SHOP_WINDOWS: &[(&str, u32)] = &[("48h", 48), ("24h", 24), ("6h", 6)];

/// Evaluate one activity snapshot into deterministic execution targets and
/// deduplicated user notifications (P-09 rules 1–3).
pub fn plan_event(snapshot: &EventSnapshot) -> EventPlan {
    let mut plan = EventPlan::default();

    for stage in &snapshot.stages {
        if stage.kind.is_manual_only() {
            if !stage.prior_cleared_3star {
                plan.manual_stages.push(stage.code.clone());
            }
            continue;
        }
        if !stage.prior_cleared_3star {
            plan.first_clear_targets.push(stage.code.clone());
        } else if snapshot.kind == EventKind::SidestoryRerun
            && stage.kind.is_rerun_mission_target()
            && !stage.rerun_mission_cleared
        {
            plan.rerun_mission_targets.push(stage.code.clone());
        }
    }

    if !plan.manual_stages.is_empty() {
        plan.notifications.push(Notification {
            dedupe_key: format!(
                "{}:manual_stages:{}",
                snapshot.event_id,
                plan.manual_stages.join(",")
            ),
            category: "manual_required".into(),
            message: format!(
                "活动 {} 包含需手动处理的关卡：{}",
                snapshot.event_id,
                plan.manual_stages.join("、")
            ),
        });
    }

    if snapshot.kind == EventKind::SidestoryFirstRun
        && plan.first_clear_targets.is_empty()
        && plan.manual_stages.is_empty()
    {
        plan.switch_daily_to = snapshot.target_farm_stage.clone();
    }

    if snapshot.kind == EventKind::Vignette
        && !snapshot.story_collection_unlocked
        && !snapshot.story_collection_notified
    {
        plan.notifications.push(Notification {
            dedupe_key: format!("{}:story_collection_unlock", snapshot.event_id),
            category: "story_collection_unlock".into(),
            message: format!(
                "故事集活动 {} 请手动解锁“故事集”以领取成就奖励",
                snapshot.event_id
            ),
        });
    }

    if let Some(hours) = snapshot.hours_until_end
        && let Some((label, _)) = SHOP_WINDOWS
            .iter()
            .rev()
            .find(|(_, threshold)| hours <= *threshold)
        && !snapshot.shop_reminded_windows.contains(*label)
    {
        plan.notifications.push(Notification {
            dedupe_key: format!("{}:shop:{label}", snapshot.event_id),
            category: "shop_reminder".into(),
            message: format!(
                "活动 {} 距结束约 {} 小时，请及时手动兑换活动商店（{label}）",
                snapshot.event_id, hours
            ),
        });
    }

    plan
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnihilationStatus {
    Pending,
    Cleared,
    ManualRequired,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnihilationMap {
    pub map_id: String,
    pub status: AnnihilationStatus,
    #[serde(default)]
    pub reward_notified: bool,
    #[serde(default)]
    pub reward_claimed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnihilationPlan {
    pub first_clear_maps: Vec<String>,
    pub notifications: Vec<Notification>,
}

/// Evaluate periodic annihilation maps (P-09 rule 4).
pub fn plan_annihilation(maps: &[AnnihilationMap]) -> AnnihilationPlan {
    let mut plan = AnnihilationPlan::default();
    for map in maps {
        match map.status {
            AnnihilationStatus::Pending => plan.first_clear_maps.push(map.map_id.clone()),
            AnnihilationStatus::Cleared if !map.reward_claimed && !map.reward_notified => {
                plan.notifications.push(Notification {
                    dedupe_key: format!("{}:first_clear_reward", map.map_id),
                    category: "annihilation_reward".into(),
                    message: format!("新剿灭地图 {} 已首通，请手动领取首通奖励", map.map_id),
                });
            }
            AnnihilationStatus::Cleared | AnnihilationStatus::ManualRequired => {}
        }
    }
    plan
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecruitCombo {
    pub min_stars: u8,
    pub tags: Vec<String>,
}

/// Select the best recruitment tag combo (P-09 rule 5).
///
/// Always prefers the highest guaranteed star count, except when a 3★ or 4★
/// combo and a 1★ combo appear together while `prefer_1star_for_potential` and
/// `has_unmaxed_1star` are both true. Never overrides 5★ or 6★ combos.
pub fn select_recruit_combo<'a>(
    combos: &'a [RecruitCombo],
    prefer_1star_for_potential: bool,
    has_unmaxed_1star: bool,
) -> Option<&'a RecruitCombo> {
    let best = combos.iter().max_by_key(|combo| combo.min_stars)?;
    if prefer_1star_for_potential
        && has_unmaxed_1star
        && matches!(best.min_stars, 3 | 4)
        && let Some(one_star) = combos.iter().find(|combo| combo.min_stars == 1)
    {
        return Some(one_star);
    }
    Some(best)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperatorReadiness {
    pub operator_id: String,
    pub operator_name: String,
    pub target_milestone: String,
    pub materials_ready: bool,
    pub chip_synthesis_note: Option<String>,
    #[serde(default)]
    pub unlocks_copilots: Vec<String>,
    #[serde(default)]
    pub already_notified: bool,
}

/// Emit one notification per operator milestone when materials become ready (P-09 rule 6).
/// Never performs automatic upgrades or synthesis.
pub fn plan_operator_notifications(items: &[OperatorReadiness]) -> Vec<Notification> {
    let mut out = Vec::new();
    for item in items {
        if !item.materials_ready || item.already_notified {
            continue;
        }
        let mut parts = vec![format!(
            "干员「{}」目标 {} 所需材料已凑齐，请手动养成",
            item.operator_name, item.target_milestone
        )];
        if let Some(note) = &item.chip_synthesis_note {
            parts.push(format!("需先合成芯片：{note}"));
        }
        if !item.unlocks_copilots.is_empty() {
            parts.push(format!(
                "可解锁作业 {} 份（{}）",
                item.unlocks_copilots.len(),
                item.unlocks_copilots.join("、")
            ));
        }
        out.push(Notification {
            dedupe_key: format!("{}:{}", item.operator_id, item.target_milestone),
            category: "operator_material_ready".into(),
            message: parts.join("；"),
        });
    }
    out
}
