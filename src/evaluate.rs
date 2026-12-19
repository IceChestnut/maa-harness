use maa_harness::{
    Result,
    matching::MAX_BYTES,
    timeline::evaluation::{self, Metrics},
};
use std::{fs::File, io::Read, process::ExitCode};

pub fn run(mut args: impl Iterator<Item = String>) -> Result<ExitCode> {
    let mut days = None;
    let mut file = None;
    let mut json = false;
    let usage = || {
        eprintln!("Usage: maa-harness evaluate [FILE] [--days 1..30] [--json]");
        Ok(ExitCode::from(2))
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--days" if days.is_none() => {
                let Some(n @ 1..=30) = args.next().and_then(|s| s.parse::<u8>().ok()) else {
                    return usage();
                };
                days = Some(n);
            }
            "--json" => json = true,
            _ if !arg.starts_with('-') && file.is_none() => file = Some(arg),
            _ => return usage(),
        }
    }
    let mut buffer = Vec::new();
    let bytes = if let Some(path) = file {
        File::open(path)?
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut buffer)?;
        &buffer[..]
    } else {
        evaluation::DEMO
    };
    let results = evaluation::evaluate(bytes, days)?;
    if json {
        println!("{}", serde_json::to_string(&results)?);
    } else {
        println!("离线策略评测 · 合成成本和产出 · 差值为动态减固定");
        for c in results.scenarios {
            println!("\n{} · {} 天", c.name, c.days);
            println!("策略   上线    作战    消耗理智    满理智(分)    基建超期(分)    达标");
            row("固定", &c.fixed.metrics);
            row("动态", &c.dynamic.metrics);
            let d = c.delta;
            let late = d
                .base_overdue_minutes
                .map_or_else(|| "—".to_string(), |v| format!("{v:+}"));
            println!(
                "差值 {:>+6}  {:>+6}  {:>+10}  {:>+12}  {late:>14}    {:+}",
                d.logins, d.runs, d.spent, d.capped_minutes, d.completed
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn row(label: &str, m: &Metrics) {
    let late = m
        .base_overdue_minutes
        .map_or_else(|| "—".to_string(), |n| n.to_string());
    let goals = m.completion_percent.map_or_else(
        || "无目标".to_string(),
        |p| format!("{}/{} ({p:.1}%)", m.completed, m.targets),
    );
    println!(
        "{label} {:>6}  {:>6}  {:>10}  {:>12}  {late:>14}    {goals}",
        m.logins, m.runs, m.spent, m.capped_minutes
    );
}
