use maa_harness::{
    Result,
    mcp_client::{DEFAULT_MCP_URL, DailyOptions, McpClient, run_guarded_daily},
};
use serde_json::json;
use std::{process::ExitCode, time::Duration};

const USAGE: &str = "Usage: maa-harness daily [--url URL] [--device ID] [--token TOKEN] [--no-start] [--max-stall N] [--poll-secs N] [--json]";

pub fn run(mut args: impl Iterator<Item = String>) -> Result<ExitCode> {
    let mut url = std::env::var("MAA_MCP_URL").unwrap_or_else(|_| DEFAULT_MCP_URL.into());
    let mut token = std::env::var("MAA_MCP_TOKEN").ok();
    let mut opts = DailyOptions::default();
    let mut as_json = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--url" => {
                let Some(v) = args.next() else {
                    eprintln!("{USAGE}");
                    return Ok(ExitCode::from(2));
                };
                url = v;
            }
            "--device" => {
                let Some(v) = args.next() else {
                    eprintln!("{USAGE}");
                    return Ok(ExitCode::from(2));
                };
                opts.device_id = v;
            }
            "--token" => {
                let Some(v) = args.next() else {
                    eprintln!("{USAGE}");
                    return Ok(ExitCode::from(2));
                };
                token = Some(v);
            }
            "--no-start" => opts.start_game = false,
            "--max-stall" => {
                let Some(v) = args.next().and_then(|s| s.parse::<usize>().ok()) else {
                    eprintln!("{USAGE}");
                    return Ok(ExitCode::from(2));
                };
                opts.max_stall_repeats = v;
            }
            "--poll-secs" => {
                let Some(v) = args.next().and_then(|s| s.parse::<u64>().ok()) else {
                    eprintln!("{USAGE}");
                    return Ok(ExitCode::from(2));
                };
                opts.poll_interval = Duration::from_secs(v);
            }
            "--json" => as_json = true,
            _ => {
                eprintln!("{USAGE}");
                return Ok(ExitCode::from(2));
            }
        }
    }

    let mut client = McpClient::new(url, token)?;
    let report = run_guarded_daily(&mut client, &opts)?;
    if as_json {
        println!("{}", json!(report));
    } else {
        println!(
            "日常任务结束 · {} · job={} · state={} · events={}",
            report.outcome, report.job_id, report.job_state, report.events_count
        );
        if let Some(stall) = &report.stall
            && let Some(task) = &stall.repeated_task
        {
            println!(
                "检测到静默循环并已自动取消：{task} 连续重复 {} 次无进展",
                stall.repeats_without_progress
            );
        }
    }
    Ok(if report.outcome == "completed" {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(3)
    })
}
