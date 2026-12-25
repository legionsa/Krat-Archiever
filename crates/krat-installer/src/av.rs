use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use krat_core::{CancelToken, ProgressSink};
use serde_json::Value;
use ureq::Agent;

use crate::error::InstallerError;
use crate::model::{now_unix, sha256_file, sha256_hex, ScanSummary};
use crate::package::emit_progress;

const VT_DEFAULT_BASE_URL: &str = "https://www.virustotal.com";
const VT_MAX_UPLOAD_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct ScanOptions {
    pub enabled: bool,
    pub api_key: Option<String>,
    pub upload_unknown: bool,
    pub base_url: Option<String>,
    pub poll_interval_ms: u64,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            enabled: false,
            api_key: None,
            upload_unknown: false,
            base_url: None,
            poll_interval_ms: 2_000,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScanFile {
    pub source_path: PathBuf,
    pub archive_path: String,
}

#[derive(Clone, Debug)]
enum Verdict {
    Clean,
    Unknown,
    Flagged { malicious: u64, suspicious: u64 },
}

struct VtClient {
    agent: Agent,
    base_url: String,
    api_key: String,
    upload_unknown: bool,
    poll_interval: Duration,
}

impl VtClient {
    fn new(options: &ScanOptions) -> Result<Self, InstallerError> {
        let api_key = options
            .api_key
            .clone()
            .filter(|key| !key.trim().is_empty())
            .or_else(|| {
                std::env::var("VIRUSTOTAL_API_KEY")
                    .ok()
                    .filter(|key| !key.trim().is_empty())
            })
            .ok_or_else(|| {
                InstallerError::ScanFailed(
                    "no VirusTotal API key. Paste a free API key in the builder or set VIRUSTOTAL_API_KEY."
                        .into(),
                )
            })?;
        let custom_base = options
            .base_url
            .clone()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| {
                std::env::var("KRAT_VIRUSTOTAL_BASE_URL")
                    .ok()
                    .filter(|value| !value.trim().is_empty())
            });
        let base_url = normalize_base_url(custom_base.as_deref())?;
        let config = Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .build();
        let agent = Agent::new_with_config(config);
        Ok(Self {
            agent,
            base_url,
            api_key: api_key.trim().to_string(),
            upload_unknown: options.upload_unknown,
            poll_interval: Duration::from_millis(options.poll_interval_ms),
        })
    }

    fn lookup(
        &self,
        sha256: &str,
        source: &std::path::Path,
        size: u64,
    ) -> Result<Verdict, InstallerError> {
        let url = format!("{}/api/v3/files/{sha256}", self.base_url);
        match self
            .agent
            .get(&url)
            .header("x-apikey", &self.api_key)
            .call()
        {
            Ok(mut response) => {
                let body: Value = response.body_mut().read_json().map_err(|err| {
                    InstallerError::ScanFailed(format!("VirusTotal returned invalid JSON: {err}"))
                })?;
                let stats = body
                    .pointer("/data/attributes/last_analysis_stats")
                    .ok_or_else(|| {
                        InstallerError::ScanFailed(
                            "VirusTotal response has no analysis stats".into(),
                        )
                    })?;
                Ok(verdict_from_stats(stats))
            }
            Err(ureq::Error::StatusCode(404)) => {
                if self.upload_unknown && size > 0 && size <= VT_MAX_UPLOAD_BYTES {
                    self.upload_and_analyze(source, sha256)
                } else {
                    Ok(Verdict::Unknown)
                }
            }
            Err(err) => Err(map_http_error(err)),
        }
    }

    fn upload_and_analyze(
        &self,
        source: &std::path::Path,
        sha256: &str,
    ) -> Result<Verdict, InstallerError> {
        let bytes = fs::read(source).map_err(|err| {
            InstallerError::ScanFailed(format!(
                "could not read {} for upload: {err}",
                source.display()
            ))
        })?;
        if sha256_hex(&bytes) != sha256 {
            return Err(InstallerError::ScanFailed(
                "file changed while it was being scanned".into(),
            ));
        }
        if bytes.len() as u64 > VT_MAX_UPLOAD_BYTES {
            return Ok(Verdict::Unknown);
        }
        let boundary = "----KratVtBoundary7MA4YWxkTrZu0gW";
        let filename = source
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "file.bin".to_string())
            .replace(['"', '\r', '\n'], "_");
        let mut body = Vec::with_capacity(bytes.len() + 512);
        let header = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        );
        body.extend_from_slice(header.as_bytes());
        body.extend_from_slice(&bytes);
        let footer = format!("\r\n--{boundary}--\r\n");
        body.extend_from_slice(footer.as_bytes());
        let url = format!("{}/api/v3/files", self.base_url);
        let mut response = self
            .agent
            .post(&url)
            .header("x-apikey", &self.api_key)
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .send(&body[..])
            .map_err(map_http_error)?;
        let payload: Value = response.body_mut().read_json().map_err(|err| {
            InstallerError::ScanFailed(format!("VirusTotal upload returned invalid JSON: {err}"))
        })?;
        let analysis_id = payload
            .pointer("/data/id")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                InstallerError::ScanFailed("VirusTotal upload returned no analysis id".into())
            })?;
        if !analysis_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(InstallerError::ScanFailed(
                "VirusTotal returned a malformed analysis id".into(),
            ));
        }
        self.poll_analysis(analysis_id)
    }

    fn poll_analysis(&self, analysis_id: &str) -> Result<Verdict, InstallerError> {
        let url = format!("{}/api/v3/analyses/{analysis_id}", self.base_url);
        for attempt in 0..8 {
            if attempt > 0 && !self.poll_interval.is_zero() {
                std::thread::sleep(self.poll_interval);
            }
            let mut response = self
                .agent
                .get(&url)
                .header("x-apikey", &self.api_key)
                .call()
                .map_err(map_http_error)?;
            let body: Value = response.body_mut().read_json().map_err(|err| {
                InstallerError::ScanFailed(format!(
                    "VirusTotal analysis returned invalid JSON: {err}"
                ))
            })?;
            let status = body
                .pointer("/data/attributes/status")
                .and_then(Value::as_str)
                .unwrap_or("");
            match status {
                "completed" => {
                    if let Some(stats) = body.pointer("/data/attributes/stats") {
                        return Ok(verdict_from_stats(stats));
                    }
                    return Ok(Verdict::Unknown);
                }
                "queued" | "in-progress" => continue,
                "failure" | "error" | "cancelled" | "timeout" => {
                    return Err(InstallerError::ScanFailed(format!(
                        "VirusTotal analysis failed with status '{status}'"
                    )))
                }
                _ => continue,
            }
        }
        Ok(Verdict::Unknown)
    }
}

fn verdict_from_stats(stats: &Value) -> Verdict {
    let malicious = stats.get("malicious").and_then(Value::as_u64).unwrap_or(0);
    let suspicious = stats.get("suspicious").and_then(Value::as_u64).unwrap_or(0);
    if malicious > 0 || suspicious > 0 {
        Verdict::Flagged {
            malicious,
            suspicious,
        }
    } else {
        Verdict::Clean
    }
}

fn map_http_error(err: ureq::Error) -> InstallerError {
    match err {
        ureq::Error::StatusCode(401) | ureq::Error::StatusCode(403) => InstallerError::ScanFailed(
            "VirusTotal rejected the API key (HTTP 401/403); check the key and try again".into(),
        ),
        ureq::Error::StatusCode(429) => InstallerError::ScanFailed(
            "VirusTotal free API rate limit reached (HTTP 429); wait a minute and retry".into(),
        ),
        other => InstallerError::ScanFailed(format!("VirusTotal request failed: {other}")),
    }
}

fn normalize_base_url(custom: Option<&str>) -> Result<String, InstallerError> {
    let raw = custom
        .unwrap_or(VT_DEFAULT_BASE_URL)
        .trim()
        .trim_end_matches('/');
    if raw.is_empty() {
        return Err(InstallerError::ScanFailed(
            "VirusTotal base URL is empty".into(),
        ));
    }
    if let Some(rest) = raw.strip_prefix("https://") {
        let host = rest.split('/').next().unwrap_or("");
        if host.is_empty() || raw.chars().any(|c| c.is_whitespace()) {
            return Err(InstallerError::ScanFailed(
                "VirusTotal base URL is invalid".into(),
            ));
        }
        return Ok(raw.to_string());
    }
    if let Some(rest) = raw.strip_prefix("http://") {
        let host_port = rest.split('/').next().unwrap_or("");
        let host = host_port.split(':').next().unwrap_or("");
        if matches!(host, "127.0.0.1" | "localhost" | "[::1]") {
            return Ok(raw.to_string());
        }
    }
    Err(InstallerError::ScanFailed(
        "VirusTotal base URL must use https:// (plain http is allowed only for localhost tests)"
            .into(),
    ))
}

/// Scan selected files through VirusTotal's free API before building.
/// Hash lookups are used first; unknown files are uploaded only when
/// `upload_unknown` is enabled and the file is at most 32 MiB.
pub fn scan_files(
    files: &[ScanFile],
    options: &ScanOptions,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<Option<ScanSummary>, InstallerError> {
    if !options.enabled {
        return Ok(None);
    }
    let client = VtClient::new(options)?;
    let total_files = files.len();
    let total_bytes: u64 = files
        .iter()
        .filter_map(|file| fs::metadata(&file.source_path).ok().map(|m| m.len()))
        .sum();
    let started = Instant::now();
    let mut summary = ScanSummary {
        provider: "VirusTotal".into(),
        scanned_at_unix: now_unix(),
        ..ScanSummary::default()
    };
    let mut bytes_done = 0u64;
    let mut cache: HashMap<String, Verdict> = HashMap::new();
    let mut blocked: Vec<String> = Vec::new();

    for (index, file) in files.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(InstallerError::Cancelled);
        }
        let (hash, size) = sha256_file(&file.source_path).map_err(|err| {
            InstallerError::ScanFailed(format!(
                "could not read {} for scanning: {err}",
                file.archive_path
            ))
        })?;
        let verdict = if let Some(cached) = cache.get(&hash) {
            cached.clone()
        } else {
            let result = client.lookup(&hash, &file.source_path, size)?;
            cache.insert(hash.clone(), result.clone());
            result
        };
        summary.files_scanned += 1;
        match verdict {
            Verdict::Clean => summary.clean += 1,
            Verdict::Unknown => {
                summary.unknown += 1;
                summary.warnings.push(format!(
                    "{}: not found in VirusTotal{}",
                    file.archive_path,
                    if client.upload_unknown && size > VT_MAX_UPLOAD_BYTES {
                        " (larger than the 32 MiB upload limit)"
                    } else if !client.upload_unknown {
                        " (upload unknown files disabled)"
                    } else {
                        ""
                    }
                ));
            }
            Verdict::Flagged {
                malicious,
                suspicious,
            } => {
                summary.malicious = summary.malicious.saturating_add(malicious as u32);
                summary.suspicious = summary.suspicious.saturating_add(suspicious as u32);
                blocked.push(format!(
                    "{} ({malicious} malicious, {suspicious} suspicious detections)",
                    file.archive_path
                ));
            }
        }
        bytes_done = bytes_done.saturating_add(size);
        emit_progress(
            progress,
            "installer",
            "Scanning with VirusTotal",
            bytes_done,
            total_bytes,
            Some(&file.archive_path),
            (index + 1) as u32,
            total_files as u32,
            started.elapsed(),
        );
    }

    if !blocked.is_empty() {
        return Err(InstallerError::ScanBlocked(blocked.join("; ")));
    }
    Ok(Some(summary))
}
