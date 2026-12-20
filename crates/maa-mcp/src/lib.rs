//! `maa-mcp`: the MCP Streamable HTTP adapter in front of [`maa_tool::Engine`].
//!
//! The crate owns no device or job state of its own. It turns MCP tool calls
//! into [`maa_tool::Engine`] operations and speaks the MCP Streamable HTTP
//! transport on `POST /mcp`.

pub mod installer;
pub mod launcher;
pub mod protocol;
pub mod server;

pub use installer::{
    HttpClient, InstallPaths, InstallRecord, UreqClient, install_latest, install_manifest,
    verify_installed,
};
pub use launcher::{GameLauncher, PlayCoverLaunchConfig, PlayCoverLauncher};
pub use server::{
    AccessToken, DEFAULT_BIND, HttpRequest, HttpResponse, Server, ServerConfig, serve,
};
