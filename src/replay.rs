use crate::farm_report::{explain, period};
use maa_harness::{Result, matching::MAX_BYTES, timeline};
use std::{fs::File, io::Read, process::ExitCode};

pub fn sanity_line(s: &timeline::Sanity) -> String {
    let status = if s.minutes_until_full == 0 {
        "自然恢复暂停".to_string()
    } else {
        format!("预计 {} 分钟回满", s.minutes_until_full)
    };
    format!("理智 {}/{} · {status}", s.current, s.max)
}

pub fn run(mut args: impl Iterator<Item = String>) -> Result<ExitCode> {
    let mut days = None;
    let mut file = None;
    let mut json = false;
    let usage = || {
        eprintln!("Usage: maa-harness simulate [FILE] [--days 1..30] [--json]");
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
        timeline::DEMO
    };
    let report = timeline::simulate(bytes, days)?;
    if json {
        println!("{}", serde_json::to_string(&report)?);
    } else {
        println!(
            "离线回放 · {} 天 · {} 次上线 · 仅生成建议",
            report.days, report.login_count
        );
        println!("{} → {}（不含终点）", report.start, report.end);
        for tick in report.ticks {
            println!("\n{}  {}", tick.at, period(tick.period));
            if let Some(change) = tick.change {
                if let Some(p) = change.period {
                    println!("  时段更新  {}", period(p));
                }
                if let Some(n) = change.spent {
                    println!("  理智消耗  {n}");
                }
                for (item, n) in change.drops {
                    println!("  掉落入库  {item} +{n}");
                }
                for (item, n) in change.inventory {
                    println!("  库存更新  {item} × {n}");
                }
                for (stage, open) in change.open {
                    println!("  关卡更新  {stage} {}", if open { "开放" } else { "关闭" });
                }
            }
            if let Some(s) = &tick.sanity {
                println!("  {}", sanity_line(s));
            }
            if let Some(d) = tick.decision {
                println!(
                    "  上线建议  {}  {}  {}",
                    d.stage.as_deref().unwrap_or("暂不切换"),
                    d.item.as_deref().unwrap_or(""),
                    explain(d.reason)
                );
                if let Some(hint) = tick.review_hint {
                    println!("  待核实    {hint}");
                } else if let Some(n) = tick.pending_chip_types {
                    println!("  待补芯片  {n} 种");
                }
            }
        }
        if let Some(s) = report.sanity {
            println!(
                "\n期末理智 {}/{} · 恢复 {} · 消耗 {} · 暂停恢复 {} 分钟",
                s.current, s.max, s.recovered, s.spent, s.capped_minutes
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}
