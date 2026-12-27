#![forbid(unsafe_code)]

mod updater;

mod finder;

mod installer_cmd;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use krat_core::{
    analyze_paths, CancelToken, ConflictPolicy, CreateOptions, ExtractOptions, Preset, Progress,
    ProgressSink, SecurityLimits,
};
use krat_formats::{create_archive, extract_archive, list_archive, test_archive, zpaq_supported};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Default)]
pub(crate) struct AppState {
    pub(crate) jobs: Mutex<HashMap<String, CancelToken>>,
    pending_request: Mutex<Option<OpenRequest>>,
}

impl AppState {
    pub(crate) fn start_job(&self, job_id: &str) -> CancelToken {
        let token = CancelToken::new();
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.insert(job_id.to_string(), token.clone());
        token
    }

    pub(crate) fn finish_job(&self, job_id: &str) {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.remove(job_id);
    }

    fn cancel_job(&self, job_id: &str) {
        let jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(token) = jobs.get(job_id) {
            token.cancel();
        }
    }

    fn set_pending(&self, request: OpenRequest) {
        let mut slot = self
            .pending_request
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *slot = Some(request);
    }

    fn take_pending(&self) -> Option<OpenRequest> {
        let mut slot = self
            .pending_request
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        slot.take()
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenRequest {
    action: String,
    paths: Vec<String>,
    preset: Option<String>,
}

#[derive(Clone, Serialize)]
struct JobProgressPayload {
    job_id: String,
    #[serde(flatten)]
    progress: Progress,
}

pub(crate) fn progress_sink(app: &AppHandle, job_id: &str) -> ProgressSink {
    let app = app.clone();
    let job = job_id.to_string();
    ProgressSink::new(move |progress: Progress| {
        let payload = JobProgressPayload {
            job_id: job.clone(),
            progress,
        };
        let _ = app.emit("krat://progress", payload);
    })
}

fn parse_preset(id: &str) -> Result<Preset, String> {
    match id {
        "compatible" => Ok(Preset::Compatible),
        "balanced" => Ok(Preset::Balanced),
        "extreme" => Ok(Preset::Extreme),
        "legacy-kgb" | "legacykgb" | "kgb" => Ok(Preset::LegacyKgb),
        other => Err(format!("unknown preset '{other}'")),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Capabilities {
    version: String,
    zpaq: bool,
    rar_creator: bool,
    platform: String,
    arch: String,
    home_dir: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateRequest {
    sources: Vec<String>,
    destination: String,
    preset: String,
    level: Option<u8>,
    password: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExtractRequest {
    archive: String,
    destination: String,
    password: Option<String>,
    selection: Option<Vec<String>>,
    overwrite: Option<bool>,
    conflict: Option<String>,
    allow_symlinks: Option<bool>,
    max_total_mb: Option<u64>,
    max_ratio: Option<u64>,
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.is_empty())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Preferences {
    pub default_destination: Option<String>,
    pub default_preset: Option<String>,
    pub default_conflict: String,
    pub verify_before_extract: bool,
    pub finder_actions: bool,
    pub auto_check_updates: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            default_destination: None,
            default_preset: None,
            default_conflict: "ask".into(),
            verify_before_extract: false,
            finder_actions: true,
            auto_check_updates: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SortPref {
    pub key: String,
    pub dir: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct UiState {
    pub window_width: Option<u32>,
    pub window_height: Option<u32>,
    pub recent_archives: Vec<String>,
    pub last_folder: Option<String>,
    pub browser_sort: Option<SortPref>,
    pub archive_sort: Option<SortPref>,
    pub preferences: Preferences,
}

pub fn sanitize_ui_state(state: &mut UiState) {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for r in &state.recent_archives {
        if r.is_empty() {
            continue;
        }
        if seen.insert(r.clone()) {
            out.push(r.clone());
        }
        if out.len() >= 8 {
            break;
        }
    }
    state.recent_archives = out;
}

pub fn load_ui_state_from(path: &Path) -> UiState {
    let Ok(content) = fs::read_to_string(path) else {
        return UiState::default();
    };
    let mut state: UiState = serde_json::from_str(&content).unwrap_or_default();
    sanitize_ui_state(&mut state);
    state
}

pub fn save_ui_state_to(path: &Path, state: &UiState) -> Result<(), String> {
    let mut state = state.clone();
    sanitize_ui_state(&mut state);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(&state).map_err(|e| e.to_string())?;
    fs::write(&tmp, json).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn get_capabilities() -> Capabilities {
    Capabilities {
        version: env!("CARGO_PKG_VERSION").to_string(),
        zpaq: zpaq_supported(),
        rar_creator: krat_formats::rar_creator_available(),
        platform: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        home_dir: home_dir().to_string_lossy().to_string(),
    }
}

#[tauri::command]
fn load_ui_state(app: AppHandle) -> UiState {
    let path = match app.path().app_config_dir() {
        Ok(d) => d.join("settings.json"),
        Err(_) => return UiState::default(),
    };
    let state = load_ui_state_from(&path);
    if let (Some(w), Some(h)) = (state.window_width, state.window_height) {
        if w >= 640 && h >= 480 {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_size(tauri::LogicalSize::new(w as f64, h as f64));
            }
        }
    }
    state
}

#[tauri::command]
fn save_ui_state(app: AppHandle, state: UiState) -> Result<(), String> {
    let path = app
        .path()
        .app_config_dir()
        .map_err(|e| e.to_string())?
        .join("settings.json");
    save_ui_state_to(&path, &state)
}

#[tauri::command]
async fn pick_files(start_dir: Option<String>) -> Vec<String> {
    let mut dialog = rfd::AsyncFileDialog::new().set_title("Choose files");
    if let Some(dir) = start_dir.filter(|d| Path::new(d).is_dir()) {
        dialog = dialog.set_directory(dir);
    }
    dialog
        .pick_files()
        .await
        .map(|handles| {
            handles
                .into_iter()
                .map(|h| h.path().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default()
}

#[tauri::command]
async fn pick_folder(start_dir: Option<String>) -> Option<String> {
    let mut dialog = rfd::AsyncFileDialog::new().set_title("Choose a folder");
    if let Some(dir) = start_dir.filter(|d| Path::new(d).is_dir()) {
        dialog = dialog.set_directory(dir);
    }
    dialog
        .pick_folder()
        .await
        .map(|h| h.path().to_string_lossy().to_string())
}

#[tauri::command]
async fn pick_archive() -> Option<String> {
    rfd::AsyncFileDialog::new()
        .set_title("Open an archive")
        .add_filter("Archives", &["zip", "7z", "rar", "kgb", "zpaq", "001"])
        .add_filter("Split archive part", &["001"])
        .pick_file()
        .await
        .map(|h| h.path().to_string_lossy().to_string())
}

#[tauri::command]
async fn pick_save(
    default_name: String,
    extension: String,
    start_dir: Option<String>,
) -> Option<String> {
    let ext = extension.trim_start_matches('.').to_string();
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title("Save archive as")
        .set_file_name(&default_name)
        .add_filter(format!("{} archive", ext.to_uppercase()), &[ext.as_str()]);
    if let Some(dir) = start_dir.filter(|d| Path::new(d).is_dir()) {
        dialog = dialog.set_directory(dir);
    }
    dialog
        .save_file()
        .await
        .map(|h| h.path().to_string_lossy().to_string())
}

fn ensure_extension(mut path: PathBuf, extension: &str) -> PathBuf {
    if path.extension().is_none() {
        let name = path
            .file_name()
            .map(|n| format!("{}.{}", n.to_string_lossy(), extension))
            .unwrap_or_else(|| format!("archive.{extension}"));
        path.set_file_name(name);
    }
    path
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DirEntryInfo {
    name: String,
    path: String,
    is_dir: bool,
    is_symlink: bool,
    size: u64,
    modified: Option<i64>,
    kind: String,
    is_archive: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DirListing {
    path: String,
    parent: Option<String>,
    entries: Vec<DirEntryInfo>,
    total_size: u64,
    file_count: usize,
    dir_count: usize,
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

fn is_archive_extension(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some((_, ext)) = lower.rsplit_once('.') else {
        return false;
    };
    if ext == "001" {
        return true;
    }
    if ext.chars().all(|c| c.is_ascii_digit()) && ext.len() >= 3 {
        return ext == "001";
    }
    matches!(ext, "zip" | "7z" | "rar" | "kgb" | "zpaq")
}

fn archive_kind(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    let (_, ext) = lower.rsplit_once('.')?;
    match ext {
        "zip" => Some("ZIP archive"),
        "7z" => Some("7z archive"),
        "rar" => Some("RAR archive"),
        "kgb" => Some("KGB archive"),
        "zpaq" => Some("ZPAQ archive"),
        "001" => Some("Split archive part"),
        _ => None,
    }
}

fn item_kind(name: &str, is_dir: bool, is_symlink: bool) -> String {
    if is_dir {
        if name.to_ascii_lowercase().ends_with(".app") {
            return "Application".into();
        }
        return "Folder".into();
    }
    if is_symlink {
        return "Alias".into();
    }
    if installer_cmd::is_installer_extension(name) {
        return "Krat installer".into();
    }
    if let Some(archive) = archive_kind(name) {
        return archive.into();
    }
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "md" | "markdown" => "Markdown document".into(),
        "txt" | "log" => "Text document".into(),
        "pdf" => "PDF document".into(),
        "doc" | "docx" | "rtf" => "Word document".into(),
        "xls" | "xlsx" | "csv" => "Spreadsheet".into(),
        "png" => "PNG image".into(),
        "jpg" | "jpeg" => "JPEG image".into(),
        "gif" => "GIF image".into(),
        "svg" => "SVG image".into(),
        "webp" => "WebP image".into(),
        "heic" => "HEIC image".into(),
        "rs" => "Rust source".into(),
        "js" | "mjs" | "cjs" => "JavaScript".into(),
        "ts" | "tsx" => "TypeScript".into(),
        "json" => "JSON document".into(),
        "toml" | "yaml" | "yml" => "Configuration".into(),
        "html" | "htm" => "HTML document".into(),
        "css" => "Stylesheet".into(),
        "sh" | "zsh" | "bash" => "Shell script".into(),
        "app" => "Application".into(),
        _ if ext.is_empty() => "File".into(),
        other => format!("{} file", other.to_uppercase()),
    }
}

fn read_directory_impl(path: Option<String>) -> Result<DirListing, String> {
    let raw = match path.filter(|p| !p.trim().is_empty()) {
        Some(value) => PathBuf::from(value.trim()),
        None => home_dir(),
    };
    let absolute = if raw.is_absolute() {
        raw
    } else {
        std::path::absolute(&raw).map_err(|e| format!("Invalid path: {e}"))?
    };
    let meta = fs::metadata(&absolute).map_err(|e| format!("Cannot open folder: {e}"))?;
    if !meta.is_dir() {
        return Err(format!("{} is not a folder", absolute.display()));
    }
    let mut entries = Vec::new();
    let reader = fs::read_dir(&absolute).map_err(|e| format!("Cannot open folder: {e}"))?;
    for entry in reader.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(link_meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        let is_symlink = link_meta.file_type().is_symlink();
        let resolved = if is_symlink {
            fs::metadata(&path).unwrap_or(link_meta.clone())
        } else {
            link_meta.clone()
        };
        let is_dir = resolved.is_dir();
        let is_archive = !is_dir && is_archive_extension(&name);
        let size = if is_dir { 0 } else { resolved.len() };
        let modified = resolved
            .modified()
            .ok()
            .map(krat_core::system_time_to_unix)
            .filter(|t| *t > 0);
        entries.push(DirEntryInfo {
            kind: item_kind(&name, is_dir, is_symlink && !is_dir),
            name,
            path: path.to_string_lossy().to_string(),
            is_dir,
            is_symlink,
            size,
            modified,
            is_archive,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    let file_count = entries.iter().filter(|e| !e.is_dir).count();
    let dir_count = entries.iter().filter(|e| e.is_dir).count();
    let total_size = entries
        .iter()
        .filter(|e| !e.is_dir)
        .map(|e| e.size)
        .sum::<u64>();
    let parent = absolute
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_string_lossy().to_string());
    Ok(DirListing {
        path: absolute.to_string_lossy().to_string(),
        parent,
        entries,
        total_size,
        file_count,
        dir_count,
    })
}

#[tauri::command]
async fn read_directory(path: Option<String>) -> Result<DirListing, String> {
    tauri::async_runtime::spawn_blocking(move || read_directory_impl(path))
        .await
        .map_err(|err| format!("directory task failed: {err}"))?
}

#[tauri::command]
fn install_finder_actions() -> Result<finder::FinderActionsResult, String> {
    let exe = std::env::current_exe().unwrap_or_default();
    finder::install(&exe)
}

#[tauri::command]
fn finder_actions_status() -> finder::FinderStatus {
    finder::status()
}

#[tauri::command]
fn set_finder_actions(enabled: bool) -> Result<finder::FinderStatus, String> {
    if !finder::status().supported {
        return Ok(finder::status());
    }
    if enabled {
        let exe = std::env::current_exe().unwrap_or_default();
        finder::install(&exe)?;
    } else {
        finder::uninstall()?;
    }
    Ok(finder::status())
}

#[tauri::command]
fn take_pending_request(app: AppHandle) -> Option<OpenRequest> {
    app.state::<AppState>().take_pending()
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn queue_request(app: &AppHandle, request: OpenRequest) {
    app.state::<AppState>().set_pending(request.clone());
    let _ = app.emit("krat://request", request);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_focus();
    }
}

fn parse_startup_request() -> Option<OpenRequest> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    parse_startup_args(&args)
}

fn parse_startup_args(args: &[String]) -> Option<OpenRequest> {
    if args.is_empty() {
        return None;
    }
    if args[0] == "--installer" && args.len() >= 2 {
        let path = Path::new(&args[1]);
        if path.is_file() && installer_cmd::is_installer_extension(&args[1]) {
            return Some(OpenRequest {
                action: "installer".into(),
                paths: vec![args[1].clone()],
                preset: None,
            });
        }
    }
    if let Some(value) = args[0].strip_prefix("--installer=") {
        let path = Path::new(value);
        if path.is_file() && installer_cmd::is_installer_extension(value) {
            return Some(OpenRequest {
                action: "installer".into(),
                paths: vec![value.to_string()],
                preset: None,
            });
        }
    }
    if args[0] == "--compress" && args.len() >= 3 {
        let preset = match args[1].as_str() {
            "zip" | "compatible" => "compatible",
            "zpaq" | "extreme" => "extreme",
            "kgb" | "legacy-kgb" => "legacy-kgb",
            "7z" | "balanced" => "balanced",
            _ => return None,
        };
        let paths: Vec<String> = args[2..]
            .iter()
            .filter(|arg| !arg.starts_with("--"))
            .cloned()
            .collect();
        if !paths.is_empty() {
            return Some(OpenRequest {
                action: "compress".into(),
                paths,
                preset: Some(preset.into()),
            });
        }
    }
    if args[0] == "--extract" && args.len() >= 2 {
        return Some(OpenRequest {
            action: "extract".into(),
            paths: vec![args[1].clone()],
            preset: None,
        });
    }
    if !args[0].starts_with('-') {
        let path = Path::new(&args[0]);
        if path.is_file() && installer_cmd::is_installer_extension(&args[0]) {
            return Some(OpenRequest {
                action: "installer".into(),
                paths: vec![args[0].clone()],
                preset: None,
            });
        }
        if path.is_file() && is_archive_extension(&args[0]) {
            return Some(OpenRequest {
                action: "extract".into(),
                paths: vec![args[0].clone()],
                preset: None,
            });
        }
    }
    None
}

#[tauri::command]
async fn analyze_paths_cmd(
    app: AppHandle,
    paths: Vec<String>,
    job_id: String,
) -> Result<krat_core::AnalysisReport, String> {
    let sources: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    if sources.is_empty() {
        return Err("Choose a file or folder first".into());
    }
    let cancel = app.state::<AppState>().start_job(&job_id);
    let sink = progress_sink(&app, &job_id);
    let app_handle = app.clone();
    let job = job_id.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || {
        let options = krat_core::AnalyzeOptions {
            progress: sink,
            cancel,
            ..krat_core::AnalyzeOptions::default()
        };
        analyze_paths(&sources, &options)
    })
    .await;
    app_handle.state::<AppState>().finish_job(&job);
    match joined {
        Ok(Ok(report)) => Ok(report),
        Ok(Err(err)) => Err(err.to_string()),
        Err(err) => Err(format!("analysis task failed: {err}")),
    }
}

#[tauri::command]
async fn create_archive_cmd(
    app: AppHandle,
    request: CreateRequest,
    job_id: String,
) -> Result<krat_core::CreateReport, String> {
    if request.sources.is_empty() {
        return Err("Add at least one file or folder to compress".into());
    }
    let (preset, format) = if request.preset == "rar" {
        if !krat_formats::rar_creator_available() {
            return Err("Creating RAR archives needs the external WinRAR/RAR command-line tool (`rar`). RAR compression is proprietary and Krat does not bundle a RAR encoder; install WinRAR/RAR (or set KRAT_RAR_BIN), or choose ZIP, 7z, KGB or ZPAQ.".into());
        }
        (Preset::Compatible, krat_core::Format::Rar)
    } else {
        let preset = parse_preset(&request.preset)?;
        let format = preset.format();
        if format == krat_core::Format::Zpaq && !zpaq_supported() {
            return Err("Extreme (ZPAQ) is not compiled into this build. Rebuild with `--features zpaq`, or choose Balanced (7z LZMA2).".into());
        }
        (preset, format)
    };
    let destination = ensure_extension(PathBuf::from(&request.destination), format.extension());
    let sources: Vec<PathBuf> = request.sources.into_iter().map(PathBuf::from).collect();
    let mut options = CreateOptions::new(sources, destination, format);
    options.preset = preset;
    if format == krat_core::Format::Rar {
        options.level = Some(request.level.unwrap_or(3).min(5));
    } else if let Some(level) = request.level {
        options.level = Some(level.min(9));
    }
    options.password = non_empty(request.password);

    let cancel = app.state::<AppState>().start_job(&job_id);
    let sink = progress_sink(&app, &job_id);
    let app_handle = app.clone();
    let job = job_id.clone();
    let joined =
        tauri::async_runtime::spawn_blocking(move || create_archive(&options, &sink, &cancel))
            .await;
    app_handle.state::<AppState>().finish_job(&job);
    match joined {
        Ok(Ok(report)) => Ok(report),
        Ok(Err(err)) => Err(err.to_string()),
        Err(err) => Err(format!("compression task failed: {err}")),
    }
}

#[tauri::command]
async fn list_archive_cmd(
    path: String,
    password: Option<String>,
) -> Result<krat_core::ArchiveInfo, String> {
    let path = PathBuf::from(path);
    let password = non_empty(password);
    tauri::async_runtime::spawn_blocking(move || list_archive(&path, password))
        .await
        .map_err(|err| format!("listing task failed: {err}"))?
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn test_archive_cmd(
    app: AppHandle,
    path: String,
    password: Option<String>,
    job_id: String,
) -> Result<krat_core::TestReport, String> {
    let path = PathBuf::from(path);
    let password = non_empty(password);
    let cancel = app.state::<AppState>().start_job(&job_id);
    let sink = progress_sink(&app, &job_id);
    let app_handle = app.clone();
    let job = job_id.clone();
    let joined =
        tauri::async_runtime::spawn_blocking(move || test_archive(&path, password, &sink, &cancel))
            .await;
    app_handle.state::<AppState>().finish_job(&job);
    match joined {
        Ok(Ok(report)) => Ok(report),
        Ok(Err(err)) => Err(err.to_string()),
        Err(err) => Err(format!("verification task failed: {err}")),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictSummary {
    pub count: usize,
    pub total_files: usize,
    pub sample: Vec<String>,
}

#[tauri::command]
fn check_conflicts_cmd(
    archive: String,
    destination: String,
    password: Option<String>,
    selection: Option<Vec<String>>,
) -> Result<ConflictSummary, String> {
    if archive.is_empty() {
        return Err("Open an archive first".into());
    }
    if destination.is_empty() {
        return Err("Choose an output folder".into());
    }
    let opts = krat_core::OpenOptions::with_password(non_empty(password));
    let reader =
        krat_formats::open_archive(Path::new(&archive), opts).map_err(|e| e.to_string())?;
    let info = reader.info();
    let sel = selection.filter(|s| !s.is_empty());
    let mut count = 0usize;
    let mut total = 0usize;
    let mut sample = Vec::new();
    for entry in &info.entries {
        if entry.is_dir {
            continue;
        }
        if let Some(s) = &sel {
            if !s.contains(&entry.path) {
                continue;
            }
        }
        total += 1;
        let rel = krat_core::sanitize_entry_path(&entry.path).map_err(|e| e.to_string())?;
        let target = Path::new(&destination).join(&rel);
        if fs::symlink_metadata(&target).is_ok() {
            count += 1;
            if sample.len() < 5 {
                sample.push(rel.to_string_lossy().to_string());
            }
        }
    }
    Ok(ConflictSummary {
        count,
        total_files: total,
        sample,
    })
}

#[tauri::command]
async fn extract_archive_cmd(
    app: AppHandle,
    request: ExtractRequest,
    job_id: String,
) -> Result<krat_core::ExtractReport, String> {
    if request.archive.is_empty() {
        return Err("Open an archive first".into());
    }
    if request.destination.is_empty() {
        return Err("Choose an output folder".into());
    }
    let mut limits = SecurityLimits::default();
    if let Some(mb) = request.max_total_mb {
        if mb > 0 {
            limits.max_total_bytes = mb.saturating_mul(1024 * 1024);
        }
    }
    if let Some(ratio) = request.max_ratio {
        limits.max_compression_ratio = ratio;
    }
    limits.allow_symlinks = request.allow_symlinks.unwrap_or(false);
    let overwrite = request.overwrite.unwrap_or(true);
    let conflict = match request.conflict.as_deref().unwrap_or("") {
        "skip" => ConflictPolicy::Skip,
        "rename" => ConflictPolicy::Rename,
        "ask" => ConflictPolicy::Overwrite,
        "overwrite" => ConflictPolicy::Overwrite,
        "" => {
            if overwrite {
                ConflictPolicy::Overwrite
            } else {
                ConflictPolicy::Skip
            }
        }
        _ => ConflictPolicy::Overwrite,
    };
    let options = ExtractOptions {
        dest: PathBuf::from(&request.destination),
        selection: request.selection.filter(|s| !s.is_empty()),
        overwrite,
        conflict,
        limits,
    };
    let path = PathBuf::from(&request.archive);
    let password = non_empty(request.password);
    let cancel = app.state::<AppState>().start_job(&job_id);
    let sink = progress_sink(&app, &job_id);
    let app_handle = app.clone();
    let job = job_id.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || {
        extract_archive(&path, password, &options, &sink, &cancel)
    })
    .await;
    app_handle.state::<AppState>().finish_job(&job);
    match joined {
        Ok(Ok(report)) => Ok(report),
        Ok(Err(err)) => Err(err.to_string()),
        Err(err) => Err(format!("extraction task failed: {err}")),
    }
}

#[tauri::command]
async fn preview_entry_cmd(
    path: String,
    entry: String,
    password: Option<String>,
    max_bytes: Option<usize>,
) -> Result<krat_formats::PreviewData, String> {
    let path = PathBuf::from(path);
    let password = non_empty(password);
    let limit = max_bytes.unwrap_or(64 * 1024);
    tauri::async_runtime::spawn_blocking(move || {
        krat_formats::preview_entry(&path, password.as_deref(), &entry, limit)
    })
    .await
    .map_err(|err| format!("preview task failed: {err}"))?
    .map_err(|err| err.to_string())
}

#[tauri::command]
fn rename_file(from: String, new_name: String) -> Result<String, String> {
    let new_name = new_name.trim();
    if new_name.contains('/') || new_name.contains('\\') {
        return Err("Enter a plain file name without folder separators.".into());
    }
    let sanitized = krat_core::sanitize_entry_path(new_name)
        .map_err(|err| format!("Invalid file name: {err}"))?;
    if sanitized.components().count() != 1 || sanitized.as_os_str() != new_name {
        return Err("Enter a plain file name without folder separators.".into());
    }
    let from_path = PathBuf::from(&from);
    if !from_path.exists() {
        return Err(format!("{} was not found", from_path.display()));
    }
    let parent = from_path
        .parent()
        .ok_or_else(|| "extracted file has no parent folder".to_string())?;
    let target = parent.join(new_name);
    if target != from_path && target.exists() {
        return Err(format!("{} already exists", target.display()));
    }
    if target != from_path {
        fs::rename(&from_path, &target).map_err(|e| format!("rename failed: {e}"))?;
    }
    Ok(target.to_string_lossy().to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FileDiagnostic {
    path: String,
    size: u64,
    head_hex: String,
    detected: Option<String>,
    detection_error: Option<String>,
    extension: Option<String>,
    cli_test: String,
    cli_analyze: String,
}

fn shell_quote_arg(path: &str) -> String {
    format!("\"{}\"", path.replace('"', "\\\""))
}

#[tauri::command]
async fn diagnose_file(path: String) -> FileDiagnostic {
    let path_buf = PathBuf::from(&path);
    let size = fs::metadata(&path_buf).map(|m| m.len()).unwrap_or(0);
    let extension = path_buf
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    let quoted = shell_quote_arg(&path);
    let cli_test = format!("krat t {quoted}");
    let cli_analyze = format!("krat analyze {quoted}");
    match krat_core::read_magic(&path_buf) {
        Ok(head) => {
            let head_hex = head
                .iter()
                .take(16)
                .map(|b| format!("{b:02x}"))
                .collect::<Vec<_>>()
                .join(" ");
            match krat_core::detect_magic(&head) {
                Ok(detection) => FileDiagnostic {
                    path: path.clone(),
                    size,
                    head_hex,
                    detected: Some(format!(
                        "{}: {}",
                        detection.format.label(),
                        detection.description
                    )),
                    detection_error: None,
                    extension,
                    cli_test,
                    cli_analyze,
                },
                Err(err) => FileDiagnostic {
                    path: path.clone(),
                    size,
                    head_hex,
                    detected: None,
                    detection_error: Some(err.to_string()),
                    extension,
                    cli_test,
                    cli_analyze,
                },
            }
        }
        Err(err) => FileDiagnostic {
            path: path.clone(),
            size,
            head_hex: String::new(),
            detected: None,
            detection_error: Some(format!("file could not be read: {err}")),
            extension,
            cli_test,
            cli_analyze,
        },
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ResourceEstimate {
    compress_mb: f64,
    extract_mb: f64,
}

#[tauri::command]
fn resource_estimate(format: String, level: Option<u8>) -> Result<ResourceEstimate, String> {
    let format = match format.as_str() {
        "zip" => krat_core::Format::Zip,
        "7z" | "7zip" => krat_core::Format::SevenZip,
        "kgb" => krat_core::Format::Kgb,
        "zpaq" => krat_core::Format::Zpaq,
        "rar" => krat_core::Format::Rar,
        other => return Err(format!("unknown format '{other}'")),
    };
    let (compress_mb, extract_mb) = krat_core::ram_for(format, level.unwrap_or(6));
    Ok(ResourceEstimate {
        compress_mb,
        extract_mb,
    })
}

#[tauri::command]
fn process_memory() -> u64 {
    let pid = sysinfo::Pid::from_u32(std::process::id());
    let Ok(mut system) = sysinfo::System::new() else {
        return 0;
    };
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&[pid]),
        true,
        sysinfo::ProcessRefreshKind::nothing().with_memory(),
    );
    system.process(pid).map(|p| p.memory()).unwrap_or(0)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateRequest {
    archive: String,
    sources: Vec<String>,
    level: Option<u8>,
    preset: Option<String>,
    password: Option<String>,
    allow_symlinks: Option<bool>,
}

#[tauri::command]
async fn update_archive_cmd(
    app: AppHandle,
    request: UpdateRequest,
    job_id: String,
) -> Result<krat_core::CreateReport, String> {
    if request.archive.is_empty() {
        return Err("Open an archive first".into());
    }
    if request.sources.is_empty() {
        return Err("Add at least one file or folder".into());
    }
    let detection = krat_core::sniff(Path::new(&request.archive)).map_err(|e| e.to_string())?;
    if detection.format == krat_core::Format::Rar {
        return Err("RAR archives are read-only".into());
    }
    if detection.format == krat_core::Format::Kgb
        && detection.kgb_flavor != Some(krat_core::KgbFlavor::Krat)
    {
        return Err("Legacy KGB archives are read-only".into());
    }
    let preset = if let Some(p) = request.preset.filter(|p| !p.is_empty()) {
        let pr = parse_preset(&p)?;
        if pr.format() != detection.format {
            return Err("preset format does not match archive format".to_string());
        }
        Some(pr)
    } else {
        None
    };
    let options = krat_formats::UpdateOptions {
        level: request.level.map(|l| l.min(9)),
        preset,
        password: non_empty(request.password),
        allow_symlinks: request.allow_symlinks.unwrap_or(false),
        limits: krat_core::SecurityLimits::default(),
    };
    let archive = PathBuf::from(&request.archive);
    let sources: Vec<PathBuf> = request.sources.into_iter().map(PathBuf::from).collect();
    let cancel = app.state::<AppState>().start_job(&job_id);
    let sink = progress_sink(&app, &job_id);
    let app_handle = app.clone();
    let job = job_id.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || {
        krat_formats::update_archive(&archive, &sources, &options, &sink, &cancel)
    })
    .await;
    app_handle.state::<AppState>().finish_job(&job);
    match joined {
        Ok(Ok(report)) => Ok(report),
        Ok(Err(err)) => Err(err.to_string()),
        Err(err) => Err(format!("update task failed: {err}")),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteRequest {
    archive: String,
    entries: Vec<String>,
    level: Option<u8>,
    preset: Option<String>,
    password: Option<String>,
    allow_symlinks: Option<bool>,
}

#[tauri::command]
async fn delete_entries_cmd(
    app: AppHandle,
    request: DeleteRequest,
    job_id: String,
) -> Result<krat_core::CreateReport, String> {
    if request.archive.is_empty() {
        return Err("Open an archive first".into());
    }
    if request.entries.is_empty() {
        return Err("Select at least one entry to delete".into());
    }
    let detection = krat_core::sniff(Path::new(&request.archive)).map_err(|e| e.to_string())?;
    if detection.format == krat_core::Format::Rar {
        return Err("RAR archives are read-only".into());
    }
    if detection.format == krat_core::Format::Kgb
        && detection.kgb_flavor != Some(krat_core::KgbFlavor::Krat)
    {
        return Err("Legacy KGB archives are read-only".into());
    }
    let preset = if let Some(p) = request.preset.filter(|p| !p.is_empty()) {
        let pr = parse_preset(&p)?;
        if pr.format() != detection.format {
            return Err("preset format does not match archive format".to_string());
        }
        Some(pr)
    } else {
        None
    };
    let options = krat_formats::EditOptions {
        level: request.level.map(|l| l.min(9)),
        preset,
        password: non_empty(request.password),
        allow_symlinks: request.allow_symlinks.unwrap_or(false),
        limits: krat_core::SecurityLimits::default(),
    };
    let archive = PathBuf::from(&request.archive);
    let entries = request.entries;
    let cancel = app.state::<AppState>().start_job(&job_id);
    let sink = progress_sink(&app, &job_id);
    let app_handle = app.clone();
    let job = job_id.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || {
        krat_formats::delete_entries(&archive, &entries, &options, &sink, &cancel)
    })
    .await;
    app_handle.state::<AppState>().finish_job(&job);
    match joined {
        Ok(Ok(report)) => Ok(report),
        Ok(Err(err)) => Err(err.to_string()),
        Err(err) => Err(format!("delete task failed: {err}")),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameRequest {
    archive: String,
    from: String,
    to: String,
    level: Option<u8>,
    preset: Option<String>,
    password: Option<String>,
    allow_symlinks: Option<bool>,
}

#[tauri::command]
async fn rename_entry_cmd(
    app: AppHandle,
    request: RenameRequest,
    job_id: String,
) -> Result<krat_core::CreateReport, String> {
    if request.archive.is_empty() {
        return Err("Open an archive first".into());
    }
    if request.from.is_empty() || request.to.is_empty() {
        return Err("Both the current and new names are required".into());
    }
    let detection = krat_core::sniff(Path::new(&request.archive)).map_err(|e| e.to_string())?;
    if detection.format == krat_core::Format::Rar {
        return Err("RAR archives are read-only".into());
    }
    if detection.format == krat_core::Format::Kgb
        && detection.kgb_flavor != Some(krat_core::KgbFlavor::Krat)
    {
        return Err("Legacy KGB archives are read-only".into());
    }
    let preset = if let Some(p) = request.preset.filter(|p| !p.is_empty()) {
        let pr = parse_preset(&p)?;
        if pr.format() != detection.format {
            return Err("preset format does not match archive format".to_string());
        }
        Some(pr)
    } else {
        None
    };
    let options = krat_formats::EditOptions {
        level: request.level.map(|l| l.min(9)),
        preset,
        password: non_empty(request.password),
        allow_symlinks: request.allow_symlinks.unwrap_or(false),
        limits: krat_core::SecurityLimits::default(),
    };
    let archive = PathBuf::from(&request.archive);
    let from = request.from;
    let to = request.to;
    let cancel = app.state::<AppState>().start_job(&job_id);
    let sink = progress_sink(&app, &job_id);
    let app_handle = app.clone();
    let job = job_id.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || {
        krat_formats::rename_entry(&archive, &from, &to, &options, &sink, &cancel)
    })
    .await;
    app_handle.state::<AppState>().finish_job(&job);
    match joined {
        Ok(Ok(report)) => Ok(report),
        Ok(Err(err)) => Err(err.to_string()),
        Err(err) => Err(format!("rename task failed: {err}")),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConvertRequest {
    source: String,
    destination: String,
    format: Option<String>,
    preset: Option<String>,
    level: Option<u8>,
    source_password: Option<String>,
    dest_password: Option<String>,
    allow_symlinks: Option<bool>,
}

#[tauri::command]
async fn convert_archive_cmd(
    app: AppHandle,
    request: ConvertRequest,
    job_id: String,
) -> Result<krat_core::CreateReport, String> {
    if request.source.is_empty() || request.destination.is_empty() {
        return Err("Choose a source archive and a destination file".into());
    }
    let dest_format = match request.format.as_deref().filter(|f| !f.is_empty()) {
        Some("zip") => Some(krat_core::Format::Zip),
        Some("7z") | Some("7zip") => Some(krat_core::Format::SevenZip),
        Some("kgb") => Some(krat_core::Format::Kgb),
        Some("zpaq") => Some(krat_core::Format::Zpaq),
        Some("rar") => return Err("RAR creation is not supported".into()),
        Some(other) => return Err(format!("unknown destination format '{other}'")),
        None => krat_core::Format::from_path(Path::new(&request.destination)),
    };
    let preset = if let Some(p) = request.preset.filter(|p| !p.is_empty()) {
        let pr = parse_preset(&p)?;
        if let Some(fmt) = dest_format {
            if pr.format() != fmt {
                return Err("preset format does not match destination format".to_string());
            }
        }
        Some(pr)
    } else {
        None
    };
    let options = krat_formats::ConvertOptions {
        source_password: non_empty(request.source_password),
        dest_password: non_empty(request.dest_password),
        format: dest_format,
        preset,
        level: request.level.map(|l| l.min(9)),
        allow_symlinks: request.allow_symlinks.unwrap_or(false),
        limits: krat_core::SecurityLimits::default(),
    };
    let source = PathBuf::from(&request.source);
    let destination = PathBuf::from(&request.destination);
    let cancel = app.state::<AppState>().start_job(&job_id);
    let sink = progress_sink(&app, &job_id);
    let app_handle = app.clone();
    let job = job_id.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || {
        krat_formats::convert_archive(&source, &destination, &options, &sink, &cancel)
    })
    .await;
    app_handle.state::<AppState>().finish_job(&job);
    match joined {
        Ok(Ok(report)) => Ok(report),
        Ok(Err(err)) => Err(err.to_string()),
        Err(err) => Err(format!("convert task failed: {err}")),
    }
}

#[tauri::command]
fn cancel_job(app: AppHandle, job_id: String) {
    app.state::<AppState>().cancel_job(&job_id);
}

#[tauri::command]
fn reveal_path(path: String) -> Result<(), String> {
    let target = PathBuf::from(&path);
    if !target.exists() {
        return Err(format!("{path} does not exist"));
    }
    #[cfg(target_os = "macos")]
    {
        let mut command = std::process::Command::new("open");
        if target.is_dir() {
            command.arg(&target);
        } else {
            command.arg("-R").arg(&target);
        }
        command
            .spawn()
            .map_err(|e| format!("could not open Finder: {e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        let mut command = std::process::Command::new("explorer");
        if target.is_dir() {
            command.arg(&target);
        } else {
            command.arg(format!("/select,{}", target.display()));
        }
        command
            .spawn()
            .map_err(|e| format!("could not open Explorer: {e}"))?;
        return Ok(());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let folder = if target.is_dir() {
            target.clone()
        } else {
            target
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or(target.clone())
        };
        std::process::Command::new("xdg-open")
            .arg(&folder)
            .spawn()
            .map_err(|e| format!("could not open file manager: {e}"))?;
        return Ok(());
    }
    #[allow(unreachable_code)]
    Err("reveal is not supported on this platform".into())
}

pub(crate) fn open_command_for(path: &Path) -> (String, Vec<std::ffi::OsString>) {
    #[cfg(target_os = "macos")]
    {
        return ("open".into(), vec![path.as_os_str().to_os_string()]);
    }
    #[cfg(target_os = "windows")]
    {
        return (
            "cmd".into(),
            vec![
                "/C".into(),
                "start".into(),
                "".into(),
                path.as_os_str().to_os_string(),
            ],
        );
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        return ("xdg-open".into(), vec![path.as_os_str().to_os_string()]);
    }
    #[allow(unreachable_code)]
    ("open".into(), vec![path.as_os_str().to_os_string()])
}

/// Auto-open is only for documents and media, never executable or script
/// formats that an untrusted archive could use to run code.
fn auto_open_blocked_reason(entry: &str) -> Option<&'static str> {
    let name = entry.rsplit('/').next().unwrap_or(entry);
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    const BLOCKED: &[&str] = &[
        "app", "action", "bash", "bat", "bin", "cmd", "com", "command", "cpl", "desktop", "dll",
        "dmg", "docm", "dotm", "drv", "dylib", "exe", "fish", "gadget", "hta", "inf", "jar",
        "jnlp", "js", "jse", "lnk", "mpkg", "msi", "msp", "ocx", "out", "pif", "pkg", "pl", "pptm",
        "ps1", "psm1", "py", "rb", "reg", "run", "scf", "scr", "sh", "so", "sys", "terminal",
        "theme", "url", "vbe", "vbs", "workflow", "ws", "wsf", "wsh", "xlsm", "xltm", "zsh",
    ];
    if BLOCKED.contains(&ext) {
        Some("executable or script")
    } else {
        None
    }
}

#[tauri::command]
async fn extract_and_open_cmd(
    archive: String,
    entry: String,
    password: Option<String>,
) -> Result<String, String> {
    if archive.is_empty() {
        return Err("Open an archive first".into());
    }
    if entry.is_empty() {
        return Err("Choose an entry".into());
    }
    let opts = krat_core::OpenOptions::with_password(non_empty(password.clone()));
    let reader =
        krat_formats::open_archive(Path::new(&archive), opts).map_err(|e| e.to_string())?;
    let info = reader.info();
    let e = info
        .entries
        .iter()
        .find(|x| x.path == entry)
        .ok_or_else(|| "entry not found".to_string())?;
    if e.is_dir {
        return Err("entry is a directory".into());
    }
    if e.is_symlink {
        return Err("symbolic links cannot be opened with the default app".into());
    }
    if let Some(reason) = auto_open_blocked_reason(&e.path) {
        return Err(format!(
            "For safety, Krat will not auto-open this {reason} ({}). Extract it manually only if you trust it.",
            e.path
        ));
    }
    let rel = krat_core::sanitize_entry_path(&entry).map_err(|e| e.to_string())?;
    let temp_root = std::env::temp_dir().join("krat-open");
    fs::create_dir_all(&temp_root).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut temp_dir = PathBuf::new();
    for attempt in 0..64u64 {
        let candidate = temp_root.join(format!("{}-{}-{}", std::process::id(), stamp, attempt));
        #[allow(unused_mut)]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&candidate) {
            Ok(()) => {
                temp_dir = candidate;
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.to_string()),
        }
    }
    if temp_dir.as_os_str().is_empty() {
        return Err("could not create a private temporary folder".into());
    }
    let mut options = krat_core::ExtractOptions::new(temp_dir.clone());
    options.selection = Some(vec![entry.clone()]);
    options.overwrite = true;
    options.conflict = krat_core::ConflictPolicy::Overwrite;
    let path = PathBuf::from(&archive);
    let pw = non_empty(password);
    let report = tauri::async_runtime::spawn_blocking(move || {
        krat_formats::extract_archive(
            &path,
            pw,
            &options,
            &krat_core::ProgressSink::none(),
            &krat_core::CancelToken::new(),
        )
    })
    .await
    .map_err(|e| format!("extraction task failed: {e}"))?
    .map_err(|e| e.to_string())?;
    let _ = report;
    let extracted = temp_dir.join(&rel);
    if !extracted.is_file() {
        return Err("extracted file not found".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&extracted, fs::Permissions::from_mode(0o600));
    }
    let abs = extracted.canonicalize().map_err(|e| e.to_string())?;
    let (program, args) = open_command_for(&abs);
    std::process::Command::new(program)
        .args(args)
        .spawn()
        .map_err(|e| format!("could not open: {e}"))?;
    Ok(abs.to_string_lossy().to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let startup_request = parse_startup_request();
    let state = AppState::default();
    if let Some(request) = startup_request {
        state.set_pending(request);
    }

    let app = tauri::Builder::default()
        .manage(state)
        .setup(|app| {
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            {
                let exe = std::env::current_exe().unwrap_or_default();
                let preferences = app
                    .path()
                    .app_config_dir()
                    .ok()
                    .map(|dir| load_ui_state_from(&dir.join("settings.json")).preferences)
                    .unwrap_or_default();
                if preferences.finder_actions {
                    finder::ensure_installed(&exe);
                } else {
                    let _ = finder::uninstall();
                }
            }
            let _ = app;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_capabilities,
            pick_files,
            pick_folder,
            pick_archive,
            pick_save,
            read_directory,
            install_finder_actions,
            finder_actions_status,
            set_finder_actions,
            load_ui_state,
            save_ui_state,
            check_conflicts_cmd,
            extract_and_open_cmd,
            update_archive_cmd,
            delete_entries_cmd,
            rename_entry_cmd,
            convert_archive_cmd,
            take_pending_request,
            analyze_paths_cmd,
            create_archive_cmd,
            list_archive_cmd,
            test_archive_cmd,
            extract_archive_cmd,
            cancel_job,
            reveal_path,
            resource_estimate,
            process_memory,
            preview_entry_cmd,
            rename_file,
            diagnose_file,
            installer_cmd::installer_identity_cmd,
            installer_cmd::installer_read_image_cmd,
            installer_cmd::installer_pick_image_cmd,
            installer_cmd::installer_estimate_cmd,
            installer_cmd::installer_build_cmd,
            installer_cmd::installer_open_cmd,
            installer_cmd::installer_install_cmd,
            installer_cmd::pick_installer_cmd,
            installer_cmd::installer_export_cmd,
            updater::check_for_updates_cmd,
            updater::download_update_cmd,
            updater::open_downloaded_update_cmd,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Krat");

    app.run(|app_handle, event| {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if let tauri::RunEvent::Opened { urls } = event {
            let paths: Vec<String> = urls
                .iter()
                .filter_map(|url| url.to_file_path().ok())
                .map(|path| path.to_string_lossy().to_string())
                .collect();
            if !paths.is_empty() {
                queue_request(
                    app_handle,
                    OpenRequest {
                        action: "extract".into(),
                        paths,
                        preset: None,
                    },
                );
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        {
            let _ = (app_handle, event);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_directory_sorts_skips_hidden_and_detects_archives() {
        let dir = std::env::temp_dir().join(format!("krat-gui-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.txt"), b"hello").unwrap();
        fs::write(dir.join(".hidden"), b"x").unwrap();
        fs::write(dir.join("b.kgb"), b"x").unwrap();

        let listing = read_directory_impl(Some(dir.to_string_lossy().to_string())).unwrap();
        let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["sub", "a.txt", "b.kgb"]);
        assert!(listing.entries[0].is_dir);
        assert!(listing.entries[2].is_archive);
        assert!(listing.entries[2].kind.contains("KGB"));
        assert_eq!(listing.file_count, 2);
        assert_eq!(listing.dir_count, 1);
        assert_eq!(listing.total_size, 6);
        assert!(listing.parent.is_some());

        let err = read_directory_impl(Some(dir.join("missing").to_string_lossy().to_string()))
            .unwrap_err();
        assert!(err.contains("Cannot open folder"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_file_validates_and_moves() {
        let dir = std::env::temp_dir().join(format!("krat-gui-rename-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let from = dir.join("old.txt");
        fs::write(&from, b"data").unwrap();
        let renamed =
            rename_file(from.to_string_lossy().to_string(), "new-name.txt".into()).unwrap();
        assert!(PathBuf::from(&renamed).exists());
        assert!(!from.exists());
        let err = rename_file(renamed.clone(), "../escape.txt".into()).unwrap_err();
        assert!(err.contains("plain file name"));
        for bad in ["CON", "con.txt", "file.txt:stream", "trailing.", "nul"] {
            let err = rename_file(renamed.clone(), bad.into()).unwrap_err();
            assert!(!err.is_empty(), "expected {bad} to be rejected");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_open_blocks_executables_and_scripts() {
        for blocked in [
            "payload.exe",
            "run.command",
            "script.sh",
            "bundle.app",
            "macro.docm",
            "setup.msi",
            "link.lnk",
            "Terminal.APP",
        ] {
            assert!(
                auto_open_blocked_reason(blocked).is_some(),
                "expected {blocked} to be blocked"
            );
        }
        for allowed in ["notes.txt", "photo.png", "report.pdf", "data.csv", "README"] {
            assert!(
                auto_open_blocked_reason(allowed).is_none(),
                "expected {allowed} to be allowed"
            );
        }
    }

    #[test]
    fn diagnose_file_reports_magic_and_cli() {
        let dir = std::env::temp_dir().join(format!("krat-gui-diag-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let zipish = dir.join("maybe.zip");
        fs::write(&zipish, b"PK\x03\x04not really a zip").unwrap();
        let diag =
            tauri::async_runtime::block_on(diagnose_file(zipish.to_string_lossy().to_string()));
        assert!(diag.detected.unwrap_or_default().contains("ZIP"));
        assert!(diag.head_hex.starts_with("50 4b 03 04"));
        assert!(diag.cli_test.contains("krat t"));

        let unknown = dir.join("blob.zip");
        fs::write(&unknown, b"plain text pretending to be a zip").unwrap();
        let diag =
            tauri::async_runtime::block_on(diagnose_file(unknown.to_string_lossy().to_string()));
        assert!(diag.detected.is_none());
        assert!(diag.detection_error.is_some());
        assert!(diag.cli_analyze.contains("krat analyze"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ui_state_defaults_roundtrip_sanitize() {
        let mut s = UiState::default();
        assert_eq!(s.preferences.default_conflict, "ask");
        assert!(s.preferences.finder_actions);
        s.recent_archives = vec!["a".into(), "".into(), "a".into(), "b".into()];
        sanitize_ui_state(&mut s);
        assert_eq!(s.recent_archives, vec!["a", "b"]);
        let dir = std::env::temp_dir().join(format!("krat-gui-ui-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        save_ui_state_to(&path, &s).unwrap();
        let loaded = load_ui_state_from(&path);
        assert_eq!(loaded.recent_archives, s.recent_archives);
        let missing = load_ui_state_from(&dir.join("nope.json"));
        assert_eq!(missing, UiState::default());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_command_for_host() {
        let path = Path::new("/tmp/x.txt");
        let (program, args) = open_command_for(path);
        #[cfg(target_os = "macos")]
        {
            assert_eq!(program, "open");
            assert_eq!(args, vec![std::ffi::OsString::from("/tmp/x.txt")]);
        }
        #[cfg(target_os = "windows")]
        {
            assert_eq!(program, "cmd");
            assert_eq!(
                args,
                vec![
                    std::ffi::OsString::from("/C"),
                    std::ffi::OsString::from("start"),
                    std::ffi::OsString::from(""),
                    std::ffi::OsString::from("/tmp/x.txt"),
                ]
            );
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            assert_eq!(program, "xdg-open");
            assert_eq!(args, vec![std::ffi::OsString::from("/tmp/x.txt")]);
        }
        let _ = path;
    }

    #[test]
    fn startup_installer_flag_is_recognized() {
        let dir = std::env::temp_dir().join(format!("krat-gui-startup-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let pkg = dir.join("demo.kratinst");
        fs::write(&pkg, b"x").unwrap();
        let request =
            parse_startup_args(&["--installer".into(), pkg.to_string_lossy().to_string()]).unwrap();
        assert_eq!(request.action, "installer");
        assert_eq!(request.paths.len(), 1);
        let inline = parse_startup_args(&[format!("--installer={}", pkg.display())]).unwrap();
        assert_eq!(inline.action, "installer");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn archive_extensions_are_recognized() {
        assert!(is_archive_extension("x.KGB"));
        assert!(is_archive_extension("x.zpaq"));
        assert!(is_archive_extension("x.rar"));
        assert!(!is_archive_extension("x.txt"));
        assert!(is_archive_extension("x.zip"));
        assert!(!is_archive_extension("zip"));
        assert!(is_archive_extension("x.001"));
        assert!(!is_archive_extension("x.002"));
    }
}
