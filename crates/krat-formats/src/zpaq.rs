use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use krat_core::{
    collect_sources, resolve_conflict_target, sanitize_entry_path, ArchiveInfo, ArchiveReader,
    BombGuard, CancelToken, ConflictPolicy, CreateOptions, CreateReport, EntryMeta, ExtractOptions,
    ExtractReport, Format, KratError, OpenOptions, ProgressReporter, ProgressSink, Result,
    SecurityLimits, TestReport,
};

use crate::util::{check_destination, civil_to_unix, is_wanted, make_selection};

struct StagingDir {
    path: PathBuf,
}

impl StagingDir {
    fn new() -> Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "krat-zpaq-stage-{}-{}-{}",
            std::process::id(),
            stamp,
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path)?;
        Ok(Self { path })
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn move_file(source: &Path, target: &Path) -> Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    if let Ok(meta) = fs::symlink_metadata(target) {
        if meta.file_type().is_symlink() {
            return Err(KratError::UnsafePath(format!(
                "refusing to overwrite symlink {}",
                target.display()
            )));
        }
        if meta.is_dir() {
            return Err(KratError::Io(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("{} is an existing directory", target.display()),
            )));
        }
        let _ = fs::remove_file(target);
    }
    match fs::rename(source, target) {
        Ok(()) => Ok(()),
        Err(_) => {
            fs::copy(source, target)?;
            let _ = fs::remove_file(source);
            Ok(())
        }
    }
}

static ZPAQ_CWD_LOCK: Mutex<()> = Mutex::new(());

fn map_zpaq_err(err: zpaq_rs::ZpaqError, password_supplied: bool) -> KratError {
    let message = err.to_string();
    let lower = message.to_lowercase();
    if lower.contains("password") || lower.contains("key") {
        if !password_supplied {
            return KratError::PasswordRequired;
        }
        return KratError::WrongPassword;
    }
    KratError::InvalidArchive(format!("ZPAQ: {message}"))
}

fn run_zpaq(args: &[String], password_supplied: bool) -> Result<zpaq_rs::ZpaqCommandOutput> {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    zpaq_rs::zpaq_command(&refs).map_err(|e| map_zpaq_err(e, password_supplied))
}

fn zpaq_helper_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("KRAT_ZPAQ_HELPER") {
        let candidate = PathBuf::from(path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let name = exe.file_name()?.to_string_lossy().to_ascii_lowercase();
    if matches!(
        name.as_str(),
        "krat" | "krat.exe" | "krat-gui" | "krat-gui.exe"
    ) {
        Some(exe)
    } else {
        None
    }
}

/// Entry point for the hidden `--krat-zpaq-helper` mode used by the CLI and
/// desktop app. Running libzpaq in a child process lets the parent report
/// progress and kill the decoder/encoder mid-run when Cancel is pressed.
#[cfg(feature = "zpaq")]
pub fn zpaq_helper_run(args: &[String]) -> i32 {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    match zpaq_rs::zpaq_command(&refs) {
        Ok(output) => {
            print!("{}", output.stdout);
            eprint!("{}", output.stderr);
            0
        }
        Err(err) => {
            eprintln!("{err}");
            1
        }
    }
}

struct CaptureGuard {
    paths: Vec<PathBuf>,
}

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        for path in &self.paths {
            let _ = fs::remove_file(path);
        }
    }
}

fn unique_capture_file(prefix: &str) -> Result<(PathBuf, fs::File)> {
    let parent = std::env::temp_dir();
    fs::create_dir_all(&parent)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0..64u64 {
        let path = parent.join(format!("{prefix}-{}-{stamp}-{attempt}", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        }
    }
    Err(KratError::Io(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate a temporary ZPAQ capture file",
    )))
}

fn run_zpaq_monitored<F: FnMut()>(
    args: &[String],
    password_supplied: bool,
    helper: Option<&Path>,
    cwd: Option<&Path>,
    cancel: &CancelToken,
    mut on_poll: F,
) -> Result<zpaq_rs::ZpaqCommandOutput> {
    let Some(helper) = helper else {
        return run_zpaq(args, password_supplied);
    };
    let (out_path, out_file) = unique_capture_file("krat-zpaq-out")?;
    let (err_path, err_file) = unique_capture_file("krat-zpaq-err")?;
    let _guard = CaptureGuard {
        paths: vec![out_path.clone(), err_path.clone()],
    };
    let mut command = Command::new(helper);
    command
        .arg("--krat-zpaq-helper")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::from(err_file));
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    let mut child = command.spawn().map_err(|err| {
        KratError::Io(std::io::Error::new(
            err.kind(),
            format!("could not start ZPAQ helper {}: {err}", helper.display()),
        ))
    })?;
    let status = loop {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(KratError::Cancelled);
        }
        on_poll();
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(80)),
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err.into());
            }
        }
    };
    let read_capped = |path: &Path| -> String {
        let bytes = fs::read(path).unwrap_or_default();
        let end = bytes.len().min(32 * 1024);
        String::from_utf8_lossy(&bytes[..end]).to_string()
    };
    let stdout = read_capped(&out_path);
    let stderr = read_capped(&err_path);
    if !status.success() {
        let combined = format!("{stderr}\n{stdout}");
        let lower = combined.to_ascii_lowercase();
        if lower.contains("password") || lower.contains("key") {
            return Err(map_zpaq_err(
                zpaq_rs::ZpaqError::Ffi(combined.trim().to_string()),
                password_supplied,
            ));
        }
        let detail = combined
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("helper exited with an error");
        return Err(KratError::InvalidArchive(format!("ZPAQ: {detail}")));
    }
    Ok(zpaq_rs::ZpaqCommandOutput { stdout, stderr })
}

fn parse_listing(text: &str) -> Vec<EntryMeta> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let bytes = line.as_bytes();
        if bytes.len() < 42 {
            continue;
        }
        if bytes[0] != b'-' || bytes[1] != b' ' || bytes[21] != b' ' || bytes[34] != b' ' {
            continue;
        }
        let size_text = String::from_utf8_lossy(&bytes[22..34]);
        let Ok(size_value) = size_text.trim().parse::<f64>() else {
            continue;
        };
        let size = size_value.max(0.0) as u64;
        let mut name = String::from_utf8_lossy(&bytes[41..]).into_owned();
        if name.is_empty() {
            continue;
        }
        let is_dir = name.ends_with('/');
        if is_dir {
            name = name.trim_end_matches('/').to_string();
            if name.is_empty() {
                continue;
            }
        }
        let mut meta = if is_dir {
            EntryMeta::dir(name)
        } else {
            EntryMeta::file(name, size)
        };
        let date_text = String::from_utf8_lossy(&bytes[2..21]);
        let date_trimmed = date_text.trim();
        if date_trimmed.len() == 19 {
            let parts: Vec<i64> = date_trimmed
                .split(['-', ' ', ':'])
                .filter_map(|part| part.parse::<i64>().ok())
                .collect();
            if parts.len() == 6 {
                meta.modified =
                    civil_to_unix(parts[0], parts[1], parts[2], parts[3], parts[4], parts[5]);
            }
        }
        meta.method = Some("ZPAQ".into());
        entries.push(meta);
    }
    entries
}

pub struct ZpaqArchive {
    path: PathBuf,
    info: ArchiveInfo,
    password: Option<String>,
    limits: SecurityLimits,
}

impl ZpaqArchive {
    pub fn open(path: &Path, options: OpenOptions) -> Result<Self> {
        let password = options.password.filter(|p| !p.is_empty());
        let mut args = vec!["list".to_string(), path.to_string_lossy().to_string()];
        if let Some(pw) = &password {
            args.push("-key".into());
            args.push(pw.clone());
        }
        let output = run_zpaq(&args, password.is_some())?;
        let text = format!("{}{}", output.stdout, output.stderr);
        let entries = parse_listing(&text);
        let archive_size = fs::metadata(path)?.len();
        let total_size = entries.iter().map(|e| e.size).sum::<u64>();
        let info = ArchiveInfo {
            format: Format::Zpaq,
            format_label: "ZPAQ".into(),
            path: path.display().to_string(),
            archive_size,
            entries,
            total_size,
            total_compressed: Some(archive_size),
            encrypted: password.is_some(),
            solid: true,
            comment: None,
            warnings: Vec::new(),
        };
        Ok(Self {
            path: path.to_path_buf(),
            info,
            password,
            limits: options.limits,
        })
    }

    pub fn info(&self) -> &ArchiveInfo {
        &self.info
    }

    pub fn extract(
        &mut self,
        options: &ExtractOptions,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ExtractReport> {
        let started = Instant::now();
        cancel.check()?;
        let selection = make_selection(&options.selection);
        let mut warnings = Vec::new();
        let mut guard = BombGuard::new(options.limits.clone());
        for meta in &self.info.entries {
            sanitize_entry_path(&meta.path).map_err(|e| match e {
                KratError::UnsafePath(msg) => {
                    KratError::UnsafePath(format!("entry '{}': {msg}", meta.path))
                }
                other => other,
            })?;
            guard.check_entry(meta)?;
        }
        if let Some(names) = &options.selection {
            let known: HashSet<&str> = self.info.entries.iter().map(|e| e.path.as_str()).collect();
            for name in names {
                if !known.contains(name.as_str()) {
                    warnings.push(format!("requested entry '{name}' was not found"));
                }
            }
        }
        fs::create_dir_all(&options.dest)?;
        let selected: Vec<&EntryMeta> = self
            .info
            .entries
            .iter()
            .filter(|e| is_wanted(&selection, &e.path))
            .collect();
        let selected_files = selected.iter().filter(|e| !e.is_dir).count() as u32;
        let bytes_total: u64 = selected.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
        let helper = zpaq_helper_path();
        let reporter =
            ProgressReporter::new("extract", bytes_total, selected_files, progress.clone());
        if helper.is_some() {
            reporter.set_message(
                "Extracting ZPAQ archive",
                "libzpaq runs in a helper process; progress tracks extracted files and Cancel stops it",
            );
        } else {
            reporter.set_message(
                "Extracting ZPAQ archive",
                "libzpaq decodes in one pass; per-file progress is not available",
            );
        }

        let policy = options.effective_conflict();
        let staging = if helper.is_some() || policy != ConflictPolicy::Overwrite {
            Some(StagingDir::new()?)
        } else {
            None
        };
        let archive_str = self.path.to_string_lossy().to_string();
        let dest_str = options.dest.to_string_lossy().to_string();
        let work_root = staging
            .as_ref()
            .map(|dir| dir.path.clone())
            .unwrap_or_else(|| options.dest.clone());
        let work_str = work_root.to_string_lossy().to_string();
        let mut args: Vec<String> = vec!["extract".into(), archive_str];
        if let Some(selection_names) = &options.selection {
            let chosen: Vec<&EntryMeta> = self
                .info
                .entries
                .iter()
                .filter(|e| selection_names.iter().any(|n| n == &e.path))
                .collect();
            if chosen.is_empty() {
                reporter.finish("Nothing to extract");
                return Ok(ExtractReport {
                    format: Format::Zpaq,
                    dest: dest_str,
                    files_extracted: 0,
                    dirs_created: 0,
                    bytes_written: 0,
                    entries_skipped: self.info.entries.len() as u32,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    warnings,
                });
            }
            for meta in &chosen {
                args.push(if meta.is_dir {
                    format!("{}/", meta.path)
                } else {
                    meta.path.clone()
                });
            }
            args.push("-to".into());
            for meta in &chosen {
                let mapped = format!(
                    "{work_str}/{}{}",
                    meta.path,
                    if meta.is_dir { "/" } else { "" }
                );
                args.push(mapped);
            }
        } else {
            args.push("-to".into());
            args.push(work_str.clone());
        }
        if staging.is_some() || options.overwrite {
            args.push("-force".into());
        }
        if let Some(password) = &self.password {
            args.push("-key".into());
            args.push(password.clone());
        }
        cancel.check()?;
        let progress_entries: Vec<(String, u64)> = self
            .info
            .entries
            .iter()
            .filter(|e| !e.is_dir && is_wanted(&selection, &e.path))
            .filter_map(|e| {
                sanitize_entry_path(&e.path)
                    .ok()
                    .map(|rel| (rel.to_string_lossy().replace('\\', "/"), e.size))
            })
            .collect();
        let progress_root = work_root.clone();
        let mut last_progress = 0u64;
        let mut on_poll = || {
            let done: u64 = progress_entries
                .iter()
                .map(|(rel, size)| {
                    fs::metadata(progress_root.join(rel))
                        .map(|m| m.len().min(*size))
                        .unwrap_or(0)
                })
                .sum();
            if done != last_progress {
                last_progress = done;
                reporter.set_bytes(done, None);
            }
        };
        let output = run_zpaq_monitored(
            &args,
            self.password.is_some(),
            helper.as_deref(),
            None,
            cancel,
            &mut on_poll,
        )?;
        let _ = output;
        if cancel.is_cancelled() {
            return Err(KratError::Cancelled);
        }

        let mut files_extracted = 0u32;
        let mut dirs_created = 0u32;
        let mut bytes_written = 0u64;
        let mut entries_skipped = 0u32;
        for meta in &self.info.entries {
            if !is_wanted(&selection, &meta.path) {
                entries_skipped += 1;
                continue;
            }
            let rel = sanitize_entry_path(&meta.path)?;
            if staging.is_none() {
                let target = options.dest.join(rel);
                if meta.is_dir {
                    if target.is_dir() {
                        dirs_created += 1;
                    }
                } else {
                    match fs::metadata(&target) {
                        Ok(m) if m.is_file() => {
                            let actual = m.len();
                            guard.record_written(actual)?;
                            files_extracted += 1;
                            bytes_written += actual;
                            reporter.add_bytes(actual, Some(&meta.path));
                            reporter.add_file();
                        }
                        _ => {
                            return Err(KratError::InvalidArchive(format!(
                                "ZPAQ did not extract '{}'",
                                meta.path
                            )));
                        }
                    }
                }
                continue;
            }
            let staged_root = &staging.as_ref().expect("staging exists").path;
            let source = staged_root.join(&rel);
            if meta.is_dir {
                let target = options.dest.join(&rel);
                fs::create_dir_all(&target)?;
                dirs_created += 1;
                continue;
            }
            let Some(target) = resolve_conflict_target(&options.dest, &meta.path, policy)? else {
                entries_skipped += 1;
                continue;
            };
            match fs::metadata(&source) {
                Ok(m) if m.is_file() => {
                    let actual = m.len();
                    guard.record_written(actual)?;
                    move_file(&source, &target)?;
                    files_extracted += 1;
                    bytes_written += actual;
                    reporter.add_bytes(actual, Some(&meta.path));
                    reporter.add_file();
                }
                _ => {
                    return Err(KratError::InvalidArchive(format!(
                        "ZPAQ did not extract '{}'",
                        meta.path
                    )));
                }
            }
        }
        reporter.finish("Extraction complete");
        Ok(ExtractReport {
            format: Format::Zpaq,
            dest: dest_str,
            files_extracted,
            dirs_created,
            bytes_written,
            entries_skipped,
            elapsed_ms: started.elapsed().as_millis() as u64,
            warnings,
        })
    }

    pub fn test(&mut self, progress: &ProgressSink, cancel: &CancelToken) -> Result<TestReport> {
        let started = Instant::now();
        cancel.check()?;
        let mut guard = BombGuard::new(self.limits.clone());
        for meta in &self.info.entries {
            guard.check_entry(meta)?;
        }
        let file_count = self.info.entries.iter().filter(|e| !e.is_dir).count() as u32;
        let reporter =
            ProgressReporter::new("test", self.info.total_size, file_count, progress.clone());
        reporter.set_stage("Verifying ZPAQ archive (libzpaq -test)");
        let archive_str = self.path.to_string_lossy().to_string();
        let mut args: Vec<String> = vec!["extract".into(), archive_str, "-test".into()];
        if let Some(password) = &self.password {
            args.push("-key".into());
            args.push(password.clone());
        }
        cancel.check()?;
        let helper = zpaq_helper_path();
        let mut on_poll = || {};
        match run_zpaq_monitored(
            &args,
            self.password.is_some(),
            helper.as_deref(),
            None,
            cancel,
            &mut on_poll,
        ) {
            Ok(_) => {
                reporter.finish("Verification complete");
                Ok(TestReport {
                    format: Format::Zpaq,
                    ok: true,
                    files_checked: file_count,
                    bytes_verified: self.info.total_size,
                    failures: Vec::new(),
                    elapsed_ms: started.elapsed().as_millis() as u64,
                })
            }
            Err(KratError::PasswordRequired | KratError::WrongPassword) => Err(map_zpaq_err(
                zpaq_rs::ZpaqError::Ffi("password incorrect".into()),
                self.password.is_some(),
            )),
            Err(KratError::Cancelled) => Err(KratError::Cancelled),
            Err(err) => {
                reporter.force_emit();
                Ok(TestReport {
                    format: Format::Zpaq,
                    ok: false,
                    files_checked: file_count,
                    bytes_verified: 0,
                    failures: vec![err.to_string()],
                    elapsed_ms: started.elapsed().as_millis() as u64,
                })
            }
        }
    }
}

impl ArchiveReader for ZpaqArchive {
    fn info(&self) -> &ArchiveInfo {
        &self.info
    }

    fn extract(
        &mut self,
        options: &ExtractOptions,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ExtractReport> {
        ZpaqArchive::extract(self, options, progress, cancel)
    }

    fn test(&mut self, progress: &ProgressSink, cancel: &CancelToken) -> Result<TestReport> {
        ZpaqArchive::test(self, progress, cancel)
    }
}

fn common_ancestor(paths: &[PathBuf]) -> PathBuf {
    let mut parents = paths.iter().map(|p| {
        p.parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("/"))
    });
    let Some(mut common) = parents.next() else {
        return PathBuf::from("/");
    };
    for parent in parents {
        let mut next = PathBuf::new();
        for (a, b) in common.components().zip(parent.components()) {
            if a == b {
                next.push(a.as_os_str());
            } else {
                break;
            }
        }
        common = if next.as_os_str().is_empty() {
            PathBuf::from("/")
        } else {
            next
        };
    }
    common
}

pub fn create_zpaq(
    options: &CreateOptions,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<CreateReport> {
    let started = Instant::now();
    cancel.check()?;
    let collection = collect_sources(&options.sources, &options.destination)?;
    check_destination(&options.destination)?;
    let dest_abs = std::path::absolute(&options.destination)?;
    for source in &options.sources {
        let abs = std::path::absolute(source)?;
        if abs.is_dir() && dest_abs.starts_with(&abs) {
            return Err(KratError::Other(format!(
                "for ZPAQ archives, choose a destination outside the source folder (libzpaq scans folders itself): {}",
                options.destination.display()
            )));
        }
    }

    let abs_sources: Vec<PathBuf> = options
        .sources
        .iter()
        .map(std::path::absolute)
        .collect::<std::io::Result<Vec<_>>>()?;
    let common = common_ancestor(&abs_sources);
    let mut relative_sources: Vec<String> = Vec::new();
    for source in &abs_sources {
        let rel = source.strip_prefix(&common).map_err(|_| {
            KratError::Other(format!(
                "cannot express {} relative to shared root {}",
                source.display(),
                common.display()
            ))
        })?;
        let mut text = rel.to_string_lossy().replace('\\', "/");
        if text.is_empty() || text == "." {
            return Err(KratError::Other(
                "source cannot be expressed relative to the shared root".into(),
            ));
        }
        if text.starts_with('-') {
            text = format!("./{text}");
        }
        relative_sources.push(text);
    }

    let level = options.effective_level().min(5);
    let method = format!("{level}4");
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
        .clamp(1, 16);
    let helper = zpaq_helper_path();
    let progress_total = if helper.is_some() {
        let analyze_options = krat_core::AnalyzeOptions {
            progress: ProgressSink::none(),
            cancel: CancelToken::new(),
            ..Default::default()
        };
        krat_core::analyze_paths(&options.sources, &analyze_options)
            .ok()
            .and_then(|report| {
                report
                    .estimates
                    .iter()
                    .find(|estimate| estimate.preset == krat_core::Preset::Extreme)
                    .map(|estimate| estimate.estimated_bytes)
            })
            .filter(|value| *value > 0)
            .unwrap_or(collection.total_bytes.max(1))
    } else {
        collection.total_bytes
    };
    let reporter = ProgressReporter::new(
        "create",
        progress_total,
        collection.file_count,
        progress.clone(),
    );
    if helper.is_some() {
        reporter.set_message(
            "Compressing ZPAQ archive",
            "libzpaq runs in a helper process; progress tracks archive growth and Cancel stops it",
        );
    } else {
        reporter.set_message(
            "Compressing ZPAQ archive",
            "libzpaq (JIDAC) runs in one pass; progress and cancel are checked before and after",
        );
    }
    cancel.check()?;

    let archive_str = dest_abs.to_string_lossy().to_string();
    let mut args: Vec<String> = vec!["add".into(), archive_str.clone()];
    args.extend(relative_sources.iter().cloned());
    args.push("-method".into());
    args.push(method);
    args.push("-threads".into());
    args.push(threads.to_string());
    if let Some(password) = options.effective_password() {
        args.push("-key".into());
        args.push(password.to_string());
    }

    let run_result = if let Some(helper_path) = helper.as_deref() {
        let progress_dest = dest_abs.clone();
        let mut last_progress = 0u64;
        let mut on_poll = || {
            let size = fs::metadata(&progress_dest).map(|m| m.len()).unwrap_or(0);
            let done = size.min(progress_total);
            if done != last_progress {
                last_progress = done;
                reporter.set_bytes(done, None);
            }
        };
        run_zpaq_monitored(
            &args,
            options.effective_password().is_some(),
            Some(helper_path),
            Some(&common),
            cancel,
            &mut on_poll,
        )
    } else {
        let _guard = ZPAQ_CWD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let previous_dir = std::env::current_dir()?;
        std::env::set_current_dir(&common).map_err(|e| {
            KratError::Io(std::io::Error::new(
                e.kind(),
                format!("cannot enter shared root {}: {e}", common.display()),
            ))
        })?;
        let result = run_zpaq(&args, options.effective_password().is_some());
        let _ = std::env::set_current_dir(&previous_dir);
        result
    };

    if let Err(err) = run_result {
        let _ = fs::remove_file(&dest_abs);
        return Err(err);
    }
    if cancel.is_cancelled() {
        let _ = fs::remove_file(&dest_abs);
        return Err(KratError::Cancelled);
    }
    let bytes_out = fs::metadata(&dest_abs)?.len();
    reporter.finish("Archive written");
    let ratio = if collection.total_bytes > 0 {
        bytes_out as f64 / collection.total_bytes as f64
    } else {
        0.0
    };
    let mut warnings = collection.skipped;
    warnings.push(
        "ZPAQ creation is delegated to libzpaq's JIDAC engine; names are stored relative to the shared source root.".into(),
    );
    Ok(CreateReport {
        format: Format::Zpaq,
        destination: options.destination.display().to_string(),
        files: collection.file_count,
        dirs: collection.dir_count,
        bytes_in: collection.total_bytes,
        bytes_out,
        ratio,
        elapsed_ms: started.elapsed().as_millis() as u64,
        warnings,
    })
}

#[cfg(all(test, feature = "zpaq", unix))]
mod helper_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn helper_script(dir: &Path) -> PathBuf {
        let path = dir.join("fake-zpaq-helper.sh");
        fs::write(
            &path,
            r#"#!/bin/sh
if [ "$1" = "--krat-zpaq-helper" ]; then shift; fi
if [ "$1" = "slow" ]; then
  sleep 5
  exit 0
fi
if [ "$1" = "fail" ]; then
  echo "password incorrect" >&2
  exit 1
fi
if [ "$1" = "poll" ]; then
  sleep 0.35
  echo "OUT:$*"
  exit 0
fi
exit 1
"#,
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("krat-zpaq-helper-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn helper_cancel_kills_running_process() {
        let dir = temp_dir("cancel");
        let helper = helper_script(&dir);
        let cancel = CancelToken::new();
        let cancel_thread = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            cancel_thread.cancel();
        });
        let started = Instant::now();
        let err = run_zpaq_monitored(&["slow".into()], false, Some(&helper), None, &cancel, || {})
            .unwrap_err();
        assert!(matches!(err, KratError::Cancelled), "got {err:?}");
        assert!(started.elapsed() < Duration::from_secs(3));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn helper_reports_progress_and_password_errors() {
        let dir = temp_dir("progress");
        let helper = helper_script(&dir);
        let mut polls = 0u32;
        let output = run_zpaq_monitored(
            &["poll".into()],
            false,
            Some(&helper),
            None,
            &CancelToken::new(),
            || polls += 1,
        )
        .unwrap();
        assert!(polls >= 2, "expected multiple progress polls, got {polls}");
        assert!(output.stdout.contains("OUT:poll"));

        let err = run_zpaq_monitored(
            &["fail".into()],
            false,
            Some(&helper),
            None,
            &CancelToken::new(),
            || {},
        )
        .unwrap_err();
        assert!(matches!(err, KratError::PasswordRequired), "got {err:?}");
        let err = run_zpaq_monitored(
            &["fail".into()],
            true,
            Some(&helper),
            None,
            &CancelToken::new(),
            || {},
        )
        .unwrap_err();
        assert!(matches!(err, KratError::WrongPassword), "got {err:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}
