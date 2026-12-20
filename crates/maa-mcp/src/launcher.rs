//! Starting the game client before MaaCore connects to it.
//!
//! On macOS PlayCover, MaaCore's `PlayToolsController::start_game` is a no-op
//! (`StartGame is not supported on PlayTools`), so this is a `maa-mcp`
//! capability: open the PlayCover app from its server-side profile, then poll
//! the PlayTools TCP address until it accepts connections. This mirrors
//! maa-cli v0.7.8's `PlayCoverApp` (`run/external/playcover.rs`).

use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

/// Server-side PlayCover launch configuration for one device profile.
#[derive(Clone, Debug)]
pub struct PlayCoverLaunchConfig {
    /// App Store bundle id of the game, e.g. `com.hypergryph.arknights`.
    pub bundle_id: String,
    /// PlayTools TCP address, e.g. `127.0.0.1:1717`.
    pub address: String,
    /// Optional explicit `.app` path. When `None`, the PlayCover container
    /// path for `bundle_id` is used.
    pub app_path: Option<PathBuf>,
    /// How long to wait for the PlayTools address to accept after launching.
    pub launch_timeout: Duration,
    /// How often to probe the address while waiting.
    pub poll_interval: Duration,
    /// Timeout of one TCP connect attempt.
    pub probe_timeout: Duration,
}

impl PlayCoverLaunchConfig {
    pub fn new(bundle_id: impl Into<String>, address: impl Into<String>) -> Self {
        Self {
            bundle_id: bundle_id.into(),
            address: address.into(),
            app_path: None,
            launch_timeout: Duration::from_secs(30),
            poll_interval: Duration::from_millis(500),
            probe_timeout: Duration::from_millis(200),
        }
    }

    /// The PlayCover container app path used by maa-cli's PlayCoverApp.
    pub fn resolved_app_path(&self) -> PathBuf {
        if let Some(path) = &self.app_path {
            return path.clone();
        }
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        home.join("Library/Containers/io.playcover.PlayCover/Applications")
            .join(format!("{}.app", self.bundle_id))
    }
}

/// Seam for launching the game: production uses `PlayCoverLauncher`; tests
/// inject a fake.
pub trait GameLauncher: Send + Sync {
    fn launch(&self, config: &PlayCoverLaunchConfig) -> Result<(), String>;
}

/// The macOS PlayCover launcher: `open -a <app>` with `open -b <bundle_id>`
/// as fallback (same order as maa-cli's PlayCoverApp).
pub struct PlayCoverLauncher;

impl GameLauncher for PlayCoverLauncher {
    fn launch(&self, config: &PlayCoverLaunchConfig) -> Result<(), String> {
        let app = config.resolved_app_path();
        if Command::new("open")
            .arg("-a")
            .arg(&app)
            .output()
            .is_ok_and(|output| output.status.success())
        {
            return Ok(());
        }
        match Command::new("open")
            .arg("-b")
            .arg(&config.bundle_id)
            .output()
        {
            Ok(output) if output.status.success() => Ok(()),
            Ok(output) => Err(format!(
                "open -b {} failed: {}",
                config.bundle_id,
                String::from_utf8_lossy(&output.stderr).trim()
            )),
            Err(error) => Err(format!("could not run open: {error}")),
        }
    }
}

/// Whether a TCP connection to the PlayTools address succeeds.
pub fn is_open(address: &str, timeout: Duration) -> bool {
    let Ok(addrs) = address.to_socket_addrs() else {
        return false;
    };
    for addr in addrs {
        if TcpStream::connect_timeout(&addr, timeout).is_ok() {
            return true;
        }
    }
    false
}
