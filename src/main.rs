mod box_report;
mod daily;
mod evaluate;
mod farm_report;
mod next_wake;
mod replay;
mod serve_cmd;
mod tui;

use maa_harness::{
    Result,
    agent::{Offline, Policy, Session},
    copilot::{self, Evidence},
    llm::ChatClient,
    store::Store,
    switch::Check,
    tools::Scenario,
    worker,
};
use serde_json::json;
use std::{path::PathBuf, process::ExitCode};

const HELP: &str = "MAA Harness · 离线演练
  maa-harness tui
  maa-harness serve [--listen ADDR] [--data-dir DIR] [--mcp-url URL] [--mcp-token TOKEN] [--device ID] [--allow-cidr CIDR]... [--token TOKEN]
  maa-harness daily [--url URL] [--device ID] [--token TOKEN] [--no-start] [--max-stall N] [--poll-secs N] [--json]
  maa-harness next-wake [FILE] [--json]
  maa-harness evaluate [FILE] [--days 1..30] [--json]
  maa-harness simulate [FILE] [--days N] [--plan] [--json]
  maa-harness plan-farm [FILE] [--period event|off] [--json]
  maa-harness match-copilots [FILE] [--exclude ID]... [--json]
  maa-harness verify-copilot <FILE>
  maa-harness worker-check <normal|missing-stars|missing-library|load-error|timeout|crash|wrong-id|malformed>
  maa-harness run --dry-run [--scenario retry|no-sanity|defeat] [--switch-check normal|rollback]
                            [--data-dir DIR] [--json] [--llm]
  maa-harness --help | --version

模拟两关活动，进度保存在数据目录下。不会连接游戏或修改 MAA 配置。
仅 --llm 会向 MAA_LLM_BASE_URL 发送演练上下文，可能产生模型费用。";

fn main() -> ExitCode {
    dispatch().unwrap_or_else(|error| {
        eprintln!("maa-harness: {error}");
        ExitCode::FAILURE
    })
}

fn dispatch() -> Result<ExitCode> {
    let mut args = std::env::args().skip(1).peekable();
    let single = args.len() == 1;
    match args.peek().map(String::as_str) {
        Some("serve") => return serve_cmd::run(args.skip(1)),
        Some("daily") => return daily::run(args.skip(1)),
        Some("evaluate") => return evaluate::run(args.skip(1)),
        Some("next-wake") => return next_wake::run(args.skip(1)),
        Some("simulate") => return replay::run(args.skip(1)),
        Some("plan-farm") => return farm_report::run(args.skip(1)),
        Some("match-copilots") => return box_report::run(args.skip(1)),
        Some("__mock-worker") if single => {
            worker::mock_child()?;
            return Ok(ExitCode::SUCCESS);
        }
        Some("worker-check") => {
            args.next();
            let Some(case) = args
                .next()
                .and_then(|s| serde_json::from_value(json!(s)).ok())
                .filter(|_| args.next().is_none())
            else {
                eprintln!("{HELP}");
                return Ok(ExitCode::from(2));
            };
            let report = worker::check(case)?;
            println!("{}", json!(report));
            return Ok(if report.verification.evidence == Evidence::Candidate {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(3)
            });
        }
        Some("verify-copilot") => {
            args.next();
            if args.len() != 1 {
                eprintln!("Usage: maa-harness verify-copilot <FILE>");
                return Ok(ExitCode::from(2));
            }
            let path = PathBuf::from(args.next().unwrap());
            let report = copilot::verify(&path)?;
            println!("{}", json!(report));
            return Ok(if report.evidence == Evidence::Candidate {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(3)
            });
        }
        Some("tui") if single => {
            tui::show()?;
            return Ok(ExitCode::SUCCESS);
        }
        None | Some("-h" | "--help") => {
            println!("{HELP}");
            return Ok(ExitCode::SUCCESS);
        }
        Some("-V" | "--version") => {
            println!("maa-harness {}", env!("CARGO_PKG_VERSION"));
            return Ok(ExitCode::SUCCESS);
        }
        Some("run") => {
            args.next();
        }
        _ => {}
    }
    let mut dry_run = false;
    let mut llm = false;
    let mut as_json = false;
    let mut dir = PathBuf::from(".");
    let mut scenario = Scenario::Retry;
    let mut switch_check = None;
    let err = || {
        eprintln!("{HELP}");
        Ok(ExitCode::from(2))
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dry-run" => dry_run = true,
            "--llm" => llm = true,
            "--json" => as_json = true,
            "--switch-check" => {
                switch_check = Some(match args.next().as_deref() {
                    Some("normal") => Check::Normal,
                    Some("rollback") => Check::Rollback,
                    _ => return err(),
                })
            }
            "--scenario" => {
                scenario = match args.next().as_deref() {
                    Some("retry") => Scenario::Retry,
                    Some("no-sanity") => Scenario::NoSanity,
                    Some("defeat") => Scenario::Defeat,
                    _ => return err(),
                }
            }
            "--data-dir" => match args.next() {
                Some(value) => dir = PathBuf::from(value),
                None => return err(),
            },
            _ => return err(),
        }
    }
    if !dry_run {
        return err();
    }
    run(dir, scenario, as_json, llm, switch_check)
}

fn run(
    dir: PathBuf,
    scenario: Scenario,
    as_json: bool,
    llm: bool,
    switch_check: Option<Check>,
) -> Result<ExitCode> {
    let mut policy: Box<dyn Policy> = if llm {
        Box::new(ChatClient::from_env()?)
    } else {
        Box::new(Offline)
    };
    let (mut store, state) = Store::open(&dir)?;
    let mut session = Session::default();
    session.game.state = state;
    session.game.scenario = scenario;
    session.game.switch_check = switch_check;
    while session.outcome().is_none() {
        session.advance(policy.as_mut())?;
        let event = session.events.last().unwrap();
        store.record(&session.game.state, event)?;
        if !as_json {
            println!(
                "{:02}  {}  {}  →  {}",
                event.step, event.tool_name, event.arguments, event.result_summary
            );
        }
    }
    let outcome = session.outcome().unwrap();
    if as_json {
        let mut summary = json!({"mode":"dry-run","run_id":store.run_id,"outcome":outcome,
            "trace":store.trace_path,"state":session.game.state,"steps":session.events.len()});
        if switch_check.is_some() {
            summary["switch_check"] = json!(
                session
                    .events
                    .last()
                    .and_then(|event| event.result_summary.get("switch_check"))
            );
        }
        println!("{summary}");
    } else {
        println!(
            "演练结束 · {outcome} · {} 步 · {}",
            session.events.len(),
            store.trace_path.display()
        );
    }
    Ok(if outcome == "completed" {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(3)
    })
}
