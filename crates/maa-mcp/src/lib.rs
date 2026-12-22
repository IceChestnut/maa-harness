//! `maa-mcp`: the MCP Streamable HTTP daemon and MaaCore runtime engine.
//!
//! Device/job/event state and the dynamic MaaCore FFI wrapper live in
//! [`tool`]; the remaining modules expose them over the MCP Streamable HTTP
//! transport on `POST /mcp` and the `/admin/*` console.

pub mod installer;
pub mod launcher;
pub mod protocol;
pub mod server;
pub mod tool;

pub use installer::{
    HttpClient, InstallPaths, InstallRecord, UreqClient, install_latest, install_manifest,
    verify_installed,
};
pub use launcher::{GameLauncher, PlayCoverLaunchConfig, PlayCoverLauncher};
pub use server::{
    AccessToken, DEFAULT_BIND, HttpRequest, HttpResponse, Server, ServerConfig, serve,
};
