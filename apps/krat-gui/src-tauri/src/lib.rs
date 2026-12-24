#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use krat_core::{
    analyze_paths, CancelToken, CreateOptions, ExtractOptions, Preset, Progress, ProgressSink,
    SecurityLimits,
};
use krat_formats::{create_archive, extract_archive, list_archive, test_archive, zpaq_supported};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Default)]
struct AppState {
    jobs: Mutex<HashMap<String, CancelToken>>,
}

impl AppState {
    fn start_job(&self, job_id: &str) -> CancelToken {
        let token = CancelToken::new();
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.insert(job_id.to_string(), token.clone());
        token
    }

    fn finish_job(&self, job_id: &str) {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.remove(job_id);
    }

    fn cancel_job(&self, job_id: &str) {
        let jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(token) = jobs.get(job_id) {
            token.cancel();
        }
    }
}

#[derive(Clone, Serialize)]
struct JobProgressPayload {
    job_id: String,
    #[serde(flatten)]
    progress: Progress,
}

fn progress_sink(app: &AppHandle, job_id: &str) -> ProgressSink {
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
    platform: String,
    arch: String,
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
    allow_symlinks: Option<bool>,
    max_total_mb: Option<u64>,
    max_ratio: Option<u64>,
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.is_empty())
}

#[tauri::command]
fn get_capabilities() -> Capabilities {
    Capabilities {
        version: env!("CARGO_PKG_VERSION").to_string(),
        zpaq: zpaq_supported(),
        platform: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
    }
}

#[tauri::command]
async fn pick_files() -> Vec<String> {
    rfd::AsyncFileDialog::new()
        .set_title("Choose files to archive or analyze")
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
async fn pick_folder() -> Option<String> {
    rfd::AsyncFileDialog::new()
        .set_title("Choose a folder")
        .pick_folder()
        .await
        .map(|h| h.path().to_string_lossy().to_string())
}

#[tauri::command]
async fn pick_archive() -> Option<String> {
    rfd::AsyncFileDialog::new()
        .set_title("Open an archive")
        .add_filter("Archives", &["zip", "7z", "rar", "kgb", "zpaq"])
        .pick_file()
        .await
        .map(|h| h.path().to_string_lossy().to_string())
}

#[tauri::command]
async fn pick_save(default_name: String, extension: String) -> Option<String> {
    let ext = extension.trim_start_matches('.').to_string();
    rfd::AsyncFileDialog::new()
        .set_title("Save archive as")
        .set_file_name(&default_name)
        .add_filter(format!("{} archive", ext.to_uppercase()), &[ext.as_str()])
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
    let preset = parse_preset(&request.preset)?;
    let format = preset.format();
    if format == krat_core::Format::Zpaq && !zpaq_supported() {
        return Err("Extreme (ZPAQ) is not compiled into this build. Rebuild with `--features zpaq`, or choose Balanced (7z LZMA2).".into());
    }
    let destination = ensure_extension(PathBuf::from(&request.destination), format.extension());
    let sources: Vec<PathBuf> = request.sources.into_iter().map(PathBuf::from).collect();
    let mut options = CreateOptions::new(sources, destination, format);
    options.preset = preset;
    if let Some(level) = request.level {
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
    let options = ExtractOptions {
        dest: PathBuf::from(&request.destination),
        selection: request.selection.filter(|s| !s.is_empty()),
        overwrite: request.overwrite.unwrap_or(true),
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            get_capabilities,
            pick_files,
            pick_folder,
            pick_archive,
            pick_save,
            analyze_paths_cmd,
            create_archive_cmd,
            list_archive_cmd,
            test_archive_cmd,
            extract_archive_cmd,
            cancel_job,
            reveal_path,
            resource_estimate,
            process_memory,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Krat");
}
