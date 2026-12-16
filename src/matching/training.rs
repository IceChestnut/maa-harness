use super::{Assessment, Choice, Gap, Status, assign};
use serde::Serialize;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

#[derive(Serialize)]
pub struct Unlock {
    pub id: String,
    pub stage: String,
    pub gaps: Vec<Gap>,
}

#[derive(Serialize)]
pub struct Training {
    pub name: String,
    pub appearances: usize,
    pub stages: BTreeSet<String>,
    pub unlocks: Vec<Unlock>,
}

fn trainable(choice: &Choice) -> bool {
    !choice.gaps.is_empty()
        && choice
            .gaps
            .iter()
            .all(|g| g.field != "owned" && g.actual.is_some())
}

// Change just this operator, then solve the entire squad again. A gap on
// a substitute does not imply that the plan needs that substitute.
fn unlock(plan: &Assessment, name: &str) -> Option<Unlock> {
    let team = assign(&plan.slots, |c| {
        c.gaps.is_empty() || (c.name == name && trainable(c))
    })?;
    let index = team.iter().position(|s| s == name)?;
    let choice = plan.slots[index].iter().find(|c| c.name == name)?;
    Some(Unlock {
        id: plan.id.clone(),
        stage: plan.stage.clone(),
        gaps: choice.gaps.clone(),
    })
}

pub(super) fn rank(plans: &[Assessment]) -> Vec<Training> {
    let mut stats = BTreeMap::new();
    for plan in plans {
        let mut mentioned = BTreeSet::new();
        let mut upgrades = BTreeSet::new();
        for choice in plan.slots.iter().flatten() {
            mentioned.insert(&choice.name);
            if trainable(choice) {
                upgrades.insert(&choice.name);
            }
        }
        for name in mentioned {
            let entry = stats.entry(name).or_insert_with(|| Training {
                name: name.clone(),
                appearances: 0,
                stages: BTreeSet::new(),
                unlocks: Vec::new(),
            });
            entry.appearances += 1;
            if plan.status != Status::Ready
                && upgrades.contains(name)
                && let Some(extra) = unlock(plan, name)
            {
                entry.stages.insert(plan.stage.clone());
                entry.unlocks.push(extra);
            }
        }
    }
    let mut result: Vec<_> = stats
        .into_values()
        .filter(|t| !t.unlocks.is_empty())
        .collect();
    // The stable sort preserves the operator name order from BTreeMap on ties.
    result.sort_by_key(|t| Reverse((t.unlocks.len(), t.stages.len(), t.appearances)));
    result
}
