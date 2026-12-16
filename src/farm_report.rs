use maa_harness::{
    Result,
    matching::MAX_BYTES,
    reserves::{self, Period, Plan},
};
use std::{fs::File, io::Read, process::ExitCode};

pub fn run(mut args: impl Iterator<Item = String>) -> Result<ExitCode> {
    let mut period = None;
    let mut json = false;
    let mut file = None;
    let usage = || {
        eprintln!("Usage: maa-harness plan-farm [FILE] [--period event|off] [--json]");
        Ok(ExitCode::from(2))
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--period" if period.is_none() => {
                period = Some(match args.next().as_deref() {
                    Some("event") => Period::Event,
                    Some("off") => Period::Off,
                    _ => return usage(),
                })
            }
            _ if file.is_none() && !arg.starts_with('-') => file = Some(arg),
            _ => return usage(),
        }
    }
    let mut buf = Vec::new();
    let data = if let Some(path) = file {
        File::open(path)?
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut buf)?;
        &buf[..]
    } else {
        reserves::DEMO
    };
    let plan = reserves::plan(data, period)?;
    if json {
        println!("{}", serde_json::to_string(&plan)?)
    } else {
        print_report(&plan)
    }
    Ok(ExitCode::SUCCESS)
}

pub fn period(p: Period) -> &'static str {
    match p {
        Period::Event => "活动期",
        Period::Off => "无活动期",
    }
}

pub fn reason(plan: &Plan) -> &'static str {
    explain(plan.decision.reason)
}

pub fn explain(reason: &str) -> &'static str {
    match reason {
        "new_material" => "优先补指定库存目标",
        "event_material" => "利用活动关积累养成材料",
        "event_orundum" => "活动养成需求暂无可刷项，转刷搓玉材料",
        "promotion_chip" => "优先补晋升芯片",
        "material" => "补充普通养成素材",
        "fallback" => "暂无更优先的可刷目标，暂回 1-7 搓玉",
        "needs_review" => "资料不足，先核实清单",
        _ => "暂无开放且可代理的目标关卡",
    }
}

pub fn quantity<T: ToString>(v: Option<T>) -> String {
    v.map_or_else(|| "?".to_string(), |n| n.to_string())
}

fn print_report(plan: &Plan) {
    println!(
        "{} · 六星精二 {} 级备料 · 只读建议",
        period(plan.period),
        plan.baseline_level
    );
    println!(
        "建议 {} · {}",
        plan.decision.stage.as_deref().unwrap_or("暂不切换"),
        reason(plan)
    );
    if let Some(item) = &plan.decision.item {
        if let Some(n) = plan.needs.get(item)
            && let Some(who) = &n.first_for
        {
            println!("{item} 还缺 {} · 首个缺口来自 {who}", quantity(n.missing));
        } else {
            println!("目标材料  {item}");
        }
    }
    for issue in &plan.review {
        println!("待核实  {issue}");
    }
    println!("\n备料顺序");
    for g in &plan.goals {
        let tier = if g.baseline {
            format!("精二 {} 级", plan.baseline_level)
        } else {
            "作业专项".to_owned()
        };
        let demand = if g.copilots.is_empty() {
            "长期储备".to_owned()
        } else {
            format!(
                "出现 {} 次 · 相关作业 {}",
                g.appearances,
                g.copilots.join("、")
            )
        };
        println!(
            "  {}  E{} Lv{} → {tier} · {demand}",
            g.name,
            quantity(g.elite),
            quantity(g.level)
        );
        if g.materials.is_empty() {
            println!("    未列入材料预算");
        } else {
            println!(
                "    {}",
                g.materials
                    .iter()
                    .map(|(n, v)| format!("{n} × {v}"))
                    .collect::<Vec<_>>()
                    .join("  ")
            );
        }
    }
    println!("\n总需求与库存");
    for (item, n) in &plan.needs {
        let category = if n.craft { "待合成" } else { "待补" };
        println!(
            "  {item}  需要 {}  库存 {}  {category} {}",
            n.required,
            quantity(n.stock),
            quantity(n.missing)
        );
    }
    if !plan.chip_queue.is_empty() {
        println!("\n无活动期芯片清单  {}", plan.chip_queue.join(" → "));
    }
}
