use maa_mcp::installer::{
    HttpClient, InstallPaths, VersionManifest, extract_zip_archive, install_manifest,
    parse_manifest, sha256_file, this_asset_name, verify_installed,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_root(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "maa-mcp-installer-{tag}-{}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, content) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(content).unwrap();
        }
        writer.finish().unwrap();
    }
    cursor.into_inner()
}

fn manifest_json(
    version: &str,
    zip: &[u8],
    sha256: Option<&str>,
    url: &str,
    mirrors: &[&str],
) -> Vec<u8> {
    serde_json::json!({
        "version": version,
        "details": {"assets": [{
            "name": this_asset_name(version),
            "size": zip.len(),
            "browser_download_url": url,
            "mirrors": mirrors,
            "sha256": sha256,
        }]}
    })
    .to_string()
    .into_bytes()
}

struct TestClient {
    files: HashMap<String, Vec<u8>>,
    calls: Mutex<Vec<String>>,
}

impl TestClient {
    fn new(files: &[(&str, Vec<u8>)]) -> Self {
        Self {
            files: files
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect(),
            calls: Mutex::new(Vec::new()),
        }
    }
}

impl HttpClient for TestClient {
    fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        self.calls.lock().unwrap().push(url.to_owned());
        self.files
            .get(url)
            .cloned()
            .ok_or_else(|| format!("404: {url}"))
    }

    fn download(&self, url: &str, dest: &Path) -> Result<u64, String> {
        self.calls.lock().unwrap().push(url.to_owned());
        let bytes = self
            .files
            .get(url)
            .cloned()
            .ok_or_else(|| format!("404: {url}"))?;
        std::fs::write(dest, &bytes).map_err(|error| error.to_string())?;
        Ok(bytes.len() as u64)
    }
}

fn zip_fixture() -> Vec<u8> {
    build_zip(&[
        ("libMaaCore.dylib", b"fake-maa-core-library"),
        ("libMaaUtils.dylib", b"fake-utils"),
        ("resource/tasks/tasks.json", b"{\"tasks\":[]}"),
        ("resource/config.json", b"{}"),
    ])
}

#[test]
fn installs_manifest_asset_verifies_and_records_previous() {
    let root = temp_root("success");
    let paths = InstallPaths::new(root.clone());
    let zip = zip_fixture();
    let digest = sha256_hex(&zip);
    let manifest = parse_manifest(&manifest_json(
        "v6.23.4",
        &zip,
        Some(&digest),
        "https://example.test/core.zip",
        &[],
    ))
    .unwrap();
    let client = TestClient::new(&[("https://example.test/core.zip", zip.clone())]);

    let record = install_manifest(&paths, &client, &manifest, "stable", true).unwrap();
    assert_eq!(record.version, "6.23.4");
    assert_eq!(record.channel, "stable");
    assert_eq!(record.sha256.as_deref(), Some(digest.as_str()));
    assert_eq!(record.previous, None);
    assert!(
        paths
            .version_lib_dir("6.23.4")
            .join("libMaaCore.dylib")
            .is_file()
    );
    assert!(
        paths
            .version_resource_dir("6.23.4")
            .join("tasks/tasks.json")
            .is_file()
    );
    assert!(paths.install_json().is_file());

    let report = verify_installed(&paths, false).unwrap();
    assert!(report.ok);
    assert_eq!(report.version.as_deref(), Some("6.23.4"));
    assert!(report.library.is_some());

    // Reinstall the same manifest: previous points at the same version and
    // the old directory is replaced without losing the record.
    let again = install_manifest(&paths, &client, &manifest, "stable", true).unwrap();
    assert_eq!(again.previous.as_deref(), Some("6.23.4"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn sha256_mismatch_and_size_mismatch_leave_no_install_record() {
    let root = temp_root("bad-hash");
    let paths = InstallPaths::new(root.clone());
    let zip = zip_fixture();
    let manifest = parse_manifest(&manifest_json(
        "v6.23.4",
        &zip,
        Some("deadbeef"),
        "https://example.test/core.zip",
        &[],
    ))
    .unwrap();
    let client = TestClient::new(&[("https://example.test/core.zip", zip.clone())]);
    let error = install_manifest(&paths, &client, &manifest, "stable", true).unwrap_err();
    assert!(error.contains("sha256"), "{error}");
    assert!(!paths.install_json().exists());
    let _ = std::fs::remove_dir_all(&root);

    let root = temp_root("bad-size");
    let paths = InstallPaths::new(root.clone());
    let mut manifest = parse_manifest(&manifest_json(
        "v6.23.4",
        &zip,
        None,
        "https://example.test/core.zip",
        &[],
    ))
    .unwrap();
    manifest.details.assets[0].size += 1;
    let client = TestClient::new(&[("https://example.test/core.zip", zip.clone())]);
    let error = install_manifest(&paths, &client, &manifest, "stable", true).unwrap_err();
    assert!(error.contains("size"), "{error}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn mirror_fallback_works_when_primary_download_url_fails() {
    let root = temp_root("mirror");
    let paths = InstallPaths::new(root.clone());
    let zip = zip_fixture();
    let manifest = parse_manifest(&manifest_json(
        "v6.23.4",
        &zip,
        None,
        "https://example.test/broken.zip",
        &["https://mirror.test/core.zip"],
    ))
    .unwrap();
    let client = TestClient::new(&[("https://mirror.test/core.zip", zip)]);
    let record = install_manifest(&paths, &client, &manifest, "stable", true).unwrap();
    assert_eq!(record.source, "https://mirror.test/core.zip");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn zip_traversal_is_rejected() {
    let root = temp_root("traversal");
    let paths = InstallPaths::new(root.clone());
    let zip = build_zip(&[
        ("libMaaCore.dylib", b"fake"),
        ("resource/tasks.json", b"{}"),
        ("../escape.txt", b"evil"),
    ]);
    let manifest = parse_manifest(&manifest_json(
        "v6.23.4",
        &zip,
        None,
        "https://example.test/core.zip",
        &[],
    ))
    .unwrap();
    let client = TestClient::new(&[("https://example.test/core.zip", zip)]);
    let error = install_manifest(&paths, &client, &manifest, "stable", true).unwrap_err();
    assert!(error.contains("escapes"), "{error}");
    assert!(!root.join("escape.txt").exists());
    assert!(!paths.install_json().exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn failed_upgrade_keeps_the_old_install_and_verify_does_not_require_resource() {
    let root = temp_root("rollback");
    let paths = InstallPaths::new(root.clone());
    let zip4 = zip_fixture();
    let manifest4 = parse_manifest(&manifest_json(
        "v6.23.4",
        &zip4,
        None,
        "https://example.test/core.zip",
        &[],
    ))
    .unwrap();
    let client = TestClient::new(&[("https://example.test/core.zip", zip4.clone())]);
    install_manifest(&paths, &client, &manifest4, "stable", true).unwrap();

    let zip5 = build_zip(&[("libMaaCore.dylib", b"v5")]);
    let manifest5 = parse_manifest(&manifest_json(
        "v6.23.5",
        &zip5,
        None,
        "https://example.test/core.zip",
        &[],
    ))
    .unwrap();
    let client = TestClient::new(&[("https://example.test/core.zip", zip5.clone())]);
    // make the payload fail before switch: manifest says a different size
    let mut bad = manifest5;
    bad.details.assets[0].size += 5;
    assert!(install_manifest(&paths, &client, &bad, "stable", true).is_err());
    assert_eq!(paths.read_record().unwrap().version, "6.23.4");
    assert!(verify_installed(&paths, false).unwrap().ok);

    // --no-resource install does not require a resource directory.
    let root2 = temp_root("no-resource");
    let paths2 = InstallPaths::new(root2.clone());
    let manifest = parse_manifest(&manifest_json(
        "v6.23.4",
        &zip4,
        None,
        "https://example.test/core.zip",
        &[],
    ))
    .unwrap();
    let client = TestClient::new(&[("https://example.test/core.zip", zip4)]);
    let record = install_manifest(&paths2, &client, &manifest, "stable", false).unwrap();
    assert!(!record.include_resource);
    assert!(!paths2.version_resource_dir("6.23.4").exists());
    assert!(verify_installed(&paths2, false).unwrap().ok);
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&root2);
}

#[test]
fn extract_zip_and_sha256_file_are_available_as_library_helpers() {
    let root = temp_root("helpers");
    let zip = zip_fixture();
    let archive = root.join("core.zip");
    std::fs::write(&archive, &zip).unwrap();
    assert_eq!(sha256_file(&archive).unwrap(), sha256_hex(&zip));
    let stage = root.join("stage");
    extract_zip_archive(&archive, &stage, true).unwrap();
    assert!(stage.join("lib/libMaaCore.dylib").is_file());
    assert!(stage.join("resource/tasks/tasks.json").is_file());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn manifest_parse_is_just_serde_and_missing_asset_is_named() {
    let zip = zip_fixture();
    let json = manifest_json("v6.23.4", &zip, None, "https://example.test/core.zip", &[]);
    let manifest: VersionManifest = parse_manifest(&json).unwrap();
    assert!(manifest.asset_for_platform().is_some());
    // An asset name for another OS is never accepted for this platform.
    let mut other = manifest;
    other.details.assets[0].name = "MAA-v6.23.4-other.zip".into();
    assert!(other.asset_for_platform().is_none());
}

#[test]
fn resource_version_reads_last_updated_from_resource_version_json() {
    let root = temp_root("resource-version");
    std::fs::create_dir_all(root.join("resource")).unwrap();
    std::fs::write(
        root.join("resource/version.json"),
        br#"{"last_updated":"2026-12-09 11:41:06.000"}"#,
    )
    .unwrap();
    assert_eq!(
        maa_mcp::installer::read_resource_version(&root).as_deref(),
        Some("2026-12-09 11:41:06.000")
    );
    assert_eq!(
        maa_mcp::installer::read_resource_version(&root.join("nope")),
        None
    );
    let _ = std::fs::remove_dir_all(&root);
}
