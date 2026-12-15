mod tui;

use maa_harness::{
    Result,
    agent::{Offline, Session},
    store::Store,
    tools::Scenario,
};
use serde_json::json;
use std::{path::PathBuf, process::ExitCode};

const HELP: &str = "MAA Harness · 离线演练
  maa-harness tui
  maa-harness run --dry-run [--scenario retry|no-sanity|defeat] [--data-dir DIR] [--json]
  maa-harness --help | --version

模拟两关活动，进度保存在数据目录下。不会连接游戏或修改 MAA 配置。";

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1).peekable();
    let single = args.len() == 1;
    match args.peek().map(String::as_str) {
        Some("tui") if single => return match tui::show() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("maa-harness: {error}");
                ExitCode::FAILURE
            }
        },
        None | Some("-h" | "--help") => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Some("-V" | "--version") => {
            println!("maa-harness {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("run") => {
            args.next();
        }
        _ => {}
    }
    let mut dry_run = false;
    let mut as_json = false;
    let mut dir = PathBuf::from(".");
    let mut scenario = Scenario::Retry;
    let err = || {
        eprintln!("{HELP}");
        ExitCode::from(2)
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dry-run" => dry_run = true,
            "--json" => as_json = true,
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
    match run(dir, scenario, as_json) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("maa-harness: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(dir: PathBuf, scenario: Scenario, as_json: bool) -> Result<ExitCode> {
    let (mut store, state) = Store::open(&dir)?;
    let mut session = Session::default();
    session.game.state = state;
    session.game.scenario = scenario;
    let mut policy = Offline;
    while session.outcome().is_none() {
        session.advance(&mut policy)?;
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
        println!(
            "{}",
            json!({"mode":"dry-run","run_id":store.run_id,"outcome":outcome,
            "trace":store.trace_path,"state":session.game.state,"steps":session.events.len()})
        );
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
