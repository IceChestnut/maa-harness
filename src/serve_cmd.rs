use maa_harness::{
    Result,
    server::{DEFAULT_BIND, HarnessServer, ServerConfig, parse_ipv4_cidr, serve},
};
use std::{net::TcpListener, path::PathBuf, process::ExitCode};

const USAGE: &str = "Usage: maa-harness serve [--listen ADDR] [--data-dir DIR] [--mcp-url URL] [--mcp-token TOKEN] [--device ID] [--allow-cidr CIDR]... [--token TOKEN]";

pub fn run(mut args: impl Iterator<Item = String>) -> Result<ExitCode> {
    let mut listen = DEFAULT_BIND.to_owned();
    let mut config = ServerConfig::default();
    if let Ok(url) = std::env::var("MAA_MCP_URL") {
        config.mcp_url = url;
    }
    if let Ok(tok) = std::env::var("MAA_MCP_TOKEN") {
        config.mcp_token = Some(tok);
    }

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--listen" => {
                let Some(v) = args.next() else {
                    eprintln!("{USAGE}");
                    return Ok(ExitCode::from(2));
                };
                listen = v;
            }
            "--data-dir" => {
                let Some(v) = args.next() else {
                    eprintln!("{USAGE}");
                    return Ok(ExitCode::from(2));
                };
                config.data_dir = PathBuf::from(v);
            }
            "--mcp-url" => {
                let Some(v) = args.next() else {
                    eprintln!("{USAGE}");
                    return Ok(ExitCode::from(2));
                };
                config.mcp_url = v;
            }
            "--mcp-token" => {
                let Some(v) = args.next() else {
                    eprintln!("{USAGE}");
                    return Ok(ExitCode::from(2));
                };
                config.mcp_token = Some(v);
            }
            "--device" => {
                let Some(v) = args.next() else {
                    eprintln!("{USAGE}");
                    return Ok(ExitCode::from(2));
                };
                config.device_id = v;
            }
            "--allow-cidr" => {
                let Some(v) = args.next() else {
                    eprintln!("{USAGE}");
                    return Ok(ExitCode::from(2));
                };
                config.allowed_cidrs.push(parse_ipv4_cidr(&v)?);
            }
            "--token" => {
                let Some(v) = args.next() else {
                    eprintln!("{USAGE}");
                    return Ok(ExitCode::from(2));
                };
                config.token = Some(v);
            }
            _ => {
                eprintln!("{USAGE}");
                return Ok(ExitCode::from(2));
            }
        }
    }

    let server = HarnessServer::open(config)?;
    let listener = TcpListener::bind(&listen)?;
    println!("maa-harness serve listening on http://{listen}/");
    serve(listener, server)?;
    Ok(ExitCode::SUCCESS)
}
