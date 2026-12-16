//! Offline Box and copilot analysis. A recommendation never authorizes a game action.
use crate::Result;
mod training;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};
pub use training::Training;

pub const MAX_BYTES: usize = 2 * 1024 * 1024;
pub const DEMO: &[u8] = include_bytes!("../examples/box/demo.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Input {
    operators: Vec<Unit>,
    copilots: Vec<Plan>,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Unit {
    pub(crate) name: String,
    pub(crate) owned: Option<bool>,
    pub(crate) rarity: Option<u8>,
    pub(crate) elite: Option<u8>,
    pub(crate) level: Option<u8>,
    #[serde(default)]
    mastery: BTreeMap<String, u8>,
    #[serde(default)]
    modules: BTreeMap<String, u8>,
}

pub(crate) fn label(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.trim() == s && !s.chars().any(char::is_control)
}

impl Unit {
    fn valid(&self, roster: bool) -> bool {
        label(&self.name)
            && self.owned.is_some() == roster
            && self.rarity.is_none_or(|r| roster && (1..=6).contains(&r))
            && self.elite.is_none_or(|e| e <= 2)
            && self
                .level
                .is_none_or(|l| self.elite.is_some() && (1..=90).contains(&l))
            && self
                .mastery
                .iter()
                .chain(&self.modules)
                .all(|(key, &rank)| label(key) && rank <= 3)
    }
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Plan {
    id: String,
    stage: String,
    rating: u8,
    slots: Vec<Vec<Unit>>,
}

impl Plan {
    fn valid(&self) -> bool {
        label(&self.id)
            && label(&self.stage)
            && self.rating <= 100
            && (1..=12).contains(&self.slots.len())
            && self.slots.iter().all(|slot| {
                let mut seen = BTreeSet::new();
                (1..=12).contains(&slot.len())
                    && slot.iter().all(|u| u.valid(false) && seen.insert(&u.name))
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ready,
    Unknown,
    Blocked,
}

#[derive(Clone, Serialize)]
pub struct Gap {
    pub field: String,
    pub actual: Option<String>,
    pub required: String,
}

#[derive(Serialize)]
pub struct Choice {
    pub name: String,
    pub gaps: Vec<Gap>,
}

impl Choice {
    fn evaluate(req: &Unit, op: Option<&Unit>) -> Self {
        let mut gaps = Vec::new();
        if let Some(unit) = op.filter(|u| u.owned == Some(true)) {
            if let Some(elite) = req.elite {
                let tier = |e: u8, l: Option<u8>| match l {
                    Some(level) => format!("E{e} Lv{level}"),
                    None => format!("E{e}"),
                };
                // A higher promotion resets level. Only compare levels within the same tier.
                if unit.elite.is_none_or(|e| e < elite) {
                    gaps.push(Gap {
                        field: "elite".into(),
                        actual: unit.elite.map(|e| tier(e, unit.level)),
                        required: tier(elite, req.level),
                    });
                } else if unit.elite == Some(elite)
                    && let Some(level) = req.level
                    && unit.level.is_none_or(|l| l < level)
                {
                    gaps.push(Gap {
                        field: "level".into(),
                        actual: unit.level.map(|l| tier(elite, Some(l))),
                        required: tier(elite, Some(level)),
                    });
                }
            }
            for (field, wanted, known) in [
                ("mastery", &req.mastery, &unit.mastery),
                ("modules", &req.modules, &unit.modules),
            ] {
                for (key, minimum) in wanted {
                    let value = known.get(key);
                    if value.is_none_or(|v| v < minimum) {
                        gaps.push(Gap {
                            field: format!("{field}.{key}"),
                            actual: value.map(u8::to_string),
                            required: minimum.to_string(),
                        });
                    }
                }
            }
        } else {
            gaps.push(Gap {
                field: "owned".into(),
                actual: op.map(|_| "false".into()),
                required: "true".into(),
            });
        }
        Self {
            name: req.name.clone(),
            gaps,
        }
    }

    fn possible(&self) -> bool {
        self.gaps.iter().all(|gap| gap.actual.is_none())
    }
}

// Each operator has at most one owner. To free one, try moving its owner
// to another eligible choice first. At most 12 slots can participate.
fn assign(slots: &[Vec<Choice>], allowed: impl Fn(&Choice) -> bool) -> Option<Vec<String>> {
    fn place<'a>(
        slot: usize,
        slots: &'a [Vec<Choice>],
        allowed: &impl Fn(&Choice) -> bool,
        owner: &mut BTreeMap<&'a str, usize>,
        seen: &mut BTreeSet<&'a str>,
    ) -> bool {
        for choice in &slots[slot] {
            let name = choice.name.as_str();
            if !allowed(choice) || !seen.insert(name) {
                continue;
            }
            if let Some(previous) = owner.get(name).copied()
                && !place(previous, slots, allowed, owner, seen)
            {
                continue;
            }
            owner.insert(name, slot);
            return true;
        }
        false
    }
    let mut owner = BTreeMap::new();
    for i in 0..slots.len() {
        if !place(i, slots, &allowed, &mut owner, &mut BTreeSet::new()) {
            return None;
        }
    }
    let mut team = vec![String::new(); slots.len()];
    for (name, slot) in owner {
        team[slot] = name.to_owned();
    }
    Some(team)
}

#[derive(Serialize)]
pub struct Assessment {
    pub id: String,
    pub stage: String,
    pub rating: u8,
    pub status: Status,
    pub team: Vec<String>,
    pub slots: Vec<Vec<Choice>>,
    pub slot_conflict: bool,
}

impl Assessment {
    fn evaluate(plan: Plan, roster: &BTreeMap<String, Unit>) -> Self {
        let slots: Vec<Vec<_>> = plan
            .slots
            .iter()
            .map(|slot| {
                slot.iter()
                    .map(|req| Choice::evaluate(req, roster.get(&req.name)))
                    .collect()
            })
            .collect();
        let (status, team) = if let Some(team) = assign(&slots, |c| c.gaps.is_empty()) {
            (Status::Ready, team)
        } else if let Some(team) = assign(&slots, Choice::possible) {
            (Status::Unknown, team)
        } else {
            (Status::Blocked, Vec::new())
        };
        let slot_conflict =
            status == Status::Blocked && slots.iter().all(|slot| slot.iter().any(Choice::possible));
        Self {
            id: plan.id,
            slot_conflict,
            stage: plan.stage,
            rating: plan.rating,
            status,
            team,
            slots,
        }
    }
}

#[derive(Serialize)]
pub struct Report {
    pub plans: Vec<Assessment>,
    pub shortlist: BTreeMap<String, Vec<String>>,
    pub training: Vec<Training>,
}

pub const LIMIT: usize = 3;

pub fn demo() -> &'static Report {
    static REPORT: std::sync::LazyLock<Report> =
        std::sync::LazyLock::new(|| analyze(DEMO, &[]).expect("invalid built-in Box example"));
    &REPORT
}

impl Report {
    pub fn ready<'a>(&'a self, stage: &str) -> impl Iterator<Item = &'a Assessment> {
        self.plans
            .iter()
            .filter(move |p| p.stage == stage && p.status == Status::Ready)
    }
}

pub fn analyze(bytes: &[u8], excluded: &[String]) -> Result<Report> {
    if bytes.len() > MAX_BYTES {
        return Err("输入超过 2 MiB".into());
    }
    let (report, _) = evaluate(serde_json::from_slice(bytes)?, excluded)?;
    Ok(report)
}

pub(crate) fn evaluate(
    input: Input,
    excluded: &[String],
) -> Result<(Report, BTreeMap<String, Unit>)> {
    let mut roster = BTreeMap::new();
    for unit in input.operators {
        if !unit.valid(true) || roster.insert(unit.name.clone(), unit).is_some() {
            return Err("Box 记录无效或干员重名".into());
        }
    }
    let mut unique = BTreeMap::new();
    for plan in input.copilots {
        if !plan.valid() {
            return Err("作业 ID、关卡、评分、位置或练度要求无效".into());
        }
        if let Some(prev) = unique.get(&plan.id) {
            if prev != &plan {
                return Err(format!("作业编号 {} 对应多个不同版本", plan.id).into());
            }
        } else {
            unique.insert(plan.id.clone(), plan);
        }
    }
    let mut plans: Vec<_> = unique
        .into_values()
        .filter(|p| !excluded.contains(&p.id))
        .map(|p| Assessment::evaluate(p, &roster))
        .collect();
    plans.sort_by(|a, b| {
        (&a.stage, Reverse(a.rating), a.slots.len(), &a.id).cmp(&(
            &b.stage,
            Reverse(b.rating),
            b.slots.len(),
            &b.id,
        ))
    });
    let mut shortlist: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for plan in &plans {
        let ids = shortlist.entry(plan.stage.clone()).or_default();
        if plan.status == Status::Ready && ids.len() < LIMIT {
            ids.push(plan.id.clone());
        }
    }
    let training = training::rank(&plans);
    Ok((
        Report {
            plans,
            shortlist,
            training,
        },
        roster,
    ))
}
