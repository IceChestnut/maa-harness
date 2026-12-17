use maa_harness::{
    Result,
    matching::MAX_BYTES,
    timeline::wake::{self, Recommendation},
};
use std::{fs::File, io::Read, process::ExitCode};

fn source(s: &str) -> &'static str {
    match s {
        "sanity" => "理智回满",
        "base" => "基建收取",
        _ => "固定上线点",
    }
}

pub fn summary(r: &Recommendation) -> String {
    let reasons = r
        .reasons
        .iter()
        .map(|v| match v.source {
            "sanity" => "理智",
            "base" => "基建",
            _ => "固定",
        })
        .collect::<Vec<_>>()
        .join(" + ");
    let late = r.reasons.iter().map(|v| v.late_minutes).max().unwrap_or(0);
    let suffix = if late > 0 {
        format!(" · 预计超期 {late} 分")
    } else {
        String::new()
    };
    format!(
        "建议下次  {}  ·  {reasons}{suffix}",
        r.at[5..16].replace('T', " ")
    )
}

pub fn run(args: impl Iterator<Item = String>) -> Result<ExitCode> {
    let mut json = false;
    let mut path = None;
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            _ if !arg.starts_with('-') && path.is_none() => path = Some(arg),
            _ => {
                eprintln!("Usage: maa-harness next-wake [FILE] [--json]");
                return Ok(ExitCode::from(2));
            }
        }
    }
    let mut buffer = Vec::new();
    let bytes = if let Some(filename) = path {
        File::open(filename)?
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut buffer)?;
        &buffer[..]
    } else {
        wake::DEMO
    };
    let result = wake::recommend(bytes)?;
    if json {
        println!("{}", serde_json::to_string(&result)?);
    } else {
        println!(
            "下次上线建议  {} · 等待 {} 分钟",
            result.at, result.wait_minutes
        );
        for reason in result.reasons {
            println!("  {}  {}", source(reason.source), reason.due_at);
            if reason.late_minutes > 0 {
                println!("    预计超期 {} 分钟", reason.late_minutes);
            }
        }
        if result.interval_limited {
            println!("  已遵守最短上线间隔");
        }
        match result.window_adjustment {
            "earlier" => println!("  提前至允许时段的最后一分钟"),
            "later" => println!("  延后至下一个允许时段"),
            _ => {}
        }
        for ignored in result.ignored {
            let note = match ignored {
                "base_stale" => "基建观察已过期",
                "sanity_stale" => "理智观察已过期",
                "base_missing" => "缺少基建观察或时间戳",
                _ => "缺少理智观察或时间戳",
            };
            println!("  {note}，已纳入固定上线点");
        }
        println!("仅离线计算，未创建定时任务。");
    }
    Ok(ExitCode::SUCCESS)
}
