//! `maa-mcp` binary: run the MCP Streamable HTTP daemon on loopback.
//!
//! Until the MaaCore native backend exists, the daemon drives `FakeBackend`.
//! All state and lifecycle rules still go through `maa_tool::Engine`.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use maa_mcp::{AccessToken, DEFAULT_BIND, PlayCoverLaunchConfig, Server, ServerConfig, serve};
use maa_tool::{Engine, FakeBackend, MaaCoreBackend, MaaCoreConfig, MaaCoreDeviceConfig};

struct Options {
    listen: String,
    devices: Vec<String>,
    tokens: Vec<AccessToken>,
    origins: Vec<String>,
    audit_log: Option<PathBuf>,
    instance_lock: Option<PathBuf>,
    delay_ms: u64,
    playcover: Vec<(String, PlayCoverLaunchConfig)>,
    core_library: Option<PathBuf>,
    core_resource: Option<PathBuf>,
    core_user_dir: Option<PathBuf>,
}

fn usage() -> &'static str {
    "usage: maa-mcp [--listen ADDR] [--device ID]... [--token TOKEN]... [--readonly-token TOKEN]...\n\
                    \x20             [--origin ORIGIN]... [--audit-log PATH] [--instance-lock PATH]\n\
                    \x20             [--playcover DEVICE=BUNDLE_ID@ADDRESS]... [--delay-ms N]\n\
                    \x20             [--maa-core-library PATH] [--maa-core-resource PATH] [--maa-core-user-dir PATH]\n\
     Defaults: --listen 127.0.0.1:8765 --device emu-1. Uses FakeBackend unless the two --maa-core-* paths are given."
}

fn parse_args() -> Result<Options, String> {
    let mut options = Options {
        listen: DEFAULT_BIND.into(),
        devices: Vec::new(),
        tokens: Vec::new(),
        origins: Vec::new(),
        audit_log: None,
        instance_lock: None,
        delay_ms: 0,
        playcover: Vec::new(),
        core_library: None,
        core_resource: None,
        core_user_dir: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| -> Result<String, String> {
            args.next()
                .ok_or_else(|| format!("missing value for {name}"))
        };
        match arg.as_str() {
            "--listen" => options.listen = value("--listen")?,
            "--device" => options.devices.push(value("--device")?),
            "--token" => options
                .tokens
                .push(AccessToken::new(value("--token")?, false)),
            "--readonly-token" => options
                .tokens
                .push(AccessToken::new(value("--readonly-token")?, true)),
            "--origin" => options.origins.push(value("--origin")?),
            "--audit-log" => options.audit_log = Some(PathBuf::from(value("--audit-log")?)),
            "--instance-lock" => {
                options.instance_lock = Some(PathBuf::from(value("--instance-lock")?))
            }
            "--delay-ms" => {
                options.delay_ms = value("--delay-ms")?
                    .parse()
                    .map_err(|_| "--delay-ms must be a number".to_string())?
            }
            "--playcover" => {
                let raw = value("--playcover")?;
                let Some((device, rest)) = raw.split_once('=') else {
                    return Err("--playcover expects DEVICE=BUNDLE_ID@ADDRESS".into());
                };
                let Some((bundle_id, address)) = rest.split_once('@') else {
                    return Err("--playcover expects DEVICE=BUNDLE_ID@ADDRESS".into());
                };
                options.playcover.push((
                    device.to_string(),
                    PlayCoverLaunchConfig::new(bundle_id, address),
                ));
            }
            "--maa-core-library" => {
                options.core_library = Some(PathBuf::from(value("--maa-core-library")?))
            }
            "--maa-core-resource" => {
                options.core_resource = Some(PathBuf::from(value("--maa-core-resource")?))
            }
            "--maa-core-user-dir" => {
                options.core_user_dir = Some(PathBuf::from(value("--maa-core-user-dir")?))
            }
            "--help" | "-h" => return Err(usage().into()),
            other => return Err(format!("unknown argument {other}\n{}", usage())),
        }
    }
    if options.devices.is_empty() && options.playcover.is_empty() {
        options.devices.push("emu-1".into());
    }
    for (device, _) in &options.playcover {
        if !options.devices.contains(device) {
            options.devices.push(device.clone());
        }
    }
    Ok(options)
}

struct InstanceLock(PathBuf);

impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn acquire_instance_lock(path: &Path) -> std::io::Result<InstanceLock> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    Ok(InstanceLock(path.to_path_buf()))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args()
        .skip(1)
        .any(|arg| arg == "--help" || arg == "-h")
    {
        print!("{}", usage());
        return Ok(());
    }
    let options = match parse_args() {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    let _lock = match &options.instance_lock {
        Some(path) => match acquire_instance_lock(path) {
            Ok(lock) => Some(lock),
            Err(error) => {
                eprintln!(
                    "maa-mcp: instance lock {} unavailable: {error}",
                    path.display()
                );
                std::process::exit(1);
            }
        },
        None => None,
    };

    let engine =
        if let (Some(library), Some(resource)) = (&options.core_library, &options.core_resource) {
            let profiles = options
                .devices
                .iter()
                .map(
                    |id| match options.playcover.iter().find(|(device, _)| device == id) {
                        Some((_, launch)) => {
                            MaaCoreDeviceConfig::playcover(id.clone(), launch.address.clone())
                        }
                        None => MaaCoreDeviceConfig::new(id.clone(), "emulator-5554"),
                    },
                )
                .collect();
            let mut core = MaaCoreConfig::new(library.clone(), resource.clone(), profiles);
            core.user_dir = options.core_user_dir.clone();
            Engine::new(Arc::new(MaaCoreBackend::load(core)?))?
        } else if options.core_library.is_some() || options.core_resource.is_some() {
            return Err("--maa-core-library and --maa-core-resource must be given together".into());
        } else {
            let devices: Vec<&str> = options.devices.iter().map(String::as_str).collect();
            let backend =
                FakeBackend::new(&devices).with_delay(Duration::from_millis(options.delay_ms));
            Engine::new(Arc::new(backend))?
        };
    let mut config = ServerConfig {
        tokens: options.tokens,
        allowed_origins: options.origins,
        audit_log: options.audit_log,
        ..ServerConfig::default()
    };
    for (device, launch) in options.playcover {
        config.playcover_launchers.insert(device, launch);
    }
    let server = Server::new(engine, config);
    let listener = TcpListener::bind(&options.listen)?;
    eprintln!("maa-mcp listening on http://{}/mcp", options.listen);
    if server.config().tokens.is_empty() {
        eprintln!("maa-mcp: warning: no bearer token configured; authentication is disabled");
    }
    serve(listener, server)?;
    Ok(())
}
