use maa_harness::{
    Result,
    matching::{self, Gap, Report, Status},
};
use std::{fs::File, io::Read, process::ExitCode};

pub const USAGE: &str = "maa-harness match-copilots [FILE] [--exclude ID]... [--json]";

pub fn run(mut args: impl Iterator<Item = String>) -> Result<ExitCode> {
    let mut path = None;
    let mut excluded = Vec::new();
    let mut json = false;
    let usage = || {
        eprintln!("Usage: {USAGE}");
        Ok(ExitCode::from(2))
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--exclude" => match args.next() {
                Some(s) if !s.starts_with('-') && !s.trim().is_empty() => excluded.push(s),
                _ => return usage(),
            },
            _ if path.is_none() && !arg.starts_with('-') => path = Some(arg),
            _ => return usage(),
        }
    }
    let mut buffer = Vec::new();
    let data = if let Some(path) = path {
        File::open(path)?
            .take(matching::MAX_BYTES as u64 + 1)
            .read_to_end(&mut buffer)?;
        &buffer[..]
    } else {
        matching::DEMO
    };
    let report = matching::analyze(data, &excluded)?;
    if json {
        println!("{}", serde_json::to_string(&report)?)
    } else {
        print_report(&report)
    }
    Ok(ExitCode::SUCCESS)
}

pub fn describe(gaps: &[Gap]) -> String {
    gaps.iter()
        .map(|g| {
            if g.field == "owned" {
                return if g.actual.is_some() {
                    "未持有".to_owned()
                } else {
                    "持有情况未知".to_owned()
                };
            }
            let field = match g.field.as_str() {
                "elite" | "level" => "练度".into(),
                key => key
                    .replace("mastery.", "专精 ")
                    .replace("modules.", "模组 "),
            };
            format!(
                "{field} {} → {}",
                g.actual.as_deref().unwrap_or("?"),
                g.required
            )
        })
        .collect::<Vec<_>>()
        .join("，")
}

pub fn status(status: Status) -> &'static str {
    match status {
        Status::Ready => "可用",
        Status::Unknown => "待核实",
        Status::Blocked => "无法配齐",
    }
}

fn print_report(report: &Report) {
    println!(
        "离线匹配 · {} 关 · {} 份作业",
        report.shortlist.len(),
        report.plans.len()
    );
    let mut stage = "";
    for plan in &report.plans {
        if stage != plan.stage {
            stage = &plan.stage;
            let ids = &report.shortlist[stage];
            let text = if ids.is_empty() {
                "暂无可用作业".into()
            } else {
                ids.join(" → ")
            };
            println!("\n{stage}  首选顺序  {text}");
        }
        let label = status(plan.status);
        println!(
            "  {}  {:>3} 分  {label}  {}",
            plan.id,
            plan.rating,
            plan.team.join(" + ")
        );
        if plan.status == Status::Ready {
            continue;
        }
        for (i, slot) in plan.slots.iter().enumerate() {
            for choice in slot {
                if choice.gaps.is_empty() {
                    if plan.slot_conflict {
                        println!("    位置 {} · {}  符合要求", i + 1, choice.name);
                    }
                    continue;
                }
                if plan.status == Status::Unknown && choice.name != plan.team[i] {
                    continue;
                }
                println!(
                    "    位置 {} · {}  {}",
                    i + 1,
                    choice.name,
                    describe(&choice.gaps)
                );
            }
        }
        if plan.slot_conflict {
            println!("    位置冲突 · 同一干员不能重复上阵");
        }
    }
    println!("\n单人养成建议");
    if report.training.is_empty() {
        println!("  暂无可确认的单人解锁方案");
    }
    for row in &report.training {
        println!(
            "  {} · 出现 {} 次 · 可新增 {} 份作业，覆盖 {} 关",
            row.name,
            row.appearances,
            row.unlocks.len(),
            row.stages.len()
        );
        for item in &row.unlocks {
            println!("    {} / {}  {}", item.stage, item.id, describe(&item.gaps));
        }
    }
}
