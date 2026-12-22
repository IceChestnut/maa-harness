//! `maa-mcp` binary: run the MCP Streamable HTTP daemon on loopback.
//!
//! Until the MaaCore native backend exists, the daemon drives `FakeBackend`.
//! All state and lifecycle rules go through `maa_mcp::tool::Engine`.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use maa_mcp::installer::{DEFAULT_CHANNEL, DEFAULT_MANIFEST_BASE, manifest_url, parse_manifest};
use maa_mcp::tool::{
    Engine, EngineConfig, FakeBackend, MaaCoreBackend, MaaCoreConfig, MaaCoreDeviceConfig,
};
use maa_mcp::{
    AccessToken, DEFAULT_BIND, HttpClient, InstallPaths, PlayCoverLaunchConfig, Server,
    ServerConfig, UreqClient, install_manifest, serve, verify_installed,
};

struct Options {
    listen: String,
    devices: Vec<String>,
    tokens: Vec<AccessToken>,
    admin_token: Option<String>,
    admin_write_token: Option<String>,
    allowed_cidrs: Vec<(std::net::Ipv4Addr, u8)>,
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
                    \x20             [--admin-token TOKEN] [--admin-write-token TOKEN] [--allow-cidr CIDR]...\n\
                    \x20             [--playcover DEVICE=BUNDLE_ID@ADDRESS]... [--delay-ms N]\n\
                    \x20             [--maa-core-library PATH] [--maa-core-resource PATH] [--maa-core-user-dir PATH]\n\
                    \x20             maa-mcp install|update|verify|status [--root PATH] [--channel CHANNEL] ...\n\
     Defaults: --listen 127.0.0.1:8765 --device emu-1. Uses FakeBackend unless the two --maa-core-* paths are given."
}

fn parse_args() -> Result<Options, String> {
    let mut options = Options {
        listen: DEFAULT_BIND.into(),
        devices: Vec::new(),
        tokens: Vec::new(),
        admin_token: None,
        admin_write_token: None,
        allowed_cidrs: Vec::new(),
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
            "--admin-token" => options.admin_token = Some(value("--admin-token")?),
            "--admin-write-token" => {
                options.admin_write_token = Some(value("--admin-write-token")?)
            }
            "--allow-cidr" => {
                let raw = value("--allow-cidr")?;
                options
                    .allowed_cidrs
                    .push(maa_mcp::server::parse_ipv4_cidr(&raw)?);
            }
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
            "--allow-copilot" => {}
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

fn default_install_root() -> PathBuf {
    if let Some(root) = std::env::var_os("MAA_MCP_HOME") {
        return PathBuf::from(root);
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(".maa-mcp")
}

fn run_install_command(command: &str, args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut root = default_install_root();
    let mut channel = DEFAULT_CHANNEL.to_owned();
    let mut version: Option<String> = None;
    let mut manifest_base = DEFAULT_MANIFEST_BASE.to_owned();
    let mut deep = false;
    let mut include_resource = true;
    let mut check_only = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let mut value = |name: &str| -> Result<String, String> {
            iter.next()
                .cloned()
                .ok_or_else(|| format!("missing value for {name}"))
        };
        match arg.as_str() {
            "--root" => root = PathBuf::from(value("--root").map_err(|e| e.to_string())?),
            "--channel" => channel = value("--channel").map_err(|e| e.to_string())?,
            "--version" => version = Some(value("--version").map_err(|e| e.to_string())?),
            "--manifest-base" => {
                manifest_base = value("--manifest-base").map_err(|e| e.to_string())?
            }
            "--deep" => deep = true,
            "--no-resource" => include_resource = false,
            "--check" => check_only = true,
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    let paths = InstallPaths::new(root);
    match command {
        "install" => {
            let client = UreqClient::new();
            let bytes = client.get(&manifest_url(&manifest_base, &channel))?;
            let manifest = parse_manifest(&bytes)?;
            if let Some(wanted) = &version
                && wanted.trim_start_matches('v') != manifest.version.trim_start_matches('v')
            {
                return Err(format!(
                    "version {wanted} is not the current {channel} manifest ({})",
                    manifest.version
                )
                .into());
            }
            let record = install_manifest(&paths, &client, &manifest, &channel, include_resource)?;
            println!("{}", serde_json::to_string_pretty(&record)?);
        }
        "update" => {
            let client = UreqClient::new();
            let bytes = client.get(&manifest_url(&manifest_base, &channel))?;
            let manifest = parse_manifest(&bytes)?;
            let current = paths.read_record().ok();
            if current.as_ref().is_some_and(|record| {
                record.version.trim_start_matches('v') == manifest.version.trim_start_matches('v')
            }) {
                println!("already up to date: {}", manifest.version);
            } else if check_only {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "current": current.as_ref().map(|record| record.version.clone()),
                        "available": manifest.version,
                    }))?
                );
            } else {
                let record =
                    install_manifest(&paths, &client, &manifest, &channel, include_resource)?;
                println!("{}", serde_json::to_string_pretty(&record)?);
            }
        }
        "verify" => {
            let report = verify_installed(&paths, deep)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            if !report.ok {
                std::process::exit(1);
            }
        }
        "status" => match paths.read_record() {
            Ok(record) => println!("{}", serde_json::to_string_pretty(&record)?),
            Err(_) => println!(
                "{}",
                serde_json::json!({"installed": false, "root": paths.root})
            ),
        },
        other => return Err(format!("unknown install command: {other}").into()),
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let all_args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(command) = all_args.first()
        && matches!(command.as_str(), "install" | "update" | "verify" | "status")
    {
        return run_install_command(command, &all_args[1..]);
    }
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

    let mut pending_core: Option<MaaCoreConfig> = None;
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
            core.resource_version = maa_mcp::installer::read_resource_version(resource);
            pending_core = Some(core);
            // Answer initialize while the native library and resources load.
            let devices: Vec<&str> = options.devices.iter().map(String::as_str).collect();
            Engine::new(Arc::new(FakeBackend::new(&devices)))?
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
        admin_token: options.admin_token,
        admin_write_token: options.admin_write_token,
        allowed_cidrs: options.allowed_cidrs,
        allowed_origins: options.origins,
        audit_log: options.audit_log,
        maacore_log: options
            .core_user_dir
            .as_ref()
            .map(|dir| dir.join("debug").join("asst.log")),
        install_root: Some(default_install_root()),
        ..ServerConfig::default()
    };
    for (device, launch) in options.playcover {
        config.playcover_launchers.insert(device, launch);
    }
    let server = Server::new(engine, config);
    server.log(
        "info",
        format!("maa-mcp starting on http://{}/mcp", options.listen),
    );
    if pending_core.is_some() {
        server.set_loading_state("loading");
    }
    let listener = TcpListener::bind(&options.listen)?;
    if let Some(core) = pending_core {
        let loading_server = server.clone();
        std::thread::spawn(move || match MaaCoreBackend::load(core) {
            Ok(backend) => match Engine::with_config(
                Arc::new(backend),
                EngineConfig {
                    heartbeat_interval: Some(Duration::from_secs(10)),
                    heartbeat_failure_threshold: 3,
                    auto_restart_delay: Some(Duration::from_secs(2)),
                    ..EngineConfig::default()
                },
            ) {
                Ok(engine) => {
                    loading_server.set_engine(engine);
                    loading_server.set_loading_state("ready");
                    loading_server.auto_connect_reachable();
                }
                Err(error) => {
                    eprintln!("maa-mcp: failed to start MaaCore engine: {error}");
                    loading_server.log("error", format!("failed to start MaaCore engine: {error}"));
                    loading_server.set_loading_state(format!("failed: {error}"));
                }
            },
            Err(error) => {
                eprintln!("maa-mcp: failed to load MaaCore: {error}");
                loading_server.log("error", format!("failed to load MaaCore: {error}"));
                loading_server.set_loading_state(format!("failed: {error}"));
            }
        });
    }
    eprintln!("maa-mcp listening on http://{}/mcp", options.listen);
    if server.config().tokens.is_empty() {
        eprintln!("maa-mcp: warning: no bearer token configured; authentication is disabled");
    }
    serve(listener, server)?;
    Ok(())
}
