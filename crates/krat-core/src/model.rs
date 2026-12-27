use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::error::{KratError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ConflictPolicy {
    #[default]
    Overwrite,
    Skip,
    Rename,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Zip,
    #[serde(rename = "7z")]
    SevenZip,
    Rar,
    Kgb,
    Zpaq,
    Lha,
    Arj,
    Zoo,
    Arc,
    Pak,
    Cab,
}

impl Format {
    pub const ALL: [Format; 11] = [
        Format::Zip,
        Format::SevenZip,
        Format::Rar,
        Format::Kgb,
        Format::Zpaq,
        Format::Lha,
        Format::Arj,
        Format::Zoo,
        Format::Arc,
        Format::Pak,
        Format::Cab,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Format::Zip => "ZIP",
            Format::SevenZip => "7z",
            Format::Rar => "RAR",
            Format::Kgb => "KGB",
            Format::Zpaq => "ZPAQ",
            Format::Lha => "LHA/LZH",
            Format::Arj => "ARJ",
            Format::Zoo => "ZOO",
            Format::Arc => "ARC",
            Format::Pak => "PAK",
            Format::Cab => "CAB",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Zip => "zip",
            Format::SevenZip => "7z",
            Format::Rar => "rar",
            Format::Kgb => "kgb",
            Format::Zpaq => "zpaq",
            Format::Lha => "lha",
            Format::Arj => "arj",
            Format::Zoo => "zoo",
            Format::Arc => "arc",
            Format::Pak => "pak",
            Format::Cab => "cab",
        }
    }

    pub fn can_create(self) -> bool {
        !matches!(
            self,
            Format::Rar
                | Format::Lha
                | Format::Arj
                | Format::Zoo
                | Format::Arc
                | Format::Pak
                | Format::Cab
        )
    }

    pub fn from_extension(ext: &str) -> Option<Format> {
        match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
            "zip" => Some(Format::Zip),
            "7z" => Some(Format::SevenZip),
            "rar" => Some(Format::Rar),
            "kgb" => Some(Format::Kgb),
            "zpaq" => Some(Format::Zpaq),
            "lha" | "lzh" => Some(Format::Lha),
            "arj" => Some(Format::Arj),
            "zoo" => Some(Format::Zoo),
            "arc" => Some(Format::Arc),
            "pak" => Some(Format::Pak),
            "cab" => Some(Format::Cab),
            _ => None,
        }
    }

    pub fn from_path(path: &Path) -> Option<Format> {
        path.extension()
            .and_then(|e| e.to_str())
            .and_then(Format::from_extension)
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Preset {
    Compatible,
    Balanced,
    Extreme,
    LegacyKgb,
}

impl Preset {
    pub const ALL: [Preset; 4] = [
        Preset::Compatible,
        Preset::Balanced,
        Preset::Extreme,
        Preset::LegacyKgb,
    ];

    pub fn format(self) -> Format {
        match self {
            Preset::Compatible => Format::Zip,
            Preset::Balanced => Format::SevenZip,
            Preset::Extreme => Format::Zpaq,
            Preset::LegacyKgb => Format::Kgb,
        }
    }

    pub fn from_format(format: Format) -> Preset {
        match format {
            Format::Zip => Preset::Compatible,
            Format::SevenZip => Preset::Balanced,
            Format::Kgb => Preset::LegacyKgb,
            // RAR keeps its historical Extreme preset. The other legacy read-only
            // formats (LHA/LZH, ARJ, ZOO, ARC/PAK, CAB) map to Compatible, the
            // non-destructive default, because Krat never creates or updates them.
            Format::Zpaq | Format::Rar => Preset::Extreme,
            Format::Lha | Format::Arj | Format::Zoo | Format::Arc | Format::Pak | Format::Cab => {
                Preset::Compatible
            }
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Preset::Compatible => "compatible",
            Preset::Balanced => "balanced",
            Preset::Extreme => "extreme",
            Preset::LegacyKgb => "legacy-kgb",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Preset::Compatible => "Compatible",
            Preset::Balanced => "Balanced",
            Preset::Extreme => "Extreme",
            Preset::LegacyKgb => "Legacy KGB",
        }
    }

    pub fn tagline(self) -> &'static str {
        match self {
            Preset::Compatible => "ZIP · Deflate · opens anywhere",
            Preset::Balanced => "7z · solid LZMA2 · the everyday sweet spot",
            Preset::Extreme => "ZPAQ · context mixing · slow but tiny",
            Preset::LegacyKgb => "KGB · PAQ6 lineage · symmetric RAM cost",
        }
    }

    pub fn default_level(self) -> u8 {
        match self {
            Preset::Compatible => 6,
            Preset::Balanced => 6,
            Preset::Extreme => 3,
            Preset::LegacyKgb => 3,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntryMeta {
    pub path: String,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compressed_size: Option<u64>,
    #[serde(default)]
    pub is_dir: bool,
    #[serde(default)]
    pub is_symlink: bool,
    #[serde(default)]
    pub encrypted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crc32: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
    #[serde(default = "default_true")]
    pub supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsupported_reason: Option<String>,
}

fn default_true() -> bool {
    true
}

impl EntryMeta {
    pub fn file(path: impl Into<String>, size: u64) -> Self {
        Self {
            path: path.into(),
            size,
            compressed_size: None,
            is_dir: false,
            is_symlink: false,
            encrypted: false,
            crc32: None,
            method: None,
            modified: None,
            supported: true,
            unsupported_reason: None,
        }
    }

    pub fn dir(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            size: 0,
            compressed_size: None,
            is_dir: true,
            is_symlink: false,
            encrypted: false,
            crc32: None,
            method: None,
            modified: None,
            supported: true,
            unsupported_reason: None,
        }
    }

    pub fn mark_unsupported(mut self, reason: impl Into<String>) -> Self {
        self.supported = false;
        self.unsupported_reason = Some(reason.into());
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveInfo {
    pub format: Format,
    pub format_label: String,
    pub path: String,
    pub archive_size: u64,
    pub entries: Vec<EntryMeta>,
    pub total_size: u64,
    pub total_compressed: Option<u64>,
    pub encrypted: bool,
    pub solid: bool,
    pub comment: Option<String>,
    pub warnings: Vec<String>,
}

impl ArchiveInfo {
    pub fn files(&self) -> impl Iterator<Item = &EntryMeta> {
        self.entries.iter().filter(|e| !e.is_dir)
    }

    pub fn file_count(&self) -> usize {
        self.entries.iter().filter(|e| !e.is_dir).count()
    }

    pub fn unsupported(&self) -> Vec<&EntryMeta> {
        self.entries.iter().filter(|e| !e.supported).collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Progress {
    pub kind: String,
    pub stage: String,
    pub current_path: Option<String>,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub files_done: u32,
    pub files_total: u32,
    pub throughput_bps: f64,
    pub eta_secs: Option<f64>,
    pub elapsed_secs: f64,
    pub message: Option<String>,
}

impl Progress {
    pub fn fraction(&self) -> f64 {
        if self.bytes_total == 0 {
            0.0
        } else {
            (self.bytes_done as f64 / self.bytes_total as f64).clamp(0.0, 1.0)
        }
    }
}

#[derive(Clone, Default)]
pub struct ProgressSink(Option<Arc<dyn Fn(Progress) + Send + Sync>>);

impl ProgressSink {
    pub fn new<F>(f: F) -> Self
    where
        F: Fn(Progress) + Send + Sync + 'static,
    {
        Self(Some(Arc::new(f)))
    }

    pub fn none() -> Self {
        Self(None)
    }

    pub fn emit(&self, progress: Progress) {
        if let Some(f) = &self.0 {
            f(progress);
        }
    }

    pub fn is_active(&self) -> bool {
        self.0.is_some()
    }
}

impl fmt::Debug for ProgressSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProgressSink")
            .field("active", &self.0.is_some())
            .finish()
    }
}

#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub fn reset(&self) {
        self.0.store(false, Ordering::SeqCst);
    }

    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(KratError::Cancelled)
        } else {
            Ok(())
        }
    }
}

struct ReporterInner {
    start: Instant,
    last_emit: Instant,
    bytes: u64,
    files: u32,
    stage: String,
    current: Option<String>,
    message: Option<String>,
}

#[derive(Clone)]
pub struct ProgressReporter {
    kind: &'static str,
    sink: ProgressSink,
    total_bytes: u64,
    total_files: u32,
    inner: Arc<Mutex<ReporterInner>>,
}

impl ProgressReporter {
    pub fn new(kind: &'static str, total_bytes: u64, total_files: u32, sink: ProgressSink) -> Self {
        let now = Instant::now();
        Self {
            kind,
            sink,
            total_bytes,
            total_files,
            inner: Arc::new(Mutex::new(ReporterInner {
                start: now,
                last_emit: now - Duration::from_secs(1),
                bytes: 0,
                files: 0,
                stage: "Working".into(),
                current: None,
                message: None,
            })),
        }
    }

    pub fn set_stage(&self, stage: &str) {
        self.update(
            |i| {
                i.stage = stage.to_string();
                i.message = None;
            },
            true,
        );
    }

    pub fn set_message(&self, stage: &str, message: &str) {
        self.update(
            |i| {
                i.stage = stage.to_string();
                i.message = Some(message.to_string());
            },
            true,
        );
    }

    pub fn set_bytes(&self, bytes: u64, current: Option<&str>) {
        self.update(
            |i| {
                i.bytes = bytes;
                if let Some(path) = current {
                    i.current = Some(path.to_string());
                }
            },
            false,
        );
    }

    pub fn add_bytes(&self, delta: u64, current: Option<&str>) {
        self.update(
            |i| {
                i.bytes = i.bytes.saturating_add(delta);
                if let Some(path) = current {
                    i.current = Some(path.to_string());
                }
            },
            false,
        );
    }

    pub fn set_files(&self, files: u32) {
        self.update(|i| i.files = files, false);
    }

    pub fn add_file(&self) {
        self.update(|i| i.files = i.files.saturating_add(1), false);
    }

    pub fn finish(&self, stage: &str) {
        self.update(
            |i| {
                i.stage = stage.to_string();
                i.bytes = self.total_bytes;
                i.files = self.total_files;
            },
            true,
        );
    }

    pub fn force_emit(&self) {
        self.update(|_| {}, true);
    }

    fn update<F: FnOnce(&mut ReporterInner)>(&self, mutate: F, force: bool) {
        if !self.sink.is_active() {
            return;
        }
        let event = {
            let mut inner = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            mutate(&mut inner);
            let now = Instant::now();
            if !force && now.duration_since(inner.last_emit) < Duration::from_millis(80) {
                return;
            }
            inner.last_emit = now;
            let elapsed = now.duration_since(inner.start).as_secs_f64();
            let throughput = if elapsed > 0.001 {
                inner.bytes as f64 / elapsed
            } else {
                0.0
            };
            let eta = if throughput > 1.0 && inner.bytes < self.total_bytes {
                Some((self.total_bytes - inner.bytes) as f64 / throughput)
            } else {
                None
            };
            Progress {
                kind: self.kind.to_string(),
                stage: inner.stage.clone(),
                current_path: inner.current.clone(),
                bytes_done: inner.bytes,
                bytes_total: self.total_bytes,
                files_done: inner.files,
                files_total: self.total_files,
                throughput_bps: throughput,
                eta_secs: eta,
                elapsed_secs: elapsed,
                message: inner.message.clone(),
            }
        };
        self.sink.emit(event);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecurityLimits {
    pub max_total_bytes: u64,
    pub max_entry_bytes: u64,
    pub max_entries: usize,
    pub max_compression_ratio: u64,
    pub ratio_grace_bytes: u64,
    pub allow_symlinks: bool,
}

impl Default for SecurityLimits {
    fn default() -> Self {
        Self {
            max_total_bytes: 64 * 1024 * 1024 * 1024,
            max_entry_bytes: 32 * 1024 * 1024 * 1024,
            max_entries: 250_000,
            max_compression_ratio: 400,
            ratio_grace_bytes: 16 * 1024 * 1024,
            allow_symlinks: false,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct OpenOptions {
    pub password: Option<String>,
    pub limits: SecurityLimits,
}

impl OpenOptions {
    pub fn with_password(password: Option<String>) -> Self {
        Self {
            password,
            limits: SecurityLimits::default(),
        }
    }

    pub fn password(&self) -> Option<&str> {
        self.password.as_deref().filter(|p| !p.is_empty())
    }
}

#[derive(Debug, Clone)]
pub struct ExtractOptions {
    pub dest: PathBuf,
    pub selection: Option<Vec<String>>,
    pub overwrite: bool,
    pub conflict: ConflictPolicy,
    pub limits: SecurityLimits,
}

impl ExtractOptions {
    pub fn new(dest: impl Into<PathBuf>) -> Self {
        Self {
            dest: dest.into(),
            selection: None,
            overwrite: true,
            conflict: ConflictPolicy::default(),
            limits: SecurityLimits::default(),
        }
    }

    pub fn effective_conflict(&self) -> ConflictPolicy {
        if !self.overwrite && self.conflict == ConflictPolicy::Overwrite {
            ConflictPolicy::Skip
        } else {
            self.conflict
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractReport {
    pub format: Format,
    pub dest: String,
    pub files_extracted: u32,
    pub dirs_created: u32,
    pub bytes_written: u64,
    pub entries_skipped: u32,
    pub elapsed_ms: u64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestReport {
    pub format: Format,
    pub ok: bool,
    pub files_checked: u32,
    pub bytes_verified: u64,
    pub failures: Vec<String>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateOptions {
    pub sources: Vec<PathBuf>,
    pub destination: PathBuf,
    pub format: Format,
    pub preset: Preset,
    pub level: Option<u8>,
    pub password: Option<String>,
}

impl CreateOptions {
    pub fn new(sources: Vec<PathBuf>, destination: impl Into<PathBuf>, format: Format) -> Self {
        Self {
            sources,
            destination: destination.into(),
            format,
            preset: Preset::from_format(format),
            level: None,
            password: None,
        }
    }

    pub fn effective_level(&self) -> u8 {
        self.level.unwrap_or_else(|| self.preset.default_level())
    }

    pub fn effective_password(&self) -> Option<&str> {
        self.password.as_deref().filter(|p| !p.is_empty())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateReport {
    pub format: Format,
    pub destination: String,
    pub files: u32,
    pub dirs: u32,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub ratio: f64,
    pub elapsed_ms: u64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SourceEntry {
    pub source_path: PathBuf,
    pub archive_path: String,
    pub is_dir: bool,
    pub size: u64,
}

#[derive(Debug, Clone, Default)]
pub struct SourceCollection {
    pub entries: Vec<SourceEntry>,
    pub total_bytes: u64,
    pub file_count: u32,
    pub dir_count: u32,
    pub skipped: Vec<String>,
}

fn source_root_name(path: &Path) -> Result<String> {
    let raw_name = path.file_name().and_then(|s| s.to_str());
    let name = match raw_name {
        Some(name) if !name.is_empty() && name != "." && name != ".." => name.to_string(),
        _ => {
            let canonical = std::fs::canonicalize(path)?;
            canonical
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| "archive".to_string())
        }
    };
    Ok(name.replace('\\', "/"))
}

pub fn collect_sources(sources: &[PathBuf], destination: &Path) -> Result<SourceCollection> {
    if sources.is_empty() {
        return Err(KratError::Other(
            "no input files or folders were provided".into(),
        ));
    }
    let dest_abs = std::path::absolute(destination).ok();
    let mut collection = SourceCollection::default();
    let mut seen = HashSet::new();

    for source in sources {
        let metadata = std::fs::metadata(source).map_err(|e| {
            KratError::Io(std::io::Error::new(
                e.kind(),
                format!("cannot read source {}: {e}", source.display()),
            ))
        })?;
        let abs = std::path::absolute(source)?;
        let base_name = source_root_name(source)?;
        if base_name.is_empty() || base_name == "." || base_name == ".." {
            return Err(KratError::Other(format!(
                "cannot derive an archive name from {}",
                source.display()
            )));
        }
        let archive_root = if metadata.is_dir() {
            format!("{base_name}/")
        } else {
            base_name.clone()
        };
        if !seen.insert(archive_root.clone()) {
            return Err(KratError::Other(format!(
                "two sources map to the same archive path '{archive_root}'"
            )));
        }

        if metadata.is_file() {
            collection.entries.push(SourceEntry {
                source_path: abs,
                archive_path: base_name,
                is_dir: false,
                size: metadata.len(),
            });
            collection.file_count += 1;
            collection.total_bytes = collection.total_bytes.saturating_add(metadata.len());
            continue;
        }

        collection.entries.push(SourceEntry {
            source_path: abs.clone(),
            archive_path: archive_root,
            is_dir: true,
            size: 0,
        });
        collection.dir_count += 1;

        for walked in WalkDir::new(&abs).follow_links(false).into_iter().skip(1) {
            let entry = walked.map_err(|e| {
                KratError::Io(std::io::Error::other(format!(
                    "walking {} failed: {e}",
                    source.display()
                )))
            })?;
            let path = entry.path();
            let rel = path.strip_prefix(&abs).map_err(|e| {
                KratError::Other(format!("failed to relativize {}: {e}", path.display()))
            })?;
            let rel_parts: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .collect();
            if rel_parts
                .iter()
                .any(|p| p.is_empty() || p == "." || p == "..")
            {
                return Err(KratError::UnsafePath(format!(
                    "source path {} contains unsafe components",
                    path.display()
                )));
            }
            let archive_path = format!("{base_name}/{}", rel_parts.join("/"));
            let file_type = entry.file_type();
            if file_type.is_symlink() {
                collection
                    .skipped
                    .push(format!("{archive_path} (symbolic link skipped)"));
                continue;
            }
            if file_type.is_dir() {
                let archive_dir = format!("{archive_path}/");
                if !seen.insert(archive_dir.clone()) {
                    continue;
                }
                collection.entries.push(SourceEntry {
                    source_path: path.to_path_buf(),
                    archive_path: archive_dir,
                    is_dir: true,
                    size: 0,
                });
                collection.dir_count += 1;
            } else if file_type.is_file() {
                let abs_entry = std::path::absolute(path)?;
                if dest_abs.as_ref().is_some_and(|d| *d == abs_entry) {
                    continue;
                }
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                if !seen.insert(archive_path.clone()) {
                    return Err(KratError::Other(format!(
                        "duplicate archive path '{archive_path}'"
                    )));
                }
                collection.entries.push(SourceEntry {
                    source_path: path.to_path_buf(),
                    archive_path,
                    is_dir: false,
                    size,
                });
                collection.file_count += 1;
                collection.total_bytes = collection.total_bytes.saturating_add(size);
            } else {
                collection
                    .skipped
                    .push(format!("{archive_path} (special file skipped)"));
            }
        }
    }

    collection
        .entries
        .sort_by(|a, b| a.archive_path.cmp(&b.archive_path));
    Ok(collection)
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn system_time_to_unix(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
