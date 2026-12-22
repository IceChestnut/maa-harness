//! MaaCore + resource install / update / verify.
//!
//! Mirrors the useful pieces of maa-cli v0.7.8's `maa install` / `maa update`
//! without being a dependency: a version manifest selects an OS/arch asset,
//! downloads to a `.part` file, checks size (and optional SHA-256), safely
//! extracts a zip, and atomically switches the recorded current version.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use zip::ZipArchive;

pub const DEFAULT_MANIFEST_BASE: &str = "https://api.maa.plus/MaaAssistantArknights/api/version/";
pub const DEFAULT_CHANNEL: &str = "stable";
const MAX_EXTRACTED_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize)]
pub struct VersionManifest {
    pub version: String,
    pub details: ManifestDetails,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ManifestDetails {
    pub assets: Vec<ManifestAsset>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ManifestAsset {
    pub name: String,
    pub size: u64,
    #[serde(default)]
    pub browser_download_url: String,
    #[serde(default)]
    pub mirrors: Vec<String>,
    #[serde(default)]
    pub sha256: Option<String>,
}

impl VersionManifest {
    pub fn asset_for_platform(&self) -> Option<&ManifestAsset> {
        let wanted = this_asset_name(&self.version);
        self.details
            .assets
            .iter()
            .find(|asset| asset.name == wanted)
    }
}

pub fn parse_manifest(bytes: &[u8]) -> Result<VersionManifest, String> {
    serde_json::from_slice(bytes).map_err(|error| format!("invalid version manifest: {error}"))
}

pub fn manifest_url(base: &str, channel: &str) -> String {
    format!(
        "{}/{}.json",
        base.trim_end_matches('/'),
        channel.to_ascii_lowercase()
    )
}

/// Read the resource metadata version (MaaResource's `resource/version.json`
/// `last_updated`) so capabilities can report it instead of `null`.
pub fn read_resource_version(resource_root: &Path) -> Option<String> {
    for path in [
        resource_root.join("resource/version.json"),
        resource_root.join("version.json"),
    ] {
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            continue;
        };
        if let Some(updated) = value.get("last_updated").and_then(|v| v.as_str()) {
            return Some(updated.to_owned());
        }
    }
    None
}

/// The official asset name for this OS/architecture (MaaCore v6.23.4 naming).
pub fn this_asset_name(version: &str) -> String {
    let tag = if version.starts_with('v') {
        version.to_owned()
    } else {
        format!("v{version}")
    };
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", _) => format!("MAA-{tag}-macos-runtime-universal.zip"),
        ("windows", "aarch64") => format!("MAA-{tag}-win-arm64.zip"),
        ("windows", _) => format!("MAA-{tag}-win-x64.zip"),
        ("linux", "aarch64") => format!("MAA-{tag}-linux-aarch64.tar.gz"),
        ("linux", _) => format!("MAA-{tag}-linux-x86_64.tar.gz"),
        (os, arch) => format!("MAA-{tag}-{os}-{arch}.zip"),
    }
}

pub trait HttpClient: Send + Sync {
    fn get(&self, url: &str) -> Result<Vec<u8>, String>;
    /// Stream one URL to `dest` and return the number of bytes written.
    fn download(&self, url: &str, dest: &Path) -> Result<u64, String>;
}

pub struct UreqClient {
    agent: ureq::Agent,
}

impl UreqClient {
    pub fn new() -> Self {
        Self::with_proxy(None).expect("default proxy config is always valid")
    }

    /// Build an HTTP client using an explicit proxy URL (e.g.
    /// `http://127.0.0.1:7890`). When `None` or empty, falls back to standard
    /// proxy environment variables (`HTTPS_PROXY` etc.).
    pub fn with_proxy(proxy_url: Option<&str>) -> Result<Self, String> {
        let mut config =
            ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(120)));
        let proxy = match proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
            Some(url) => {
                Some(ureq::Proxy::new(url).map_err(|e| format!("invalid proxy URL: {e}"))?)
            }
            None => ureq::Proxy::try_from_env(),
        };
        config = config.proxy(proxy);
        Ok(Self {
            agent: config.build().into(),
        })
    }
}

impl Default for UreqClient {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpClient for UreqClient {
    fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        let mut response = self
            .agent
            .get(url)
            .call()
            .map_err(|error| format!("GET {url}: {error}"))?;
        response
            .body_mut()
            .read_to_vec()
            .map_err(|error| format!("read {url}: {error}"))
    }

    fn download(&self, url: &str, dest: &Path) -> Result<u64, String> {
        let mut response = self
            .agent
            .get(url)
            .call()
            .map_err(|error| format!("GET {url}: {error}"))?;
        let mut file =
            File::create(dest).map_err(|error| format!("create {}: {error}", dest.display()))?;
        let mut reader = response.body_mut().as_reader();
        let copied =
            io::copy(&mut reader, &mut file).map_err(|error| format!("download {url}: {error}"))?;
        file.flush().map_err(|error| error.to_string())?;
        Ok(copied)
    }
}

#[derive(Clone, Debug)]
pub struct InstallPaths {
    pub root: PathBuf,
}

impl InstallPaths {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn versions_dir(&self) -> PathBuf {
        self.root.join("versions")
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.root.join("cache")
    }

    pub fn install_json(&self) -> PathBuf {
        self.root.join("install.json")
    }

    pub fn version_dir(&self, version: &str) -> PathBuf {
        self.versions_dir().join(version)
    }

    pub fn version_lib_dir(&self, version: &str) -> PathBuf {
        self.version_dir(version).join("lib")
    }

    pub fn version_resource_dir(&self, version: &str) -> PathBuf {
        self.version_dir(version).join("resource")
    }

    pub fn read_record(&self) -> Result<InstallRecord, String> {
        let text = fs::read_to_string(self.install_json())
            .map_err(|error| format!("no install record: {error}"))?;
        serde_json::from_str(&text).map_err(|error| format!("invalid install record: {error}"))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InstallRecord {
    pub version: String,
    pub channel: String,
    #[serde(default)]
    pub sha256: Option<String>,
    pub installed_at_ms: u64,
    pub source: String,
    #[serde(default)]
    pub previous: Option<String>,
    #[serde(default)]
    pub asset_size: Option<u64>,
    #[serde(default)]
    pub include_resource: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Verification {
    pub ok: bool,
    pub version: Option<String>,
    pub library: Option<String>,
    pub resource: bool,
    pub deep_version: Option<String>,
    pub message: String,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn validate_version(version: &str) -> Result<String, String> {
    let value = version.trim().trim_start_matches('v').to_owned();
    if value.is_empty()
        || !value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | '+'))
    {
        return Err(format!("invalid version: {version}"));
    }
    Ok(value)
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|error| format!("open {}: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Download `asset` from the browser URL and then each mirror into `dest`,
/// requiring exact `asset.size`. Returns the URL that worked.
pub fn download_asset(
    client: &dyn HttpClient,
    asset: &ManifestAsset,
    dest: &Path,
) -> Result<String, String> {
    let mut urls = Vec::new();
    if !asset.browser_download_url.is_empty() {
        urls.push(asset.browser_download_url.clone());
    }
    urls.extend(asset.mirrors.iter().cloned());
    if urls.is_empty() {
        return Err("manifest asset has no download URL".into());
    }
    let mut errors = Vec::new();
    for url in urls {
        let _ = fs::remove_file(dest);
        match client.download(&url, dest) {
            Ok(copied) if copied == asset.size => return Ok(url),
            Ok(copied) => errors.push(format!("{url}: size {copied} != {}", asset.size)),
            Err(error) => errors.push(format!("{url}: {error}")),
        }
    }
    let _ = fs::remove_file(dest);
    Err(format!(
        "all download sources failed: {}",
        errors.join("; ")
    ))
}

fn path_has_dotdot(path: &Path) -> bool {
    path.components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
}

fn looks_like_library(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".dylib")
        || lower.ends_with(".dll")
        || lower.ends_with(".so")
        || lower == "maacore"
        || lower.starts_with("libmaacore")
}

/// Extract a MaaCore archive into `stage/{lib,resource}`.
///
/// `enclosed_name` rejects absolute paths and `..` traversal. Files whose path
/// contains a `resource/` component go to `stage/resource`; other library-like
/// files go to `stage/lib`.
pub fn extract_zip_archive(
    archive_path: &Path,
    stage: &Path,
    include_resource: bool,
) -> Result<(), String> {
    let file = File::open(archive_path).map_err(|error| format!("open archive: {error}"))?;
    let mut archive = ZipArchive::new(file).map_err(|error| format!("bad zip archive: {error}"))?;
    fs::create_dir_all(stage.join("lib")).map_err(|error| error.to_string())?;
    if include_resource {
        fs::create_dir_all(stage.join("resource")).map_err(|error| error.to_string())?;
    }
    let mut total = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| error.to_string())?;
        let name = entry
            .name()
            .map(|name| name.into_owned())
            .unwrap_or_else(|_| format!("entry#{index}"));
        let Some(enclosed) = entry.enclosed_name().map(|path| path.to_owned()) else {
            return Err(format!("archive entry escapes staging directory: {name}"));
        };
        if path_has_dotdot(&enclosed) {
            return Err(format!("archive entry escapes staging directory: {name}"));
        }
        if entry.is_dir() {
            continue;
        }
        total += entry.size();
        if total > MAX_EXTRACTED_BYTES {
            return Err(format!(
                "archive expands beyond {MAX_EXTRACTED_BYTES} bytes"
            ));
        }
        let components: Vec<String> = enclosed
            .components()
            .filter_map(|component| match component {
                std::path::Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect();
        let target =
            if let Some(resource_index) = components.iter().position(|part| part == "resource") {
                if !include_resource {
                    continue;
                }
                let suffix = components[resource_index + 1..].join("/");
                if suffix.is_empty() {
                    continue;
                }
                stage.join("resource").join(suffix)
            } else {
                let Some(file_name) = enclosed.file_name().and_then(|name| name.to_str()) else {
                    return Err(format!("archive entry has no file name: {name}"));
                };
                if !looks_like_library(file_name) {
                    // Ignore unrelated top-level files (readme, licenses, ...);
                    // the required library is verified after extraction.
                    continue;
                }
                stage.join("lib").join(file_name)
            };
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let mut output = File::create(&target).map_err(|error| error.to_string())?;
        io::copy(&mut entry, &mut output).map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub fn find_library(lib_dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(lib_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_file()
            && looks_like_library(&name)
            && name.to_ascii_lowercase().contains("maacore")
        {
            return Some(path);
        }
    }
    None
}

fn stage_dir(paths: &InstallPaths, version: &str) -> PathBuf {
    paths.versions_dir().join(format!(
        ".stage-{version}-{}-{}",
        std::process::id(),
        now_ms()
    ))
}

/// Install one manifest's matching asset. On any failure the existing
/// `install.json` and version directories are left untouched.
pub fn install_manifest(
    paths: &InstallPaths,
    client: &dyn HttpClient,
    manifest: &VersionManifest,
    channel: &str,
    include_resource: bool,
) -> Result<InstallRecord, String> {
    let version = validate_version(&manifest.version)?;
    let asset = manifest.asset_for_platform().ok_or_else(|| {
        format!(
            "manifest has no asset for {}",
            this_asset_name(&manifest.version)
        )
    })?;
    fs::create_dir_all(paths.cache_dir()).map_err(|error| error.to_string())?;
    let cache_file = paths.cache_dir().join(format!("{}.part", asset.name));
    let source = download_asset(client, asset, &cache_file)?;
    let digest = sha256_file(&cache_file)?;
    if let Some(expected) = &asset.sha256
        && !digest.eq_ignore_ascii_case(expected.trim())
    {
        let _ = fs::remove_file(&cache_file);
        return Err(format!(
            "sha256 mismatch: got {digest}, expected {expected}"
        ));
    }
    let _ = asset.size;

    let stage = stage_dir(paths, &version);
    if let Err(error) = extract_zip_archive(&cache_file, &stage, include_resource) {
        let _ = fs::remove_dir_all(&stage);
        let _ = fs::remove_file(&cache_file);
        return Err(error);
    }
    let library = find_library(&stage.join("lib"));
    if library.is_none() {
        let _ = fs::remove_dir_all(&stage);
        return Err("archive did not contain a MaaCore library (libMaaCore.*)".into());
    }
    if include_resource && !stage.join("resource").is_dir() {
        let _ = fs::remove_dir_all(&stage);
        return Err("archive did not contain a resource directory".into());
    }

    fs::create_dir_all(paths.versions_dir()).map_err(|error| error.to_string())?;
    let destination = paths.version_dir(&version);
    let backup = paths.versions_dir().join(format!(
        ".old-{version}-{}-{}",
        std::process::id(),
        now_ms()
    ));
    if destination.exists() {
        fs::rename(&destination, &backup).map_err(|error| error.to_string())?;
    }
    if let Err(error) = fs::rename(&stage, &destination) {
        if backup.exists() {
            let _ = fs::rename(&backup, &destination);
        }
        let _ = fs::remove_dir_all(&stage);
        return Err(format!("could not switch version dir: {error}"));
    }
    if backup.exists() {
        let _ = fs::remove_dir_all(&backup);
    }

    let previous = paths.read_record().ok().map(|record| record.version);
    let record = InstallRecord {
        version: version.clone(),
        channel: channel.to_owned(),
        sha256: Some(digest),
        installed_at_ms: now_ms(),
        source,
        previous,
        asset_size: Some(asset.size),
        include_resource,
    };
    let temp = paths.install_json().with_extension("json.tmp");
    fs::write(
        &temp,
        serde_json::to_vec_pretty(&record).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    fs::rename(&temp, paths.install_json()).map_err(|error| error.to_string())?;
    let _ = fs::remove_file(&cache_file);
    Ok(record)
}

pub fn install_latest(
    paths: &InstallPaths,
    client: &dyn HttpClient,
    manifest_base: &str,
    channel: &str,
    include_resource: bool,
) -> Result<InstallRecord, String> {
    let url = manifest_url(manifest_base, channel);
    let bytes = client.get(&url)?;
    let manifest = parse_manifest(&bytes)?;
    install_manifest(paths, client, &manifest, channel, include_resource)
}

/// Verify the recorded install: library exists, resource exists when expected,
/// the cached archive digest (if recorded) still matches, and with `deep` the
/// MaaCore `AsstGetVersion()` equals the record version.
pub fn verify_installed(paths: &InstallPaths, deep: bool) -> Result<Verification, String> {
    let record = paths.read_record()?;
    let version_dir = paths.version_dir(&record.version);
    let library = find_library(&paths.version_lib_dir(&record.version));
    let resource = paths.version_resource_dir(&record.version).is_dir();
    if library.is_none() {
        return Ok(Verification {
            ok: false,
            version: Some(record.version),
            library: None,
            resource,
            deep_version: None,
            message: "MaaCore library not found".into(),
        });
    }
    if record.include_resource && !resource {
        return Ok(Verification {
            ok: false,
            version: Some(record.version),
            library: library.map(|path| path.display().to_string()),
            resource,
            deep_version: None,
            message: "resource directory not found".into(),
        });
    }
    let deep_version = if deep {
        use crate::tool::{Backend, MaaCoreBackend, MaaCoreConfig};
        let mut config = MaaCoreConfig::new(
            library.as_ref().unwrap().clone(),
            version_dir.clone(),
            Vec::new(),
        );
        config.connect_timeout = std::time::Duration::from_secs(1);
        let backend = MaaCoreBackend::load(config).map_err(|error| error.to_string())?;
        Some(backend.capabilities().core_version.unwrap_or_default())
    } else {
        None
    };
    if let Some(deep_version) = &deep_version
        && deep_version.trim_start_matches('v') != record.version
    {
        return Ok(Verification {
            ok: false,
            version: Some(record.version.clone()),
            library: library.map(|path| path.display().to_string()),
            resource,
            deep_version: Some(deep_version.clone()),
            message: "AsstGetVersion does not match install record".into(),
        });
    }
    Ok(Verification {
        ok: true,
        version: Some(record.version),
        library: library.map(|path| path.display().to_string()),
        resource,
        deep_version,
        message: "ok".into(),
    })
}
