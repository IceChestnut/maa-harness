use crate::farm_report::{explain, period};
use maa_harness::{Result, matching::MAX_BYTES, timeline};
use std::{fs::File, io::Read, process::ExitCode};

pub fn calendar_lines(day: &timeline::Day) -> Vec<String> {
    let weekday =
        ["周一", "周二", "周三", "周四", "周五", "周六", "周日"][usize::from(day.weekday) - 1];
    let marker = if day.reset { " · 每日刷新" } else { "" };
    let mut lines = vec![format!("游戏日  {} {weekday}{marker}", day.game_date)];
    if !day.ended.is_empty() {
        lines.push(format!("活动结束  {}", day.ended.join("、")));
    }
    if !day.started.is_empty() {
        lines.push(format!("活动开始  {}", day.started.join("、")));
    }
    if let Some(active) = &day.active_events
        && !active.is_empty()
    {
        lines.push(format!("进行中  {}", active.join("、")));
    }
    if let Some(stages) = &day.scheduled_chips {
        let list = if stages.is_empty() {
            "无".to_owned()
        } else {
            stages.iter().cloned().collect::<Vec<_>>().join("、")
        };
        lines.push(format!("芯片排班  {list}"));
    }
    lines
}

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
    let mut plan = false;
    let usage = || {
        eprintln!("Usage: maa-harness simulate [FILE] [--days 1..30] [--plan] [--json]");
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
            "--plan" => plan = true,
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
    if plan {
        let agenda = timeline::plan_days(bytes, days)?;
        if json {
            println!("{}", serde_json::to_string(&agenda)?);
        } else {
            print_agenda(&agenda);
        }
        return Ok(ExitCode::SUCCESS);
    }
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
            if let Some(day) = &tick.calendar {
                for line in calendar_lines(day) {
                    println!("  {line}");
                }
            }
            if let Some(change) = tick.change {
                if let Some(p) = change.period {
                    println!("  时段更新  {}", period(p));
                }
                if let Some(n) = change.spent {
                    println!("  理智消耗  {n}");
                }
                if let Some(due) = change.base_due {
                    println!("  基建最晚收取  {due}");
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
            if let Some(next) = &tick.next_wake {
                println!("  {}", crate::next_wake::summary(next));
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

fn print_agenda(agenda: &timeline::Agenda) {
    println!(
        "离线任务计划 · {} 个游戏日 · {} 次上线",
        agenda.days.len(),
        agenda.login_count
    );
    for (day, visits) in &agenda.days {
        println!("\n游戏日 {day}");
        for visit in visits {
            let d = &visit.decision;
            let gap = visit
                .remaining
                .map_or(String::new(), |n| format!("  当时缺 {n}"));
            println!(
                "  {}  {}  {}{gap}  {}",
                visit.at,
                d.stage.as_deref().unwrap_or("暂缓"),
                d.item.as_deref().unwrap_or(""),
                explain(d.reason)
            );
            if let Some(next) = &visit.next_wake {
                println!("    {}", crate::next_wake::summary(next));
            }
        }
    }
    println!("\n期末任务 · 只按库存变化计进度");
    for (item, task) in &agenda.tasks {
        let (kind, status) = task_labels(task);
        println!(
            "  {item} · {kind} · {status} · 还缺 {} · 建议 {} 次",
            crate::farm_report::quantity(task.remaining),
            task.planned_visits
        );
    }
    for hint in &agenda.review {
        println!("  待核实  {hint}");
    }
}

pub fn task_labels(task: &timeline::agenda::Task) -> (&'static str, &'static str) {
    use timeline::agenda::{Kind, Status};
    let kind = match task.kind {
        Kind::Craft => "合成",
        Kind::Farm => "刷取",
        Kind::Manual => "人工",
    };
    let status = match task.status {
        Status::Pending => "待补",
        Status::Satisfied => "已补齐",
        Status::Released => "需求解除",
        Status::NeedsReview => "待核实",
    };
    (kind, status)
}
