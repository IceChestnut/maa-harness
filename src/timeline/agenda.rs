//! A day plan groups advice, but only a resource observation changes progress.
use super::wake::Recommendation;
use crate::reserves::{Decision, Forecast, Planner};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Default, Serialize)]
pub struct Agenda {
    pub login_count: usize,
    pub days: BTreeMap<String, Vec<Visit>>,
    pub tasks: BTreeMap<String, Task>,
    pub review: Vec<String>,
}

#[derive(Serialize)]
pub struct Visit {
    pub at: String,
    pub decision: Decision,
    pub task: Option<String>,
    pub remaining: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_wake: Option<Recommendation>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Farm,
    Craft,
    Manual,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    Satisfied,
    Released,
    NeedsReview,
}

#[derive(Serialize)]
pub struct Task {
    pub kind: Kind,
    pub status: Status,
    pub first_for: Option<String>,
    pub planned_visits: usize,
    pub remaining: Option<u64>,
    pub updates: Vec<Update>,
}

#[derive(Serialize)]
pub struct Update {
    pub at: String,
    pub required: u64,
    pub remaining: Option<u64>,
}

impl Task {
    fn record(&mut self, at: &str, required: u64, remaining: Option<u64>) {
        if self
            .updates
            .last()
            .is_some_and(|last| last.required == required && last.remaining == remaining)
        {
            return;
        }
        self.status = match remaining {
            None => Status::NeedsReview,
            Some(0) if required == 0 => Status::Released,
            Some(0) => Status::Satisfied,
            Some(_) => Status::Pending,
        };
        self.remaining = remaining;
        self.updates.push(Update {
            at: at.into(),
            required,
            remaining,
        });
    }
}

impl Agenda {
    pub(super) fn observe(&mut self, at: &str, planner: &Planner, forecast: &Forecast) {
        self.review.clone_from(&forecast.review);
        for (item, need) in &forecast.needs {
            if need.missing == Some(0) && !self.tasks.contains_key(item) {
                continue;
            }
            let task = self.tasks.entry(item.clone()).or_insert_with(|| Task {
                kind: if need.craft {
                    Kind::Craft
                } else if planner.has_route(item) {
                    Kind::Farm
                } else {
                    Kind::Manual
                },
                status: Status::Pending,
                first_for: None,
                planned_visits: 0,
                remaining: None,
                updates: vec![],
            });
            if need.first_for.is_some() {
                task.first_for.clone_from(&need.first_for);
            }
            task.record(at, need.required, need.missing);
        }
        // A finished product may remove a former ingredient from the entire bill.
        // Incomplete observations must not be promoted to proof of completion.
        for (item, task) in &mut self.tasks {
            if !forecast.needs.contains_key(item) {
                task.record(at, 0, self.review.is_empty().then_some(0));
            }
        }
    }

    pub(super) fn schedule(
        &mut self,
        day: String,
        at: String,
        decision: Decision,
        next_wake: Option<Recommendation>,
    ) {
        let task = decision.item.as_ref().and_then(|item| {
            let t = self.tasks.get_mut(item)?;
            let missing = t.remaining.filter(|&n| n > 0)?;
            t.planned_visits += 1;
            Some((item.clone(), missing))
        });
        let (task, remaining) = task.unzip();
        self.days.entry(day).or_default().push(Visit {
            at,
            decision,
            task,
            remaining,
            next_wake,
        });
        self.login_count += 1;
    }
}
