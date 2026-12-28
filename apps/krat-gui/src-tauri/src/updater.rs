use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use krat_core::{CancelToken, Progress, ProgressSink};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};
use ureq::Agent;

use crate::{open_command_for, progress_sink, AppState};

pub(crate) const DEFAULT_MANIFEST_URL: &str =
    "https://raw.githubusercontent.com/legionsa/Krat-Archiever/main/update.json";
const FALLBACK_MANIFEST_URLS: &[&str] = &[
    "https://cdn.jsdelivr.net/gh/legionsa/Krat-Archiever@main/update.json",
    "https://api.github.com/repos/legionsa/Krat-Archiever/contents/update.json",
];
const OFFICIAL_RELEASE_PREFIX: &str =
    "https://github.com/legionsa/Krat-Archiever/releases/download/";
const UPDATE_MANIFEST_ENV: &str = "KRAT_UPDATE_MANIFEST_URL";
const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
const MAX_UPDATE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_NOTES_CHARS: usize = 8_000;
const LOCAL_UPDATE_DIR: &str = "updates";
const FALLBACK_UPDATE_DIR: &str = "Krat Updates";

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAssetInfo {
    pub platform: String,
    pub name: String,
    pub url: String,
    pub sha256: String,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheck {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub notes: String,
    pub published_at: Option<String>,
    pub manifest_url: String,
    pub asset: Option<UpdateAssetInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDownload {
    pub path: String,
    pub filename: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawManifest {
    #[serde(default = "default_schema")]
    schema: u32,
    version: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    published_at: Option<String>,
    assets: HashMap<String, RawAsset>,
}

fn default_schema() -> u32 {
    1
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAsset {
    #[serde(default)]
    name: Option<String>,
    url: String,
    sha256: String,
    #[serde(default)]
    size: Option<u64>,
}

fn is_local_http(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or("");
    let host = if let Some(stripped) = authority.strip_prefix('[') {
        stripped.split(']').next().map(|h| format!("[{h}]"))
    } else {
        authority.split(':').next().map(|h| h.to_string())
    };
    matches!(host.as_deref(), Some("127.0.0.1" | "localhost" | "[::1]"))
}

fn validate_manifest_url(url: &str) -> Result<(), String> {
    if url == DEFAULT_MANIFEST_URL || url.starts_with("https://") {
        if url.chars().any(|c| c.is_whitespace() || c.is_control()) || url.len() > 2048 {
            return Err("update manifest URL is malformed".into());
        }
        return Ok(());
    }
    if is_local_http(url) && !url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Ok(());
    }
    Err(
        "update manifest URL must use https:// (plain http is allowed only for localhost tests)"
            .into(),
    )
}

fn is_builtin_manifest_url(url: &str) -> bool {
    url == DEFAULT_MANIFEST_URL || FALLBACK_MANIFEST_URLS.contains(&url)
}

fn validate_asset_url(url: &str, manifest_url: &str) -> Result<(), String> {
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) || url.len() > 2048 {
        return Err("update asset URL is malformed".into());
    }
    if url.starts_with(OFFICIAL_RELEASE_PREFIX) {
        return Ok(());
    }
    if !is_builtin_manifest_url(manifest_url) && (url.starts_with("https://") || is_local_http(url))
    {
        return Ok(());
    }
    Err("update asset URL must point to the official GitHub release downloads".into())
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn platform_candidates(os: &str) -> &'static [&'static str] {
    match os {
        "macos" => &["macos"],
        "windows" => &["windows"],
        _ => &["linux-appimage", "linux-deb"],
    }
}

fn parse_version(version: &str) -> Result<(Vec<u64>, Option<String>), String> {
    let trimmed = version.trim().trim_start_matches('v');
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(format!("invalid version '{version}'"));
    }
    let without_build = trimmed.split('+').next().unwrap_or(trimmed);
    let (core, pre) = match without_build.split_once('-') {
        Some((core, pre)) => (core, Some(pre.to_string())),
        None => (without_build, None),
    };
    let parts: Vec<u64> = core
        .split('.')
        .map(|part| {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!("invalid version '{version}'"));
            }
            part.parse::<u64>()
                .map_err(|_| format!("invalid version '{version}'"))
        })
        .collect::<Result<_, _>>()?;
    if parts.len() < 2 || parts.len() > 4 {
        return Err(format!("invalid version '{version}'"));
    }
    Ok((parts, pre))
}

fn is_newer_version(latest: &str, current: &str) -> Result<bool, String> {
    let (mut l, l_pre) = parse_version(latest)?;
    let (mut c, c_pre) = parse_version(current)?;
    let len = l.len().max(c.len());
    l.resize(len, 0);
    c.resize(len, 0);
    if l != c {
        return Ok(l > c);
    }
    match (l_pre, c_pre) {
        (None, None) => Ok(false),
        (None, Some(_)) => Ok(true),
        (Some(_), None) => Ok(false),
        (Some(lp), Some(cp)) => {
            let lparts: Vec<&str> = lp.split('.').collect();
            let cparts: Vec<&str> = cp.split('.').collect();
            for (a, b) in lparts.iter().zip(cparts.iter()) {
                if a == b {
                    continue;
                }
                return match (a.parse::<u64>(), b.parse::<u64>()) {
                    (Ok(an), Ok(bn)) => Ok(an > bn),
                    _ => Ok(a > b),
                };
            }
            Ok(lparts.len() > cparts.len())
        }
    }
}

fn parse_manifest(bytes: &[u8]) -> Result<RawManifest, String> {
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err("update manifest is too large".into());
    }
    let manifest: RawManifest = serde_json::from_slice(bytes)
        .map_err(|e| format!("update manifest is not valid JSON: {e}"))?;
    if manifest.schema != 1 {
        return Err(format!(
            "unsupported update manifest schema {}",
            manifest.schema
        ));
    }
    parse_version(&manifest.version)?;
    if manifest.notes.chars().count() > MAX_NOTES_CHARS {
        return Err("update notes are too long".into());
    }
    if let Some(published) = &manifest.published_at {
        if published.len() > 64 || published.chars().any(|c| c.is_control()) {
            return Err("update manifest publishedAt is malformed".into());
        }
    }
    if manifest.assets.is_empty() || manifest.assets.len() > 16 {
        return Err("update manifest has an invalid asset list".into());
    }
    if let Some((key, _)) = manifest
        .assets
        .iter()
        .find(|(key, _)| key.len() > 64 || key.chars().any(|c| c.is_control()))
    {
        return Err(format!("invalid update asset key '{key}'"));
    }
    for (key, asset) in &manifest.assets {
        if !is_sha256_hex(&asset.sha256) {
            return Err("update asset has an invalid SHA-256".into());
        }
        if let Some(size) = asset.size {
            if size == 0 || size > MAX_UPDATE_BYTES {
                return Err("update asset size is out of range".into());
            }
        }
        if let Some(name) = &asset.name {
            validate_update_filename(name)?;
            validate_platform_filename(key, name)?;
        }
    }
    Ok(manifest)
}

fn update_filename_extension_allowed(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some(ext) = lower.rsplit_once('.').map(|(_, ext)| ext) else {
        return false;
    };
    matches!(ext, "dmg" | "pkg" | "exe" | "msi" | "appimage" | "deb")
}

fn validate_platform_filename(key: &str, name: &str) -> Result<(), String> {
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    let allowed: &[&str] = match key {
        "macos" => &["dmg", "pkg"],
        "windows" => &["exe", "msi"],
        "linux-appimage" => &["appimage"],
        "linux-deb" => &["deb"],
        _ => return Ok(()),
    };
    if allowed.contains(&ext) {
        Ok(())
    } else {
        Err(format!(
            "update package '{}' does not match platform '{}'",
            name, key
        ))
    }
}

fn validate_update_filename(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 160
        || name.starts_with('.')
        || name.contains('/')
        || name.contains('\\')
        || name.chars().any(|c| c.is_control() || c == ':')
    {
        return Err("update filename is invalid".into());
    }
    if !update_filename_extension_allowed(name) {
        return Err("update package type is not allowed".into());
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' ' | '+'))
    {
        return Err("update filename contains unsupported characters".into());
    }
    Ok(())
}

fn filename_from_url(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn select_asset(
    manifest: &RawManifest,
    os: &str,
    manifest_url: &str,
) -> Result<Option<UpdateAssetInfo>, String> {
    for key in platform_candidates(os) {
        if let Some(asset) = manifest.assets.get(*key) {
            validate_asset_url(&asset.url, manifest_url)?;
            let name = match &asset.name {
                Some(name) => name.clone(),
                None => filename_from_url(&asset.url)
                    .ok_or_else(|| "update asset has no filename".to_string())?,
            };
            validate_update_filename(&name)?;
            validate_platform_filename(key, &name)?;
            return Ok(Some(UpdateAssetInfo {
                platform: (*key).to_string(),
                name,
                url: asset.url.clone(),
                sha256: asset.sha256.clone(),
                size: asset.size,
            }));
        }
    }
    Ok(None)
}

fn fetch_manifest_once(agent: &Agent, url: &str) -> Result<RawManifest, String> {
    let mut response = agent
        .get(url)
        .header("Accept", "application/vnd.github.raw+json")
        .call()
        .map_err(|err| match err {
            ureq::Error::StatusCode(404) => format!(
                "update manifest not found (HTTP 404). Commit update.json to the main branch and make the repository public, or set {UPDATE_MANIFEST_ENV} to a reachable manifest URL."
            ),
            ureq::Error::StatusCode(403) => format!(
                "access denied while fetching the update manifest (HTTP 403; is the repository private?). Set {UPDATE_MANIFEST_ENV} to a publicly reachable manifest URL."
            ),
            other => format!("could not fetch update manifest: {other}"),
        })?;
    if let Some(len) = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
    {
        if len > MAX_MANIFEST_BYTES {
            return Err("update manifest is too large".into());
        }
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_MANIFEST_BYTES)
        .read_to_vec()
        .map_err(|err| format!("could not read update manifest: {err}"))?;
    parse_manifest(&bytes)
}

fn fetch_manifest(manifest_url: &str) -> Result<(RawManifest, String), String> {
    validate_manifest_url(manifest_url)?;
    let config = Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .timeout_connect(Some(Duration::from_secs(4)))
        .build();
    let agent = Agent::new_with_config(config);
    let candidates: Vec<&str> = if manifest_url == DEFAULT_MANIFEST_URL {
        std::iter::once(DEFAULT_MANIFEST_URL)
            .chain(FALLBACK_MANIFEST_URLS.iter().copied())
            .collect()
    } else {
        vec![manifest_url]
    };
    let mut errors: Vec<String> = Vec::new();
    for candidate in candidates {
        match fetch_manifest_once(&agent, candidate) {
            Ok(manifest) => return Ok((manifest, candidate.to_string())),
            Err(err) => errors.push(format!("{candidate}: {err}")),
        }
    }
    Err(format!(
        "could not fetch update manifest from any endpoint: {}",
        errors.join("; ")
    ))
}

fn check_for_updates_with(
    manifest_url_override: Option<&str>,
    current_version: &str,
    os: &str,
) -> Result<UpdateCheck, String> {
    let env_url = std::env::var(UPDATE_MANIFEST_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty());
    let manifest_url = manifest_url_override
        .map(str::to_string)
        .or(env_url)
        .unwrap_or_else(|| DEFAULT_MANIFEST_URL.to_string());
    let (manifest, manifest_url) = fetch_manifest(&manifest_url)?;
    let update_available = is_newer_version(&manifest.version, current_version)?;
    let asset = if update_available {
        let selected = select_asset(&manifest, os, &manifest_url)?;
        if selected.is_none() {
            return Err(format!(
                "update {} is available but the manifest has no package for this platform ({os})",
                manifest.version
            ));
        }
        selected
    } else {
        latest_matching_asset(&manifest, os, &manifest_url)
    };
    Ok(UpdateCheck {
        current_version: current_version.to_string(),
        latest_version: manifest.version,
        update_available,
        notes: manifest.notes,
        published_at: manifest.published_at,
        manifest_url,
        asset,
    })
}

/// Show asset details for the current platform even when already up to date,
/// as long as the manifest is otherwise valid.
fn latest_matching_asset(
    manifest: &RawManifest,
    os: &str,
    manifest_url: &str,
) -> Option<UpdateAssetInfo> {
    let key = platform_candidates(os)
        .iter()
        .find(|key| manifest.assets.contains_key(**key))?;
    let asset = manifest.assets.get(*key)?;
    validate_asset_url(&asset.url, manifest_url).ok()?;
    let name = match &asset.name {
        Some(name) => name.clone(),
        None => filename_from_url(&asset.url)?,
    };
    validate_update_filename(&name).ok()?;
    validate_platform_filename(key, &name).ok()?;
    Some(UpdateAssetInfo {
        platform: (*key).to_string(),
        name,
        url: asset.url.clone(),
        sha256: asset.sha256.clone(),
        size: asset.size,
    })
}

#[tauri::command]
pub async fn check_for_updates_cmd() -> Result<UpdateCheck, String> {
    tauri::async_runtime::spawn_blocking(|| {
        check_for_updates_with(None, env!("CARGO_PKG_VERSION"), std::env::consts::OS)
    })
    .await
    .map_err(|err| format!("update check task failed: {err}"))?
}

#[cfg(test)]
fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn unique_temp_in(dir: &Path, filename: &str) -> Result<(PathBuf, File), String> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0..64u64 {
        let candidate = dir.join(format!(
            ".{filename}.part-{}-{stamp}-{}-{attempt}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(format!("could not create a temporary update file: {err}")),
        }
    }
    Err("could not allocate a unique update file".into())
}

#[allow(clippy::too_many_arguments)]
fn download_update_blocking(
    url: &str,
    sha256: &str,
    filename: &str,
    dest_dir: &Path,
    expected_size: Option<u64>,
    allow_custom_urls: bool,
    cancel: &CancelToken,
    progress: &ProgressSink,
) -> Result<UpdateDownload, String> {
    validate_update_filename(filename)?;
    if !is_sha256_hex(sha256) {
        return Err("update manifest has an invalid SHA-256".into());
    }
    let url_ok = url.starts_with(OFFICIAL_RELEASE_PREFIX)
        || (allow_custom_urls && (url.starts_with("https://") || is_local_http(url)));
    if !url_ok || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("update URL must point to an official Krat GitHub release".into());
    }
    fs::create_dir_all(dest_dir).map_err(|err| format!("could not create update folder: {err}"))?;
    let (temp_path, mut temp_file) = unique_temp_in(dest_dir, filename)?;
    let cleanup = |temp: &Path| {
        let _ = fs::remove_file(temp);
    };
    let config = Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(600)))
        .timeout_connect(Some(Duration::from_secs(15)))
        .build();
    let agent = Agent::new_with_config(config);
    let mut response = match agent.get(url).call() {
        Ok(response) => response,
        Err(err) => {
            cleanup(&temp_path);
            return Err(format!("could not download update: {err}"));
        }
    };
    let header_total = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    let total = expected_size.or(header_total).unwrap_or(0);
    if let Some(size) = expected_size {
        if size == 0 || size > MAX_UPDATE_BYTES {
            cleanup(&temp_path);
            return Err("update size is out of range".into());
        }
    }
    if let Some(len) = header_total {
        if len > MAX_UPDATE_BYTES {
            cleanup(&temp_path);
            return Err("update package is larger than the 512 MiB limit".into());
        }
    }
    let started = Instant::now();
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut done = 0u64;
    let result: Result<(), String> = (|| {
        let mut reader = response.body_mut().as_reader();
        loop {
            if cancel.is_cancelled() {
                return Err("Download cancelled.".into());
            }
            let n = reader
                .read(&mut buf)
                .map_err(|err| format!("download interrupted: {err}"))?;
            if n == 0 {
                break;
            }
            done += n as u64;
            if done > MAX_UPDATE_BYTES
                || expected_size.is_some_and(|expected| done > expected)
                || header_total.is_some_and(|expected| done > expected)
            {
                return Err("update package exceeded its declared size".into());
            }
            hasher.update(&buf[..n]);
            temp_file
                .write_all(&buf[..n])
                .map_err(|err| format!("could not write update file: {err}"))?;
            let elapsed = started.elapsed().as_secs_f64();
            let throughput = if elapsed > 0.0 {
                done as f64 / elapsed
            } else {
                0.0
            };
            let eta = if total > done && throughput > 0.0 {
                Some((total - done) as f64 / throughput)
            } else {
                None
            };
            progress.emit(Progress {
                kind: "updates".into(),
                stage: "Downloading update".into(),
                current_path: Some(filename.to_string()),
                bytes_done: done,
                bytes_total: total.max(done),
                files_done: 0,
                files_total: 1,
                throughput_bps: throughput,
                eta_secs: eta,
                elapsed_secs: elapsed,
                message: None,
            });
        }
        temp_file
            .flush()
            .map_err(|err| format!("could not flush update file: {err}"))?;
        temp_file
            .sync_all()
            .map_err(|err| format!("could not sync update file: {err}"))?;
        drop(temp_file);
        if let Some(expected) = expected_size {
            if done != expected {
                return Err(format!(
                    "update size mismatch (expected {expected} bytes, got {done})"
                ));
            }
        }
        if let Some(expected) = header_total {
            if !expected_size.is_some_and(|size| size == expected) && done != expected {
                return Err(format!(
                    "update size mismatch (expected {expected} bytes, got {done})"
                ));
            }
        }
        let actual = sha256_hex_from_hasher(hasher);
        if actual != sha256 {
            return Err(format!(
                "update SHA-256 mismatch (expected {sha256}, got {actual}); download discarded"
            ));
        }
        Ok(())
    })();
    if let Err(err) = result {
        cleanup(&temp_path);
        return Err(err);
    }
    let target = dest_dir.join(filename);
    if target.exists() {
        fs::remove_file(&target).map_err(|err| format!("could not replace old update: {err}"))?;
    }
    if let Err(err) = fs::rename(&temp_path, &target) {
        cleanup(&temp_path);
        return Err(format!("could not save update: {err}"));
    }
    let elapsed = started.elapsed().as_secs_f64();
    let throughput = if elapsed > 0.0 {
        done as f64 / elapsed
    } else {
        0.0
    };
    progress.emit(Progress {
        kind: "updates".into(),
        stage: "Update downloaded and verified".into(),
        current_path: Some(filename.to_string()),
        bytes_done: done,
        bytes_total: done.max(1),
        files_done: 1,
        files_total: 1,
        throughput_bps: throughput,
        eta_secs: Some(0.0),
        elapsed_secs: elapsed,
        message: None,
    });
    Ok(UpdateDownload {
        path: target.to_string_lossy().to_string(),
        filename: filename.to_string(),
        size: done,
        sha256: sha256.to_string(),
    })
}

fn sha256_hex_from_hasher(hasher: Sha256) -> String {
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn custom_manifest_active() -> bool {
    std::env::var(UPDATE_MANIFEST_ENV)
        .map(|value| {
            let trimmed = value.trim();
            !trimmed.is_empty() && (trimmed.starts_with("https://") || is_local_http(trimmed))
        })
        .unwrap_or(false)
}

fn update_dest_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = match app.path().app_local_data_dir() {
        Ok(base) => base.join(LOCAL_UPDATE_DIR),
        Err(_) => temp_update_dir(),
    };
    fs::create_dir_all(&dir).map_err(|err| format!("could not create update folder: {err}"))?;
    Ok(dir)
}

fn temp_update_dir() -> PathBuf {
    std::env::temp_dir().join(FALLBACK_UPDATE_DIR)
}

#[tauri::command]
pub async fn download_update_cmd(
    app: AppHandle,
    job_id: String,
    url: String,
    sha256: String,
    filename: Option<String>,
    expected_size: Option<u64>,
) -> Result<UpdateDownload, String> {
    if job_id.trim().is_empty() {
        return Err("missing job id".into());
    }
    let filename = filename
        .or_else(|| filename_from_url(&url))
        .ok_or_else(|| "update asset has no filename".to_string())?;
    validate_update_filename(&filename)?;
    let dest_dir = update_dest_dir(&app)?;
    let state = app.state::<AppState>();
    let cancel = state.start_job(&job_id);
    let sink = progress_sink(&app, &job_id);
    let allow_custom = custom_manifest_active();
    let job_for_cleanup = job_id.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || {
        download_update_blocking(
            &url,
            &sha256,
            &filename,
            &dest_dir,
            expected_size,
            allow_custom,
            &cancel,
            &sink,
        )
    })
    .await;
    app.state::<AppState>().finish_job(&job_for_cleanup);
    joined.map_err(|err| format!("update download task failed: {err}"))?
}

#[tauri::command]
pub fn open_downloaded_update_cmd(app: AppHandle, path: String) -> Result<String, String> {
    let path = PathBuf::from(path);
    validate_update_filename(
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(""),
    )?;
    let abs = fs::canonicalize(&path).map_err(|err| format!("update file not found: {err}"))?;
    if !abs.is_file() {
        return Err("update path is not a file".into());
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(local_data) = app.path().app_local_data_dir() {
        if let Ok(canon) = fs::canonicalize(local_data.join(LOCAL_UPDATE_DIR)) {
            roots.push(canon);
        }
    }
    if let Ok(canon) = fs::canonicalize(temp_update_dir()) {
        roots.push(canon);
    }
    if !roots.iter().any(|root| abs.starts_with(root)) {
        return Err("update file is not inside Krat's update folder".into());
    }
    let (program, args) = open_command_for(&abs);
    std::process::Command::new(program)
        .args(args)
        .spawn()
        .map_err(|err| format!("could not open the update installer: {err}"))?;
    Ok(abs.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison_handles_numeric_and_prerelease() {
        assert!(is_newer_version("0.3.0", "0.2.0").unwrap());
        assert!(is_newer_version("0.10.0", "0.9.9").unwrap());
        assert!(is_newer_version("v1.0.0", "0.99.99").unwrap());
        assert!(!is_newer_version("0.2.0", "0.2.0").unwrap());
        assert!(!is_newer_version("0.2.0", "0.2.1").unwrap());
        assert!(!is_newer_version("0.3.0-rc.1", "0.3.0").unwrap());
        assert!(is_newer_version("0.3.0", "0.3.0-rc.1").unwrap());
        assert!(is_newer_version("0.3.0-rc.2", "0.3.0-rc.1").unwrap());
        assert!(is_newer_version("bad", "0.2.0").is_err());
    }

    #[test]
    fn manifest_validation_accepts_current_release_shape() {
        let json = r#"{
            "schema": 1,
            "version": "0.2.0",
            "publishedAt": "2026-12-24",
            "notes": "Bug fixes",
            "assets": {
                "macos": {
                    "name": "Krat_0.2.0_universal.dmg",
                    "url": "https://github.com/legionsa/Krat-Archiever/releases/download/v0.2.0/Krat_0.2.0_universal.dmg",
                    "sha256": "1d705b011af647fd7d345ce4687764b824267c15d169f62a02c9b5a5dc3fcccb",
                    "size": 8140800
                }
            }
        }"#;
        let manifest = parse_manifest(json.as_bytes()).unwrap();
        assert_eq!(manifest.version, "0.2.0");
        let asset = select_asset(&manifest, "macos", DEFAULT_MANIFEST_URL)
            .unwrap()
            .unwrap();
        assert_eq!(asset.name, "Krat_0.2.0_universal.dmg");
        assert_eq!(asset.platform, "macos");
    }

    #[test]
    fn manifest_rejects_bad_assets_and_unsafe_filenames() {
        let base = |url: &str, sha: &str, name: &str| {
            format!(
                r#"{{"schema":1,"version":"0.3.0","assets":{{"macos":{{"name":"{name}","url":"{url}","sha256":"{sha}"}}}}}}"#
            )
        };
        let good_sha = "a".repeat(64);
        assert!(parse_manifest(
            base(
                "https://github.com/legionsa/Krat-Archiever/releases/download/v0.3.0/Krat.dmg",
                &good_sha,
                "Krat.dmg"
            )
            .as_bytes()
        )
        .is_ok());
        assert!(parse_manifest(
            base("https://evil.example/Krat.dmg", &good_sha, "Krat.dmg").as_bytes()
        )
        .is_ok());
        let manifest =
            parse_manifest(base("https://evil.example/Krat.dmg", &good_sha, "Krat.dmg").as_bytes())
                .unwrap();
        assert!(select_asset(&manifest, "macos", DEFAULT_MANIFEST_URL).is_err());
        assert!(parse_manifest(
            base(
                "https://github.com/legionsa/Krat-Archiever/releases/download/v1/Krat.dmg",
                "short",
                "Krat.dmg"
            )
            .as_bytes()
        )
        .is_err());
        assert!(parse_manifest(
            base(
                "https://github.com/legionsa/Krat-Archiever/releases/download/v1/Krat.dmg",
                &good_sha,
                "../evil.dmg"
            )
            .as_bytes()
        )
        .is_err());
        assert!(parse_manifest(
            base(
                "https://github.com/legionsa/Krat-Archiever/releases/download/v1/Krat.dmg",
                &good_sha,
                "evil.exe"
            )
            .as_bytes()
        )
        .is_err());
        assert!(parse_manifest(
            base(
                "https://github.com/legionsa/Krat-Archiever/releases/download/v1/Krat.dmg",
                &good_sha,
                "evil.sh"
            )
            .as_bytes()
        )
        .is_err());
        assert!(select_asset(&manifest, "macos", "http://127.0.0.1:9/update.json").is_ok());
    }

    #[test]
    fn fallback_manifest_urls_keep_asset_validation_strict() {
        for url in FALLBACK_MANIFEST_URLS {
            assert!(is_builtin_manifest_url(url));
            assert!(validate_asset_url(
                "https://github.com/legionsa/Krat-Archiever/releases/download/v0.4.1/Krat_0.4.1_universal.dmg",
                url
            )
            .is_ok());
            assert!(validate_asset_url("https://evil.example/Krat.dmg", url).is_err());
        }
        assert!(is_builtin_manifest_url(DEFAULT_MANIFEST_URL));
        assert!(!is_builtin_manifest_url("https://example.com/update.json"));
    }

    #[test]
    fn fetch_manifest_reports_newer_release_and_asset() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;
        let manifest = r#"{
            "schema": 1,
            "version": "0.3.0",
            "notes": "New release",
            "publishedAt": "2027-01-01",
            "assets": {
                "macos": {
                    "name": "Krat_0.3.0_universal.dmg",
                    "url": "https://github.com/legionsa/Krat-Archiever/releases/download/v0.3.0/Krat_0.3.0_universal.dmg",
                    "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "size": 1000
                },
                "windows": {
                    "name": "Krat_0.3.0_x64-setup.exe",
                    "url": "https://github.com/legionsa/Krat-Archiever/releases/download/v0.3.0/Krat_0.3.0_x64-setup.exe",
                    "sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "size": 1000
                }
            }
        }"#;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body = manifest.to_string();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut req = [0u8; 1024];
                let _ = stream.read(&mut req);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        let url = format!("http://{addr}/update.json");
        let check = check_for_updates_with(Some(&url), "0.2.0", "macos").unwrap();
        assert!(check.update_available);
        assert_eq!(check.latest_version, "0.3.0");
        assert_eq!(check.asset.unwrap().name, "Krat_0.3.0_universal.dmg");
        let current = check_for_updates_with(Some(&url), "0.3.0", "windows").unwrap();
        assert!(!current.update_available);
        assert_eq!(current.asset.unwrap().name, "Krat_0.3.0_x64-setup.exe");
        server.join().unwrap();
    }

    #[test]
    fn download_verifies_sha256_and_rejects_mismatch() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;
        let payload = b"fake update payload".to_vec();
        let good_sha = sha256_hex(&payload);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server_payload = payload.clone();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut req = [0u8; 1024];
                let _ = stream.read(&mut req);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                    server_payload.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
                stream.write_all(&server_payload).unwrap();
            }
        });
        let dir = std::env::temp_dir().join(format!("krat-update-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let url = format!("http://{addr}/Krat_test.dmg");
        let ok = download_update_blocking(
            &url,
            &good_sha,
            "Krat_test.dmg",
            &dir,
            Some(payload.len() as u64),
            true,
            &CancelToken::new(),
            &ProgressSink::none(),
        )
        .unwrap();
        assert_eq!(ok.size, payload.len() as u64);
        assert_eq!(fs::read(&ok.path).unwrap(), payload);
        let bad = download_update_blocking(
            &url,
            &"b".repeat(64),
            "Krat_test_bad.dmg",
            &dir,
            Some(payload.len() as u64),
            true,
            &CancelToken::new(),
            &ProgressSink::none(),
        )
        .unwrap_err();
        assert!(bad.contains("SHA-256 mismatch"), "{bad}");
        assert!(!dir.join("Krat_test_bad.dmg").exists());
        server.join().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
