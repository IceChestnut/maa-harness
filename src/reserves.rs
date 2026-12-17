//! Offline snapshots only. A plan is never an instruction to spend resources.
use crate::{
    Result,
    matching::{self, label},
};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

pub const DEMO: &[u8] = include_bytes!("../examples/reserves/demo.json");
const BASELINE: u8 = 20;
type Bill = BTreeMap<String, u32>;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Period {
    Event,
    Off,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Snapshot {
    period: Period,
    #[serde(rename = "box")]
    roster: matching::Input,
    costs: BTreeMap<String, Cost>,
    #[serde(default)]
    recipes: BTreeMap<String, Bill>,
    inventory: Bill,
    #[serde(default)]
    stock_targets: Bill,
    routes: Vec<Route>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Cost {
    e1: Option<Bill>,
    e2: Option<Bill>,
    leveling: Option<Bill>,
    extra: Option<Bill>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Event,
    Chip,
    Regular,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    stage: String,
    kind: Kind,
    item: String,
    open: bool,
    auto_deploy: bool,
    #[serde(default)]
    orundum: bool,
}

fn valid_bill(bill: &Bill) -> bool {
    bill.iter().all(|(item, &n)| label(item) && n > 0)
}

impl Snapshot {
    fn validate(&self) -> Result<()> {
        if self.inventory.keys().any(|s| !label(s))
            || !valid_bill(&self.stock_targets)
            || self
                .stock_targets
                .keys()
                .any(|k| self.recipes.contains_key(k))
        {
            return Err("库存或储备目标无效".into());
        }
        for (name, cost) in &self.costs {
            if !label(name)
                || [&cost.e1, &cost.e2, &cost.leveling, &cost.extra]
                    .into_iter()
                    .flatten()
                    .any(|bill| !valid_bill(bill))
            {
                return Err("材料清单必须包含有效材料名与正整数数量".into());
            }
        }
        for (item, parts) in &self.recipes {
            if !label(item)
                || parts.is_empty()
                || !valid_bill(parts)
                || parts.keys().any(|p| self.recipes.contains_key(p))
            {
                return Err("合成配方必须是非空单层配方".into());
            }
        }
        let mut stages = BTreeSet::new();
        let chip_items: BTreeSet<_> = self
            .routes
            .iter()
            .filter(|r| r.kind == Kind::Chip)
            .map(|r| &r.item)
            .collect();
        for r in &self.routes {
            if !label(&r.item)
                || !label(&r.stage)
                || !stages.insert(&r.stage)
                || self.recipes.contains_key(&r.item)
                || (r.kind != Kind::Chip && chip_items.contains(&r.item))
                || (r.stage == "1-7" && r.kind != Kind::Regular)
                || (r.orundum && r.kind != Kind::Event)
            {
                return Err("关卡重复、类型冲突或掉落物不是可刷的原料".into());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Serialize)]
pub struct Goal {
    pub name: String,
    pub appearances: usize,
    pub elite: Option<u8>,
    pub level: Option<u8>,
    pub baseline: bool,
    pub steps: Vec<&'static str>,
    pub copilots: Vec<String>,
    pub materials: BTreeMap<String, u64>,
}

#[derive(Serialize)]
pub struct Need {
    pub required: u64,
    pub stock: Option<u32>,
    pub missing: Option<u64>,
    pub craft: bool,
    pub first_for: Option<String>,
    #[serde(skip)]
    priority: usize,
}

#[derive(Serialize)]
pub struct Decision {
    pub stage: Option<String>,
    pub item: Option<String>,
    pub reason: &'static str,
}

#[derive(Serialize)]
pub struct Plan {
    pub period: Period,
    pub baseline_level: u8,
    pub goals: Vec<Goal>,
    pub needs: BTreeMap<String, Need>,
    pub chip_queue: Vec<String>,
    pub review: Vec<String>,
    pub decision: Decision,
}

fn goals(
    report: &matching::Report,
    roster: &BTreeMap<String, matching::Unit>,
    costs: &BTreeMap<String, Cost>,
    review: &mut Vec<String>,
) -> Vec<Goal> {
    let ranked: BTreeMap<_, _> = report
        .training
        .iter()
        .enumerate()
        .map(|(i, t)| (&t.name, (i, t)))
        .collect();
    let mut goals = Vec::new();
    let mut appearances = BTreeMap::new();
    for plan in &report.plans {
        let names: BTreeSet<_> = plan.slots.iter().flatten().map(|c| &c.name).collect();
        for name in names {
            *appearances.entry(name).or_insert(0usize) += 1;
        }
    }
    for op in roster.values().filter(|o| o.owned == Some(true)) {
        let name = &op.name;
        let demand = ranked.get(name);
        let baseline = match (op.rarity, op.elite, op.level) {
            (Some(6), Some(elite), Some(level)) => (elite, level) < (2, BASELINE),
            (Some(6) | None, _, _) => {
                review.push(format!("{name} 缺少星级或当前练度"));
                continue;
            }
            _ => false,
        };
        if !baseline && demand.is_none() {
            continue;
        }
        let mut goal = Goal {
            name: name.clone(),
            elite: op.elite,
            level: op.level,
            appearances: appearances.get(name).copied().unwrap_or(0),
            baseline,
            steps: Vec::new(),
            materials: BTreeMap::new(),
            copilots: demand
                .map(|(_, t)| t.unlocks.iter().map(|u| u.id.clone()).collect())
                .unwrap_or_default(),
        };
        let empty = Cost::default();
        let cost = costs.get(name).unwrap_or(&empty);
        let mut add = |step, bill: &Option<Bill>| {
            goal.steps.push(step);
            if let Some(bill) = bill {
                for (item, &qty) in bill {
                    *goal.materials.entry(item.clone()).or_default() += u64::from(qty);
                }
            } else {
                review.push(format!("{name} 缺少 {step} 的剩余成本"));
            }
        };
        if baseline {
            if op.elite == Some(0) {
                add("e1", &cost.e1);
            }
            if op.elite < Some(2) {
                add("e2", &cost.e2);
            }
            add("leveling", &cost.leveling);
        }
        // Extra means an explicitly budgeted increment beyond the six-star reserve.
        if demand.is_some() && cost.extra.is_some() {
            add("extra", &cost.extra);
        }
        goals.push(goal);
    }
    goals.sort_by_key(|g| {
        (
            ranked.get(&g.name).map_or(usize::MAX, |(i, _)| *i),
            Reverse(g.appearances),
        )
    });
    goals
}

struct Ledger<'a> {
    inventory: &'a Bill,
    recipes: &'a BTreeMap<String, Bill>,
    needs: BTreeMap<String, Need>,
}

impl Ledger<'_> {
    // Only a newly uncovered unit consumes ingredients. Reusing the full
    // cumulative deficit here would double-count the earlier operators.
    fn reserve(&mut self, item: &str, count: u64, rank: usize, who: &str) -> Result<()> {
        let n = self.needs.entry(item.into()).or_insert_with(|| Need {
            required: 0,
            stock: self.inventory.get(item).copied(),
            missing: None,
            craft: self.recipes.contains_key(item),
            priority: usize::MAX,
            first_for: None,
        });
        n.required = n.required.checked_add(count).ok_or("需求量溢出")?;
        let Some(stock) = n.stock else { return Ok(()) };
        let missing = n.required.saturating_sub(u64::from(stock));
        let added = missing - n.missing.unwrap_or(0);
        n.missing = Some(missing);
        if added == 0 {
            return Ok(());
        }
        if n.first_for.is_none() {
            n.first_for = Some(who.into());
            n.priority = rank;
        }
        let recipes = self.recipes;
        if let Some(parts) = recipes.get(item) {
            for (part, &qty) in parts {
                self.reserve(
                    part,
                    added.checked_mul(u64::from(qty)).ok_or("合成数量溢出")?,
                    rank,
                    who,
                )?;
            }
        }
        Ok(())
    }
}

fn choose<'a>(
    period: Period,
    routes: impl Iterator<Item = &'a Route>,
    needs: &BTreeMap<String, Need>,
    targets: &Bill,
    review: &[String],
) -> Decision {
    let hold = |reason| Decision {
        stage: None,
        item: None,
        reason,
    };
    if !review.is_empty() {
        return hold("needs_review");
    }
    routes
        .filter(|r| r.open && r.auto_deploy)
        .filter_map(|r| {
            let shortage = needs
                .get(&r.item)
                .filter(|n| n.missing.is_some_and(|m| m > 0));
            let priority = shortage.map_or(usize::MAX, |n| n.priority);
            let below_target = shortage
                .and_then(|n| n.stock)
                .zip(targets.get(&r.item))
                .is_some_and(|(stock, target)| stock < *target);
            let (tier, reason) = match (period, r.kind) {
                (Period::Event, Kind::Event) if below_target => (0, "new_material"),
                (Period::Event, Kind::Event) if shortage.is_some() => (1, "event_material"),
                (Period::Event, Kind::Event) if r.orundum => (2, "event_orundum"),
                (Period::Off, Kind::Chip) if shortage.is_some() => (0, "promotion_chip"),
                (Period::Off, Kind::Regular) if shortage.is_some() => (1, "material"),
                (Period::Off, Kind::Regular) if r.stage == "1-7" => (2, "fallback"),
                _ => return None,
            };
            Some(((tier, priority), r, reason))
        })
        .min_by_key(|v| v.0)
        .map_or_else(
            || hold("no_route"),
            |(_, r, reason)| Decision {
                stage: Some(r.stage.clone()),
                item: Some(r.item.clone()),
                reason,
            },
        )
}

pub fn plan(bytes: &[u8], period: Option<Period>) -> Result<Plan> {
    if bytes.len() > matching::MAX_BYTES {
        return Err("输入超过 2 MiB".into());
    }
    let mut planner = Planner::new(serde_json::from_slice(bytes)?)?;
    if let Some(period) = period {
        planner.period = period;
    }
    let f = planner.forecast(|_, _| true)?;
    Ok(Plan {
        period: planner.period,
        baseline_level: BASELINE,
        goals: planner.goals,
        needs: f.needs,
        chip_queue: f.chip_queue,
        review: f.review,
        decision: f.decision,
    })
}

// Roster and training targets remain fixed throughout a timeline. Only
// the inventory, stage availability and period change between logins.
#[derive(Clone)]
pub(crate) struct Planner {
    pub period: Period,
    pub inventory: Bill,
    routes: Vec<Route>,
    recipes: BTreeMap<String, Bill>,
    stock_targets: Bill,
    goals: Vec<Goal>,
    review: Vec<String>,
}

pub(crate) struct Forecast {
    pub decision: Decision,
    pub needs: BTreeMap<String, Need>,
    pub chip_queue: Vec<String>,
    pub review: Vec<String>,
}

impl Planner {
    pub fn new(input: Snapshot) -> Result<Self> {
        input.validate()?;
        let (report, roster) = matching::evaluate(input.roster, &[])?;
        if input.costs.keys().any(|name| !roster.contains_key(name)) {
            return Err("成本表含有 Box 中不存在的干员".into());
        }
        let mut review = Vec::new();
        let goals = goals(&report, &roster, &input.costs, &mut review);
        Ok(Self {
            period: input.period,
            inventory: input.inventory,
            routes: input.routes,
            recipes: input.recipes,
            stock_targets: input.stock_targets,
            goals,
            review,
        })
    }

    pub fn set_open(&mut self, stage: &str, open: bool) -> Result<()> {
        let route = self
            .routes
            .iter_mut()
            .find(|r| r.stage == stage)
            .ok_or_else(|| format!("快照中不存在关卡 {stage}"))?;
        route.open = open;
        Ok(())
    }

    pub fn stage_kind(&self, stage: &str) -> Option<Kind> {
        self.routes
            .iter()
            .find(|r| r.stage == stage)
            .map(|r| r.kind)
    }

    pub fn has_route(&self, item: &str) -> bool {
        self.routes.iter().any(|route| route.item == item)
    }

    pub(crate) fn can_receive_grant(&self, item: &str) -> bool {
        self.inventory.contains_key(item) && !self.recipes.contains_key(item)
    }

    pub fn forecast(&self, scheduled: impl Fn(Kind, &str) -> bool) -> Result<Forecast> {
        let mut review = self.review.clone();
        let mut ledger = Ledger {
            inventory: &self.inventory,
            recipes: &self.recipes,
            needs: BTreeMap::new(),
        };
        for (i, g) in self.goals.iter().enumerate() {
            for (item, &qty) in &g.materials {
                ledger.reserve(item, qty, i, &g.name)?;
            }
        }
        for (item, &target) in &self.stock_targets {
            let required = ledger.needs.get(item).map_or(0, |n| n.required);
            if u64::from(target) > required {
                ledger.reserve(
                    item,
                    u64::from(target) - required,
                    self.goals.len(),
                    "储备目标",
                )?;
            }
        }
        let needs = ledger.needs;
        for (item, n) in &needs {
            if n.stock.is_none() {
                review.push(format!("缺少 {item} 库存"));
            }
        }
        let mut chip_queue: Vec<_> = self
            .routes
            .iter()
            .filter(|r| {
                r.kind == Kind::Chip
                    && needs
                        .get(&r.item)
                        .is_some_and(|n| n.missing.is_some_and(|v| v > 0))
            })
            .map(|r| r.item.clone())
            .collect();
        // Keep input route order on ties, just like the decision below.
        chip_queue.sort_by_key(|item| needs[item].priority);
        let mut seen = BTreeSet::new();
        chip_queue.retain(|item| seen.insert(item.clone()));
        let decision = choose(
            self.period,
            self.routes.iter().filter(|r| scheduled(r.kind, &r.stage)),
            &needs,
            &self.stock_targets,
            &review,
        );
        Ok(Forecast {
            needs,
            chip_queue,
            review,
            decision,
        })
    }
}
