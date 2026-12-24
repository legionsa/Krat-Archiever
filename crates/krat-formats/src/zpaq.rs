use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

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
        let reporter =
            ProgressReporter::new("extract", bytes_total, selected_files, progress.clone());
        reporter.set_message(
            "Extracting ZPAQ archive",
            "libzpaq decodes in one pass; per-file progress is not available",
        );

        let policy = options.effective_conflict();
        let staging = if policy == ConflictPolicy::Overwrite {
            None
        } else {
            Some(StagingDir::new()?)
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
        let output = run_zpaq(&args, self.password.is_some())?;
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
        match run_zpaq(&args, self.password.is_some()) {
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
        .clamp(1, 8);
    let reporter = ProgressReporter::new(
        "create",
        collection.total_bytes,
        collection.file_count,
        progress.clone(),
    );
    reporter.set_message(
        "Compressing ZPAQ archive",
        "libzpaq (JIDAC) runs in one pass; progress and cancel are checked before and after",
    );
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

    let run_result = {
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
