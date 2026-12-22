//! Starting the game client before MaaCore connects to it.
//!
//! On macOS PlayCover, MaaCore's `PlayToolsController::start_game` is a no-op
//! (`StartGame is not supported on PlayTools`), so this is a `maa-mcp`
//! capability: open the PlayCover app from its server-side profile, then poll
//! the PlayTools TCP address until it accepts connections. This mirrors
//! maa-cli v0.7.8's `PlayCoverApp` (`run/external/playcover.rs`).

use std::io::{Read, Write};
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

    /// Bring an already-running game window to the foreground so macOS
    /// ScreenCaptureKit frames and PlayTools touches stay responsive.
    fn focus(&self, _config: &PlayCoverLaunchConfig) -> Result<(), String> {
        Ok(())
    }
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
        self.focus(config)
    }

    fn focus(&self, config: &PlayCoverLaunchConfig) -> Result<(), String> {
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

/// Send one click to PlayTools using normalized coordinates (`0.0..=1.0`).
/// Returns `(x, y, width, height)` in the live game coordinate space.
pub fn click_normalized(
    address: &str,
    nx: f64,
    ny: f64,
    timeout: Duration,
) -> Result<(u16, u16, u16, u16), String> {
    if !(0.0..=1.0).contains(&nx) || !(0.0..=1.0).contains(&ny) {
        return Err("normalized coordinates must be within 0.0..=1.0".into());
    }
    let addr = address
        .to_socket_addrs()
        .map_err(|e| format!("invalid PlayTools address {address}: {e}"))?
        .next()
        .ok_or_else(|| format!("PlayTools address {address} resolved to nothing"))?;
    let mut stream = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|e| format!("failed to connect PlayTools at {address}: {e}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    stream
        .write_all(b"MAA\0")
        .map_err(|e| format!("PlayTools handshake write failed: {e}"))?;
    let mut ack = [0u8; 4];
    stream
        .read_exact(&mut ack)
        .map_err(|e| format!("PlayTools handshake read failed: {e}"))?;
    if &ack != b"OKAY" {
        return Err(format!("unexpected PlayTools handshake reply: {ack:?}"));
    }

    stream
        .write_all(b"\x00\x04SIZE")
        .map_err(|e| format!("PlayTools SIZE write failed: {e}"))?;
    let mut size_buf = [0u8; 4];
    stream
        .read_exact(&mut size_buf)
        .map_err(|e| format!("PlayTools SIZE read failed: {e}"))?;
    let width = u16::from_be_bytes([size_buf[0], size_buf[1]]);
    let height = u16::from_be_bytes([size_buf[2], size_buf[3]]);
    if width == 0 || height == 0 {
        return Err("PlayTools reported empty screen size".into());
    }

    let x = ((nx * f64::from(width)).round() as u32).min(u32::from(width - 1)) as u16;
    let y = ((ny * f64::from(height)).round() as u32).min(u32::from(height - 1)) as u16;

    for phase in [0u8, 3u8] {
        let mut packet = [0u8; 12];
        packet[..6].copy_from_slice(b"\x00\x0aTUCH");
        packet[6] = phase;
        packet[7..9].copy_from_slice(&x.to_be_bytes());
        packet[9..11].copy_from_slice(&y.to_be_bytes());
        packet[11] = 0;
        stream
            .write_all(&packet)
            .map_err(|e| format!("PlayTools TUCH write failed: {e}"))?;
        std::thread::sleep(Duration::from_millis(80));
    }
    Ok((x, y, width, height))
}
