use std::collections::HashSet;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use krat_core::{
    collect_sources, sanitize_entry_path, system_time_to_unix, validate_symlink_target,
    ArchiveInfo, BombGuard, CancelToken, CreateOptions, CreateReport, EntryMeta, ExtractOptions,
    ExtractReport, Format, KratError, OpenOptions, Progress, ProgressReporter, ProgressSink,
    Result, SecurityLimits, StagedFile, TestReport,
};
use rarchive::{Archive, Entry as RarEntry, Sink};

use crate::util::{
    ensure_directory, is_wanted, place_symlink, resolve_conflict_target, ConflictOutcome,
    ConflictPolicy,
};

pub(crate) fn map_rar_error(err: rarchive::Error) -> KratError {
    map_rar_err(err)
}

fn map_rar_err(err: rarchive::Error) -> KratError {
    match err {
        rarchive::Error::Io(e) => KratError::Io(e),
        rarchive::Error::NotArchive => {
            KratError::UnsupportedFormat("file is not a RAR archive".into())
        }
        rarchive::Error::OldFormat => KratError::UnsupportedFeature(
            "RAR 1.3 / 1.4 archives need the external WinRAR/RAR CLI (rarchive cannot decode them; install rar or set KRAT_RAR_BIN)".into(),
        ),
        rarchive::Error::Unsupported(what) => KratError::UnsupportedFeature(format!(
            "RAR: {what} (install WinRAR/RAR CLI or set KRAT_RAR_BIN for external fallback extraction)"
        )),
        rarchive::Error::Corrupt(what) => KratError::InvalidArchive(format!("RAR: {what}")),
        rarchive::Error::NeedPassword => KratError::PasswordRequired,
        rarchive::Error::BadPassword => KratError::WrongPassword,
        rarchive::Error::BadChecksum(name) => {
            KratError::InvalidArchive(format!("RAR checksum mismatch: {name}"))
        }
    }
}

fn method_label(method: u16) -> String {
    match method {
        0 => "Stored".into(),
        m @ 1..=5 => format!("RAR{m}"),
        other => format!("RAR method {other}"),
    }
}

enum RarBackend {
    Native,
    External { tool: PathBuf },
}

struct ExternalTempDir {
    path: PathBuf,
}

impl Drop for ExternalTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct TempFileGuard {
    paths: Vec<PathBuf>,
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        for path in &self.paths {
            let _ = fs::remove_file(path);
        }
    }
}

fn unique_external_temp_dir(prefix: &str) -> Result<ExternalTempDir> {
    let parent = std::env::temp_dir();
    fs::create_dir_all(&parent)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0..64u64 {
        let path = parent.join(format!("{prefix}-{}-{stamp}-{attempt}", std::process::id()));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&path) {
            Ok(()) => return Ok(ExternalTempDir { path }),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        }
    }
    Err(KratError::Io(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a temporary RAR extraction folder",
    )))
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
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        }
    }
    Err(KratError::Io(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a temporary capture file",
    )))
}

fn rar_password_switch(password: Option<&str>) -> Result<Option<String>> {
    let Some(pwd) = password.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if pwd.len() > 127 || pwd.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(KratError::Other(
            "RAR password must be at most 127 characters without control characters".into(),
        ));
    }
    Ok(Some(format!("-p{pwd}")))
}

fn first_external_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .chars()
        .take(300)
        .collect()
}

fn map_external_failure(
    stderr: &str,
    stdout: &str,
    password: Option<&str>,
    context: &str,
) -> KratError {
    let combined = format!("{stderr}\n{stdout}").to_ascii_lowercase();
    if combined.contains("password") || combined.contains("encrypted") {
        if password.is_some() {
            return KratError::WrongPassword;
        }
        return KratError::PasswordRequired;
    }
    let detail = first_external_line(stderr);
    let detail = if detail.is_empty() {
        first_external_line(stdout)
    } else {
        detail
    };
    if detail.is_empty() {
        KratError::InvalidArchive(format!(
            "external RAR tool failed while {context} (no diagnostic output)"
        ))
    } else {
        KratError::InvalidArchive(format!(
            "external RAR tool failed while {context}: {detail}"
        ))
    }
}

fn run_external_rar(
    tool: &Path,
    args: &[String],
    cancel: &CancelToken,
) -> Result<(bool, String, String)> {
    let (out_path, out_file) = unique_capture_file("krat-rar-out")?;
    let (err_path, err_file) = unique_capture_file("krat-rar-err")?;
    let _guard = TempFileGuard {
        paths: vec![out_path.clone(), err_path.clone()],
    };
    let mut child = Command::new(tool)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::from(err_file))
        .spawn()
        .map_err(|err| {
            KratError::Io(io::Error::new(
                err.kind(),
                format!(
                    "could not start external RAR tool {}: {err}",
                    tool.display()
                ),
            ))
        })?;
    let started = Instant::now();
    let status = loop {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(KratError::Cancelled);
        }
        if started.elapsed() > Duration::from_secs(600) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(KratError::Other(
                "external RAR tool timed out after 10 minutes".into(),
            ));
        }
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
    Ok((
        status.success(),
        read_capped(&out_path),
        read_capped(&err_path),
    ))
}

fn normalize_external_name(name: &str) -> String {
    name.trim()
        .replace('\\', "/")
        .trim_start_matches("./")
        .trim_end_matches('/')
        .to_string()
}

fn external_list_names(
    tool: &Path,
    archive: &Path,
    password: Option<&str>,
    cancel: &CancelToken,
) -> Result<Vec<String>> {
    let archive_abs = std::path::absolute(archive)?;
    let mut args = vec!["lb".to_string(), "-idq".to_string()];
    if let Some(switch) = rar_password_switch(password)? {
        args.push(switch);
    }
    args.push(archive_abs.to_string_lossy().to_string());
    let (ok, stdout, stderr) = run_external_rar(tool, &args, cancel)?;
    if !ok {
        return Err(map_external_failure(&stderr, &stdout, password, "listing"));
    }
    let mut names = Vec::new();
    for line in stdout.lines() {
        let name = normalize_external_name(line);
        if name.is_empty() || name.starts_with("Archive:") || name.starts_with("Details:") {
            continue;
        }
        sanitize_entry_path(&name).map_err(|err| match err {
            KratError::UnsafePath(msg) => KratError::UnsafePath(format!("entry '{name}': {msg}")),
            other => other,
        })?;
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names)
}

enum ExternalKind {
    Dir,
    File,
    Symlink,
}

fn walk_external_tree(
    root: &Path,
    current: &Path,
    out: &mut Vec<(String, PathBuf, ExternalKind)>,
) -> Result<()> {
    let mut children: Vec<PathBuf> = fs::read_dir(current)?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect();
    children.sort();
    for path in children {
        let rel = path.strip_prefix(root).map_err(|_| {
            KratError::UnsafePath(format!(
                "unexpected path outside staging folder: {}",
                path.display()
            ))
        })?;
        let name = normalize_external_name(&rel.to_string_lossy());
        if name.is_empty() {
            continue;
        }
        sanitize_entry_path(&name).map_err(|err| match err {
            KratError::UnsafePath(msg) => KratError::UnsafePath(format!("entry '{name}': {msg}")),
            other => other,
        })?;
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            out.push((name, path, ExternalKind::Symlink));
        } else if meta.is_dir() {
            out.push((name, path.clone(), ExternalKind::Dir));
            walk_external_tree(root, &path, out)?;
        } else if meta.is_file() {
            out.push((name, path, ExternalKind::File));
        } else {
            return Err(KratError::UnsafePath(format!(
                "external RAR tool produced an unsupported file type for '{name}'"
            )));
        }
    }
    Ok(())
}

fn ensure_external_parent_dirs(dest: &Path, name: &str, dirs_created: &mut u32) -> Result<()> {
    let parts: Vec<&str> = name.split('/').collect();
    if parts.len() <= 1 {
        return Ok(());
    }
    let mut prefix = String::new();
    for part in &parts[..parts.len() - 1] {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(part);
        if ensure_directory(dest, &prefix)? {
            *dirs_created += 1;
        }
    }
    Ok(())
}

fn external_wanted(selection: &Option<HashSet<String>>, name: &str) -> bool {
    match selection {
        None => true,
        Some(set) => {
            set.contains(name)
                || set
                    .iter()
                    .any(|selected| name.starts_with(&format!("{selected}/")))
        }
    }
}

pub struct RarReader {
    path: PathBuf,
    info: ArchiveInfo,
    password: Option<String>,
    limits: SecurityLimits,
    backend: RarBackend,
}

impl RarReader {
    pub fn open(path: &Path, options: OpenOptions) -> Result<Self> {
        let password = options.password.filter(|p| !p.is_empty());
        let archive = match Archive::open_with_password(path, password.as_deref()) {
            Ok(archive) => archive,
            Err(err) => {
                let fallback = matches!(
                    err,
                    rarchive::Error::OldFormat
                        | rarchive::Error::Unsupported(_)
                        | rarchive::Error::Corrupt(_)
                );
                if fallback {
                    if let Some(tool) = rar_creator_path() {
                        let reason = err.to_string();
                        return Self::open_external(path, password, options.limits, tool, reason);
                    }
                }
                return Err(map_rar_err(err));
            }
        };
        let archive_size = fs::metadata(path)?.len();
        let unsupported = archive.unsupported();
        let unsupported_name = unsupported.as_ref().map(|(e, _)| e.name.clone());
        let unsupported_reason = unsupported.as_ref().map(|(_, err)| err.to_string());

        let mut entries = Vec::with_capacity(archive.entries().len());
        let mut total_size = 0u64;
        let mut total_compressed = 0u64;
        let mut encrypted = false;
        for entry in archive.entries() {
            let mut meta = if entry.is_dir {
                EntryMeta::dir(entry.name.clone())
            } else {
                EntryMeta::file(entry.name.clone(), entry.size)
            };
            meta.compressed_size = Some(entry.packed_size);
            meta.is_symlink = entry.is_link;
            meta.encrypted = entry.encrypted;
            meta.crc32 = entry.crc32;
            meta.modified = entry.mtime.map(system_time_to_unix);
            meta.method = Some(method_label(entry.method));
            if unsupported_name.as_deref() == Some(entry.name.as_str()) {
                meta.supported = false;
                meta.unsupported_reason = unsupported_reason.clone();
            }
            total_size = total_size.saturating_add(entry.size);
            total_compressed = total_compressed.saturating_add(entry.packed_size);
            encrypted |= entry.encrypted;
            entries.push(meta);
        }
        let mut warnings = Vec::new();
        if let Some((entry, why)) = &unsupported {
            warnings.push(format!(
                "RAR member '{}' cannot be extracted: {why}",
                entry.name
            ));
        }
        let info = ArchiveInfo {
            format: Format::Rar,
            format_label: "RAR".into(),
            path: path.display().to_string(),
            archive_size,
            entries,
            total_size,
            total_compressed: Some(total_compressed),
            encrypted,
            solid: archive.is_solid(),
            comment: None,
            warnings,
        };
        Ok(Self {
            path: path.to_path_buf(),
            info,
            password,
            limits: options.limits,
            backend: RarBackend::Native,
        })
    }

    fn open_external(
        path: &Path,
        password: Option<String>,
        limits: SecurityLimits,
        tool: PathBuf,
        reason: String,
    ) -> Result<Self> {
        let names = external_list_names(&tool, path, password.as_deref(), &CancelToken::new())?;
        let mut entries = Vec::with_capacity(names.len());
        for name in names {
            let mut meta = EntryMeta::file(name, 0);
            meta.method = Some("RAR external".into());
            entries.push(meta);
        }
        let archive_size = fs::metadata(path)?.len();
        let info = ArchiveInfo {
            format: Format::Rar,
            format_label: "RAR · external tool".into(),
            path: path.display().to_string(),
            archive_size,
            entries,
            total_size: 0,
            total_compressed: Some(0),
            encrypted: false,
            solid: false,
            comment: None,
            warnings: vec![format!(
                "RAR features outside rarchive ({reason}); using external RAR tool {}",
                tool.display()
            )],
        };
        Ok(Self {
            path: path.to_path_buf(),
            info,
            password,
            limits,
            backend: RarBackend::External { tool },
        })
    }

    pub fn info(&self) -> &ArchiveInfo {
        &self.info
    }

    fn open_archive(&self) -> Result<Archive> {
        Archive::open_with_password(&self.path, self.password.as_deref()).map_err(map_rar_err)
    }

    pub fn extract(
        &mut self,
        options: &ExtractOptions,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ExtractReport> {
        if let RarBackend::External { tool } = &self.backend {
            let tool = tool.clone();
            return self.extract_external(&tool, options, progress, cancel);
        }
        let started = Instant::now();
        cancel.check()?;
        let selection_refs: Option<HashSet<&str>> = options
            .selection
            .as_ref()
            .map(|names| names.iter().map(String::as_str).collect());
        let selection_owned: Option<HashSet<String>> = options
            .selection
            .as_ref()
            .map(|names| names.iter().cloned().collect());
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
            let wanted = is_wanted(&selection_refs, &meta.path);
            if meta.is_symlink && wanted && !options.limits.allow_symlinks {
                return Err(KratError::UnsafePath(format!(
                    "RAR link member '{}' is rejected by default (links are not extracted)",
                    meta.path
                )));
            }
            if !meta.supported && wanted {
                return Err(KratError::UnsupportedFeature(format!(
                    "RAR member '{}' cannot be extracted: {}",
                    meta.path,
                    meta.unsupported_reason
                        .clone()
                        .unwrap_or_else(|| "unsupported RAR feature".into())
                )));
            }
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
        let archive = self.open_archive()?;
        archive.verify_password().map_err(map_rar_err)?;
        let selected_files = self
            .info
            .entries
            .iter()
            .filter(|e| !e.is_dir && is_wanted(&selection_refs, &e.path))
            .count() as u32;
        let bytes_total: u64 = self
            .info
            .entries
            .iter()
            .filter(|e| !e.is_dir && is_wanted(&selection_refs, &e.path))
            .map(|e| e.size)
            .sum();
        let reporter =
            ProgressReporter::new("extract", bytes_total, selected_files, progress.clone());
        reporter.set_stage("Extracting RAR archive");

        let shared = Arc::new(RarShared {
            dest: options.dest.clone(),
            selection: selection_owned,
            conflict: options.effective_conflict(),
            allow_symlinks: options.limits.allow_symlinks,
            guard: Mutex::new(guard),
            cancel: cancel.clone(),
            reporter,
            failure: Mutex::new(None),
            files_extracted: AtomicU32::new(0),
            dirs_created: AtomicU32::new(0),
            bytes_written: AtomicU64::new(0),
            entries_skipped: AtomicU32::new(0),
        });

        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2)
            .clamp(1, 8);
        let result = if threads > 1 {
            archive.extract_parallel(threads, || RarSink::new(shared.clone()))
        } else {
            let mut sink = RarSink::new(shared.clone());
            archive.extract(&mut sink)
        };
        if let Some(err) = shared.failure.lock().unwrap().take() {
            return Err(err);
        }
        if let Err(err) = result {
            if cancel.is_cancelled() {
                return Err(KratError::Cancelled);
            }
            return Err(map_rar_err(err));
        }
        shared.reporter.finish("Extraction complete");
        Ok(ExtractReport {
            format: Format::Rar,
            dest: options.dest.display().to_string(),
            files_extracted: shared.files_extracted.load(Ordering::Relaxed),
            dirs_created: shared.dirs_created.load(Ordering::Relaxed),
            bytes_written: shared.bytes_written.load(Ordering::Relaxed),
            entries_skipped: shared.entries_skipped.load(Ordering::Relaxed),
            elapsed_ms: started.elapsed().as_millis() as u64,
            warnings,
        })
    }

    pub fn test(&mut self, progress: &ProgressSink, cancel: &CancelToken) -> Result<TestReport> {
        if let RarBackend::External { tool } = &self.backend {
            let tool = tool.clone();
            return self.test_external(&tool, progress, cancel);
        }
        let started = Instant::now();
        cancel.check()?;
        let mut guard = BombGuard::new(self.limits.clone());
        for meta in &self.info.entries {
            guard.check_entry(meta)?;
        }
        let archive = self.open_archive()?;
        archive.verify_password().map_err(map_rar_err)?;
        let file_count = self.info.entries.iter().filter(|e| !e.is_dir).count() as u32;
        let reporter =
            ProgressReporter::new("test", self.info.total_size, file_count, progress.clone());
        reporter.set_stage("Verifying RAR archive");
        let shared = Arc::new(RarTestShared {
            guard: Mutex::new(guard),
            cancel: cancel.clone(),
            reporter,
            failure: Mutex::new(None),
            files_checked: AtomicU32::new(0),
            bytes_verified: AtomicU64::new(0),
            failures: Mutex::new(Vec::new()),
        });
        let mut sink = RarTestSink::new(shared.clone());
        let result = archive.extract(&mut sink);
        if let Some(err) = shared.failure.lock().unwrap().take() {
            return Err(err);
        }
        match result {
            Ok(()) => {}
            Err(rarchive::Error::BadChecksum(name)) => {
                shared
                    .failures
                    .lock()
                    .unwrap()
                    .push(format!("{name}: checksum mismatch"));
            }
            Err(err) => {
                if cancel.is_cancelled() {
                    return Err(KratError::Cancelled);
                }
                return Err(map_rar_err(err));
            }
        }
        shared.reporter.finish("Verification complete");
        let failures = shared.failures.lock().unwrap().clone();
        Ok(TestReport {
            format: Format::Rar,
            ok: failures.is_empty(),
            files_checked: shared.files_checked.load(Ordering::Relaxed),
            bytes_verified: shared.bytes_verified.load(Ordering::Relaxed),
            failures,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
    fn extract_external(
        &self,
        tool: &Path,
        options: &ExtractOptions,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ExtractReport> {
        let started = Instant::now();
        cancel.check()?;
        let selection_owned: Option<HashSet<String>> = options
            .selection
            .as_ref()
            .map(|names| names.iter().cloned().collect());
        let mut warnings = Vec::new();
        if let Some(names) = &options.selection {
            let known: HashSet<&str> = self.info.entries.iter().map(|e| e.path.as_str()).collect();
            for name in names {
                if !known.contains(name.as_str())
                    && !known
                        .iter()
                        .any(|known_name| known_name.starts_with(&format!("{name}/")))
                {
                    warnings.push(format!("requested entry '{name}' was not found"));
                }
            }
        }
        let temp = unique_external_temp_dir("krat-rar-ext")?;
        let archive_abs = std::path::absolute(&self.path)?;
        let mut args = vec![
            "x".to_string(),
            "-idq".to_string(),
            "-y".to_string(),
            "-o+".to_string(),
        ];
        if let Some(switch) = rar_password_switch(self.password.as_deref())? {
            args.push(switch);
        }
        args.push(archive_abs.to_string_lossy().to_string());
        args.push(format!(
            "{}{}",
            temp.path.display(),
            std::path::MAIN_SEPARATOR
        ));
        progress.emit(Progress {
            kind: "extract".into(),
            stage: "Extracting RAR archive with external RAR tool".into(),
            current_path: None,
            bytes_done: 0,
            bytes_total: 0,
            files_done: 0,
            files_total: self.info.entries.len() as u32,
            throughput_bps: 0.0,
            eta_secs: None,
            elapsed_secs: 0.0,
            message: None,
        });
        let (ok, stdout, stderr) = run_external_rar(tool, &args, cancel)?;
        if !ok {
            return Err(map_external_failure(
                &stderr,
                &stdout,
                self.password.as_deref(),
                "extracting",
            ));
        }
        let mut tree = Vec::new();
        walk_external_tree(&temp.path, &temp.path, &mut tree)?;
        let selected_files = tree
            .iter()
            .filter(|(name, _, kind)| {
                matches!(kind, ExternalKind::File) && external_wanted(&selection_owned, name)
            })
            .count() as u32;
        let bytes_total: u64 = tree
            .iter()
            .filter(|(name, _, kind)| {
                matches!(kind, ExternalKind::File) && external_wanted(&selection_owned, name)
            })
            .filter_map(|(_, path, _)| fs::symlink_metadata(path).ok().map(|m| m.len()))
            .sum();
        let reporter =
            ProgressReporter::new("extract", bytes_total, selected_files, progress.clone());
        reporter.set_stage("Extracting RAR archive (external tool)");
        fs::create_dir_all(&options.dest)?;
        let conflict = options.effective_conflict();
        let mut guard = BombGuard::new(self.limits.clone());
        let mut files_extracted = 0u32;
        let mut dirs_created = 0u32;
        let mut bytes_written = 0u64;
        let mut entries_skipped = 0u32;
        for (name, path, kind) in tree {
            let wanted = external_wanted(&selection_owned, &name);
            match kind {
                ExternalKind::Dir => {
                    if wanted {
                        if ensure_directory(&options.dest, &name)? {
                            dirs_created += 1;
                        }
                    } else {
                        entries_skipped += 1;
                    }
                }
                ExternalKind::Symlink => {
                    if !wanted {
                        entries_skipped += 1;
                        continue;
                    }
                    if !options.limits.allow_symlinks {
                        return Err(KratError::UnsafePath(format!(
                            "RAR link member '{}' is rejected by default (links are not extracted)",
                            name
                        )));
                    }
                    let target = fs::read_link(&path)?;
                    let target_str = target.to_string_lossy().to_string();
                    validate_symlink_target(&name, &target_str)?;
                    let meta = EntryMeta::file(name.clone(), target_str.len() as u64);
                    guard.check_entry(&meta)?;
                    guard.record_written(target_str.len() as u64)?;
                    if place_symlink(&options.dest, &name, &target_str, conflict)? {
                        files_extracted += 1;
                        bytes_written += target_str.len() as u64;
                        reporter.add_bytes(target_str.len() as u64, Some(&name));
                        reporter.add_file();
                    } else {
                        entries_skipped += 1;
                    }
                }
                ExternalKind::File => {
                    if !wanted {
                        entries_skipped += 1;
                        continue;
                    }
                    let size = fs::symlink_metadata(&path)?.len();
                    let meta = EntryMeta::file(name.clone(), size);
                    guard.check_entry(&meta)?;
                    match resolve_conflict_target(&options.dest, &name, conflict)? {
                        ConflictOutcome::Skip => {
                            entries_skipped += 1;
                        }
                        ConflictOutcome::Use(target) => {
                            guard.record_written(size)?;
                            ensure_external_parent_dirs(&options.dest, &name, &mut dirs_created)?;
                            let mut staged = StagedFile::create(&target, true)?;
                            let mut source = fs::File::open(&path)?;
                            let mut buf = [0u8; 64 * 1024];
                            loop {
                                if cancel.is_cancelled() {
                                    return Err(KratError::Cancelled);
                                }
                                let n = source.read(&mut buf)?;
                                if n == 0 {
                                    break;
                                }
                                staged.write_all(&buf[..n])?;
                            }
                            staged.commit()?;
                            files_extracted += 1;
                            bytes_written += size;
                            reporter.add_bytes(size, Some(&name));
                            reporter.add_file();
                        }
                    }
                }
            }
        }
        reporter.finish("Extraction complete");
        Ok(ExtractReport {
            format: Format::Rar,
            dest: options.dest.display().to_string(),
            files_extracted,
            dirs_created,
            bytes_written,
            entries_skipped,
            elapsed_ms: started.elapsed().as_millis() as u64,
            warnings,
        })
    }

    fn test_external(
        &self,
        tool: &Path,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<TestReport> {
        let started = Instant::now();
        cancel.check()?;
        let archive_abs = std::path::absolute(&self.path)?;
        let mut args = vec!["t".to_string(), "-idq".to_string(), "-y".to_string()];
        if let Some(switch) = rar_password_switch(self.password.as_deref())? {
            args.push(switch);
        }
        args.push(archive_abs.to_string_lossy().to_string());
        let reporter =
            ProgressReporter::new("test", 0, self.info.entries.len() as u32, progress.clone());
        reporter.set_stage("Verifying RAR archive with external RAR tool");
        let (ok, stdout, stderr) = run_external_rar(tool, &args, cancel)?;
        let failures = if ok {
            Vec::new()
        } else {
            let combined = format!("{stderr}\n{stdout}").to_ascii_lowercase();
            if combined.contains("password") || combined.contains("encrypted") {
                return Err(map_external_failure(
                    &stderr,
                    &stdout,
                    self.password.as_deref(),
                    "testing",
                ));
            }
            let detail = first_external_line(&stderr);
            vec![if detail.is_empty() {
                "external RAR tool reported an integrity failure".to_string()
            } else {
                detail
            }]
        };
        reporter.finish("Verification complete");
        Ok(TestReport {
            format: Format::Rar,
            ok: failures.is_empty(),
            files_checked: self.info.entries.len() as u32,
            bytes_verified: 0,
            failures,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
}

/// Find an external, user-installed RAR command-line tool. Krat never bundles
/// or downloads RARLAB binaries; creation is delegated to the licensed tool
/// the user already has (set `KRAT_RAR_BIN` to override PATH lookup).
pub fn rar_creator_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("KRAT_RAR_BIN") {
        let candidate = PathBuf::from(path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let names: &[&str] = if cfg!(windows) {
        &["rar.exe", "Rar.exe", "rar"]
    } else {
        &["rar", "rar.exe"]
    };
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    #[cfg(windows)]
    {
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(var) {
                let base = PathBuf::from(base);
                for candidate in [
                    base.join("WinRAR").join("Rar.exe"),
                    base.join("Programs").join("WinRAR").join("Rar.exe"),
                ] {
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }
    }
    None
}

pub fn rar_creator_available() -> bool {
    rar_creator_path().is_some()
}

fn rar_level_for(level: u8) -> u8 {
    match level {
        0 => 0,
        1 | 2 => 1,
        3 | 4 => 2,
        5 | 6 => 3,
        7 | 8 => 4,
        _ => 5,
    }
}

fn unique_rar_temp(destination: &Path) -> Result<PathBuf> {
    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    fs::create_dir_all(parent)?;
    let name = destination
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "archive".into());
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0..64u64 {
        let candidate = parent.join(format!(
            ".{name}.krat-rar-{}-{stamp}-{attempt}.rar",
            std::process::id()
        ));
        if fs::symlink_metadata(&candidate).is_err() {
            return Ok(candidate);
        }
    }
    Err(KratError::Io(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a temporary RAR archive path",
    )))
}

/// Create a `.rar` archive by invoking an external WinRAR/RAR command-line
/// tool. Krat does not include a RAR encoder; if the tool is not installed,
/// creation is refused with instructions. Passwords are not supported in this
/// external-tool path (use ZIP/7z/KGB/ZPAQ for encrypted archives).
pub fn create_rar(
    options: &CreateOptions,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<CreateReport> {
    let tool = rar_creator_path().ok_or_else(|| {
        KratError::UnsupportedFeature(
            "creating .rar archives needs the external WinRAR/RAR command-line tool (`rar`): RAR compression is proprietary and Krat does not bundle a RAR encoder. Install WinRAR/RAR (or set KRAT_RAR_BIN to the rar executable), or choose ZIP, 7z, KGB or ZPAQ.".into(),
        )
    })?;
    create_rar_with_tool(options, &tool, progress, cancel)
}

pub(crate) fn create_rar_with_tool(
    options: &CreateOptions,
    tool: &Path,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<CreateReport> {
    if options.format != Format::Rar {
        return Err(KratError::UnsupportedFeature(
            "RAR creation requires the RAR format".into(),
        ));
    }
    let password = options
        .password
        .as_deref()
        .filter(|value| !value.is_empty());
    if let Some(pwd) = password {
        if pwd.len() > 127 || pwd.chars().any(|c| c == '\0' || c.is_control()) {
            return Err(KratError::Other(
                "RAR password must be at most 127 characters without control characters".into(),
            ));
        }
    }
    if options.sources.is_empty() {
        return Err(KratError::Other(
            "no files or folders were selected for the RAR archive".into(),
        ));
    }
    let started = Instant::now();
    let destination = &options.destination;
    let collection = collect_sources(&options.sources, destination)?;
    if collection.entries.is_empty() {
        return Err(KratError::Other(
            "the selected sources contain nothing".into(),
        ));
    }
    let mut absolute_sources = Vec::with_capacity(options.sources.len());
    for source in &options.sources {
        let source_str = source.to_string_lossy();
        if source_str.contains('*') || source_str.contains('?') {
            return Err(KratError::UnsupportedFeature(format!(
                "RAR creation through the external tool does not accept wildcard characters in source paths: {source_str}"
            )));
        }
        let absolute = std::path::absolute(source)?;
        if !absolute.exists() {
            return Err(KratError::Io(io::Error::new(
                io::ErrorKind::NotFound,
                format!("source does not exist: {}", source.display()),
            )));
        }
        absolute_sources.push(absolute);
    }
    let temp_archive = unique_rar_temp(destination)?;
    let cleanup = |path: &Path| {
        let _ = fs::remove_file(path);
    };
    let level = rar_level_for(options.level.unwrap_or(5));
    let mut command = Command::new(tool);
    command.arg("a").arg(format!("-m{level}")).arg("-ma5");
    if let Some(pwd) = password {
        // RAR CLI only accepts passwords as switch arguments; -hp encrypts
        // headers and data. The password is never included in errors/reports.
        command.arg(format!("-hp{pwd}"));
    }
    command
        .arg("-r")
        .arg("-ep1")
        .arg("-idq")
        .arg("-y")
        .arg(&temp_archive)
        .args(&absolute_sources)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command.spawn().map_err(|err| {
        KratError::Io(io::Error::new(
            err.kind(),
            format!(
                "could not start external RAR tool {}: {err}",
                tool.display()
            ),
        ))
    })?;
    progress.emit(Progress {
        kind: "create".into(),
        stage: "Creating RAR archive with external RAR tool".into(),
        current_path: None,
        bytes_done: 0,
        bytes_total: collection.total_bytes,
        files_done: 0,
        files_total: collection.file_count,
        throughput_bps: 0.0,
        eta_secs: None,
        elapsed_secs: 0.0,
        message: None,
    });
    let status = loop {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            cleanup(&temp_archive);
            return Err(KratError::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(80)),
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                cleanup(&temp_archive);
                return Err(err.into());
            }
        }
    };
    if !status.success() {
        cleanup(&temp_archive);
        return Err(KratError::Other(format!(
            "external RAR tool ({}) failed with {status}. WinRAR/RAR must be installed and licensed; Krat does not bundle a RAR encoder.",
            tool.display()
        )));
    }
    let archive_size = match fs::metadata(&temp_archive) {
        Ok(meta) if meta.is_file() && meta.len() > 0 => meta.len(),
        Ok(_) => {
            cleanup(&temp_archive);
            return Err(KratError::Other(
                "external RAR tool did not create a non-empty archive".into(),
            ));
        }
        Err(err) => {
            cleanup(&temp_archive);
            return Err(err.into());
        }
    };
    if let Ok(meta) = fs::symlink_metadata(destination) {
        if meta.is_dir() {
            cleanup(&temp_archive);
            return Err(KratError::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} is a directory", destination.display()),
            )));
        }
        fs::remove_file(destination)?;
    }
    if let Err(err) = fs::rename(&temp_archive, destination) {
        cleanup(&temp_archive);
        return Err(err.into());
    }
    let elapsed_ms = started.elapsed().as_millis() as u64;
    progress.emit(Progress {
        kind: "create".into(),
        stage: "RAR archive written".into(),
        current_path: None,
        bytes_done: collection.total_bytes,
        bytes_total: collection.total_bytes.max(1),
        files_done: collection.file_count,
        files_total: collection.file_count,
        throughput_bps: 0.0,
        eta_secs: Some(0.0),
        elapsed_secs: started.elapsed().as_secs_f64(),
        message: None,
    });
    let ratio = if collection.total_bytes > 0 {
        archive_size as f64 / collection.total_bytes as f64
    } else {
        1.0
    };
    Ok(CreateReport {
        format: Format::Rar,
        destination: destination.to_string_lossy().to_string(),
        files: collection.file_count,
        dirs: collection.dir_count,
        bytes_in: collection.total_bytes,
        bytes_out: archive_size,
        ratio,
        elapsed_ms,
        warnings: collection.skipped,
    })
}

#[cfg(all(test, unix))]
mod create_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("krat-rar-create-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn external_rar_tool_invocation_and_report() {
        let dir = temp_dir("ok");
        let source = dir.join("hello.txt");
        fs::write(&source, b"hello rar external\n").unwrap();
        let tool = dir.join("fake-rar.sh");
        fs::write(
            &tool,
            "#!/bin/sh\nfor arg in \"$@\"; do case \"$arg\" in *.rar) archive=\"$arg\";; esac; done\nprintf 'FAKE-RAR-DATA' > \"$archive\"\nexit 0\n",
        )
        .unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        let destination = dir.join("out.rar");
        let options = CreateOptions::new(vec![source], destination.clone(), Format::Rar);
        let report =
            create_rar_with_tool(&options, &tool, &ProgressSink::none(), &CancelToken::new())
                .unwrap();
        assert_eq!(report.format, Format::Rar);
        assert_eq!(report.files, 1);
        assert_eq!(fs::read(&destination).unwrap(), b"FAKE-RAR-DATA");
        assert!(report.bytes_out > 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn external_rar_tool_failure_and_password_handling() {
        let dir = temp_dir("fail");
        let source = dir.join("hello.txt");
        fs::write(&source, b"data").unwrap();
        let tool = dir.join("failing-rar.sh");
        fs::write(&tool, "#!/bin/sh\nexit 2\n").unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        let destination = dir.join("out.rar");
        let mut options =
            CreateOptions::new(vec![source.clone()], destination.clone(), Format::Rar);
        let err = create_rar_with_tool(&options, &tool, &ProgressSink::none(), &CancelToken::new())
            .unwrap_err();
        assert!(matches!(err, KratError::Other(_)), "got {err:?}");
        assert!(!destination.exists());
        options.password = Some("secret pass".into());
        let err = create_rar_with_tool(&options, &tool, &ProgressSink::none(), &CancelToken::new())
            .unwrap_err();
        assert!(matches!(err, KratError::Other(_)), "got {err:?}");
        assert!(!err.to_string().contains("secret pass"));
        options.password = Some("bad\npassword".into());
        let err = create_rar_with_tool(&options, &tool, &ProgressSink::none(), &CancelToken::new())
            .unwrap_err();
        assert!(matches!(err, KratError::Other(_)), "got {err:?}");
        assert!(!destination.exists());

        // Fake tool records argv and writes the archive at $8 (a -mN -ma5 -hp... -r -ep1 -idq -y archive).
        fs::write(
            &tool,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$(dirname \"$0\")/args.txt\"\nfor arg in \"$@\"; do case \"$arg\" in *.rar) archive=\"$arg\";; esac; done\nprintf 'fake' > \"$archive\"\nexit 0\n",
        )
        .unwrap();
        let mut ok_options = CreateOptions::new(vec![source], destination.clone(), Format::Rar);
        ok_options.password = Some("secret pass".into());
        let report = create_rar_with_tool(
            &ok_options,
            &tool,
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(report.files, 1);
        let args = fs::read_to_string(dir.join("args.txt")).unwrap();
        assert!(args.contains("-ma5"), "{args}");
        assert!(args.contains("-hpsecret pass"), "{args}");
        assert!(!report.warnings.iter().any(|w| w.contains("secret pass")));
        let _ = fs::remove_dir_all(&dir);
    }
}

struct RarShared {
    dest: PathBuf,
    selection: Option<HashSet<String>>,
    conflict: ConflictPolicy,
    allow_symlinks: bool,
    guard: Mutex<BombGuard>,
    cancel: CancelToken,
    reporter: ProgressReporter,
    failure: Mutex<Option<KratError>>,
    files_extracted: AtomicU32,
    dirs_created: AtomicU32,
    bytes_written: AtomicU64,
    entries_skipped: AtomicU32,
}

impl RarShared {
    fn wants(&self, name: &str) -> bool {
        match &self.selection {
            Some(set) => set.contains(name),
            None => true,
        }
    }

    fn fail(&self, err: KratError) -> io::Error {
        let io_err = if matches!(err, KratError::Cancelled) {
            io::Error::new(io::ErrorKind::Interrupted, "operation cancelled")
        } else {
            io::Error::other(err.to_string())
        };
        let mut slot = self.failure.lock().unwrap();
        if slot.is_none() {
            *slot = Some(err);
        }
        io_err
    }
}

struct CurrentRarFile {
    staged: StagedFile,
    hasher: crc32fast::Hasher,
    name: String,
    written: u64,
}

struct CurrentRarLink {
    data: Vec<u8>,
    hasher: crc32fast::Hasher,
    name: String,
}

struct RarSink {
    shared: Arc<RarShared>,
    current: Option<CurrentRarFile>,
    link: Option<CurrentRarLink>,
}

impl RarSink {
    fn new(shared: Arc<RarShared>) -> Self {
        Self {
            shared,
            current: None,
            link: None,
        }
    }
}

const MAX_RAR_LINK_TARGET: u64 = 4096;

impl Sink for RarSink {
    fn begin(&mut self, entry: &RarEntry) -> io::Result<bool> {
        if self.shared.cancel.is_cancelled() {
            return Err(self.shared.fail(KratError::Cancelled));
        }
        let wanted = self.shared.wants(&entry.name);
        if entry.is_dir {
            if wanted {
                match ensure_directory(&self.shared.dest, &entry.name) {
                    Ok(created) => {
                        if created {
                            self.shared.dirs_created.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    Err(err) => return Err(self.shared.fail(err)),
                }
            } else {
                self.shared.entries_skipped.fetch_add(1, Ordering::Relaxed);
            }
            return Ok(false);
        }
        if entry.is_link {
            if !wanted {
                self.shared.entries_skipped.fetch_add(1, Ordering::Relaxed);
                return Ok(false);
            }
            if !self.shared.allow_symlinks {
                return Err(self.shared.fail(KratError::UnsafePath(format!(
                    "RAR link member '{}' is rejected by default",
                    entry.name
                ))));
            }
            if entry.size > MAX_RAR_LINK_TARGET {
                return Err(self.shared.fail(KratError::UnsafePath(format!(
                    "RAR link member '{}' has an oversized target ({} bytes)",
                    entry.name, entry.size
                ))));
            }
            if let Err(err) = sanitize_entry_path(&entry.name) {
                return Err(self.shared.fail(err));
            }
            self.link = Some(CurrentRarLink {
                data: Vec::with_capacity(entry.size as usize),
                hasher: crc32fast::Hasher::new(),
                name: entry.name.clone(),
            });
            return Ok(true);
        }
        if !wanted {
            self.shared.entries_skipped.fetch_add(1, Ordering::Relaxed);
            return Ok(false);
        }
        let policy = self.shared.conflict;
        let target = match resolve_conflict_target(&self.shared.dest, &entry.name, policy)
            .map_err(|e| io::Error::other(e.to_string()))?
        {
            ConflictOutcome::Skip => {
                self.shared.entries_skipped.fetch_add(1, Ordering::Relaxed);
                return Ok(false);
            }
            ConflictOutcome::Use(path) => path,
        };
        let result = (|| -> Result<StagedFile> {
            sanitize_entry_path(&entry.name).map_err(|e| match e {
                KratError::UnsafePath(msg) => {
                    KratError::UnsafePath(format!("entry '{}': {msg}", entry.name))
                }
                other => other,
            })?;
            StagedFile::create(&target, true)
        })();
        match result {
            Ok(staged) => {
                self.current = Some(CurrentRarFile {
                    staged,
                    hasher: crc32fast::Hasher::new(),
                    name: entry.name.clone(),
                    written: 0,
                });
                Ok(true)
            }
            Err(err) => Err(self.shared.fail(err)),
        }
    }

    fn data(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        if self.shared.cancel.is_cancelled() {
            return Err(self.shared.fail(KratError::Cancelled));
        }
        if let Some(link) = self.link.as_mut() {
            if link.data.len() as u64 + bytes.len() as u64 > MAX_RAR_LINK_TARGET {
                return Err(self.shared.fail(KratError::UnsafePath(format!(
                    "RAR link member '{}' target is too long",
                    link.name
                ))));
            }
            if let Err(err) = self
                .shared
                .guard
                .lock()
                .unwrap()
                .record_written(bytes.len() as u64)
            {
                return Err(self.shared.fail(err));
            }
            link.data.extend_from_slice(bytes);
            link.hasher.update(bytes);
            self.shared
                .reporter
                .add_bytes(bytes.len() as u64, Some(&link.name));
            return Ok(());
        }
        let Some(current) = self.current.as_mut() else {
            return Ok(());
        };
        if let Err(err) = self
            .shared
            .guard
            .lock()
            .unwrap()
            .record_written(bytes.len() as u64)
        {
            return Err(self.shared.fail(err));
        }
        if let Err(err) = current.staged.write_all(bytes) {
            return Err(self.shared.fail(err));
        }
        current.hasher.update(bytes);
        current.written += bytes.len() as u64;
        self.shared
            .reporter
            .add_bytes(bytes.len() as u64, Some(&current.name));
        Ok(())
    }

    fn end(&mut self, entry: &RarEntry) -> io::Result<()> {
        if let Some(link) = self.link.take() {
            if link.data.len() as u64 != entry.size {
                return Err(self.shared.fail(KratError::InvalidArchive(format!(
                    "size mismatch for link '{}' (expected {}, got {})",
                    entry.name,
                    entry.size,
                    link.data.len()
                ))));
            }
            if let Some(expected) = entry.crc32 {
                let actual = link.hasher.finalize();
                if actual != expected {
                    return Err(self.shared.fail(KratError::InvalidArchive(format!(
                        "CRC-32 mismatch for link '{}' (expected {expected:08x}, got {actual:08x})",
                        entry.name
                    ))));
                }
            }
            let target = match String::from_utf8(link.data) {
                Ok(target) => target,
                Err(_) => {
                    return Err(self.shared.fail(KratError::UnsafePath(format!(
                        "RAR link member '{}' target is not valid UTF-8",
                        entry.name
                    ))))
                }
            };
            if let Err(err) = validate_symlink_target(&entry.name, &target) {
                return Err(self.shared.fail(err));
            }
            match place_symlink(
                &self.shared.dest,
                &entry.name,
                &target,
                self.shared.conflict,
            ) {
                Ok(true) => {
                    self.shared.files_extracted.fetch_add(1, Ordering::Relaxed);
                    self.shared
                        .bytes_written
                        .fetch_add(target.len() as u64, Ordering::Relaxed);
                    self.shared.reporter.add_file();
                }
                Ok(false) => {
                    self.shared.entries_skipped.fetch_add(1, Ordering::Relaxed);
                }
                Err(err) => return Err(self.shared.fail(err)),
            }
            return Ok(());
        }
        let Some(current) = self.current.take() else {
            return Ok(());
        };
        if current.written != entry.size {
            return Err(self.shared.fail(KratError::InvalidArchive(format!(
                "size mismatch for '{}' (expected {}, got {})",
                entry.name, entry.size, current.written
            ))));
        }
        if let Some(expected) = entry.crc32 {
            let actual = current.hasher.finalize();
            if actual != expected {
                return Err(self.shared.fail(KratError::InvalidArchive(format!(
                    "CRC-32 mismatch for '{}' (expected {expected:08x}, got {actual:08x})",
                    entry.name
                ))));
            }
        }
        if let Err(err) = current.staged.commit() {
            return Err(self.shared.fail(err));
        }
        self.shared.files_extracted.fetch_add(1, Ordering::Relaxed);
        self.shared
            .bytes_written
            .fetch_add(current.written, Ordering::Relaxed);
        self.shared.reporter.add_file();
        Ok(())
    }
}

struct RarTestShared {
    guard: Mutex<BombGuard>,
    cancel: CancelToken,
    reporter: ProgressReporter,
    failure: Mutex<Option<KratError>>,
    files_checked: AtomicU32,
    bytes_verified: AtomicU64,
    failures: Mutex<Vec<String>>,
}

impl RarTestShared {
    fn fail(&self, err: KratError) -> io::Error {
        let io_err = if matches!(err, KratError::Cancelled) {
            io::Error::new(io::ErrorKind::Interrupted, "operation cancelled")
        } else {
            io::Error::other(err.to_string())
        };
        let mut slot = self.failure.lock().unwrap();
        if slot.is_none() {
            *slot = Some(err);
        }
        io_err
    }
}

struct RarTestSink {
    shared: Arc<RarTestShared>,
}

impl RarTestSink {
    fn new(shared: Arc<RarTestShared>) -> Self {
        Self { shared }
    }
}

impl Sink for RarTestSink {
    fn begin(&mut self, entry: &RarEntry) -> io::Result<bool> {
        if self.shared.cancel.is_cancelled() {
            return Err(self.shared.fail(KratError::Cancelled));
        }
        Ok(!entry.is_dir && !entry.is_link)
    }

    fn data(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        if self.shared.cancel.is_cancelled() {
            return Err(self.shared.fail(KratError::Cancelled));
        }
        if let Err(err) = self
            .shared
            .guard
            .lock()
            .unwrap()
            .record_written(bytes.len() as u64)
        {
            return Err(self.shared.fail(err));
        }
        self.shared
            .bytes_verified
            .fetch_add(bytes.len() as u64, Ordering::Relaxed);
        self.shared.reporter.add_bytes(bytes.len() as u64, None);
        Ok(())
    }

    fn end(&mut self, entry: &RarEntry) -> io::Result<()> {
        if !entry.is_dir && !entry.is_link {
            self.shared.files_checked.fetch_add(1, Ordering::Relaxed);
            self.shared.reporter.add_file();
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod external_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("krat-rar-external-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, body).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn fake_archive(dir: &Path) -> PathBuf {
        let archive = dir.join("legacy.rar");
        fs::write(&archive, b"Rar!\x1a\x07\x00fake").unwrap();
        archive
    }

    const BASIC_TOOL: &str = r#"#!/bin/sh
cmd="$1"; shift
printf '%s\n' "$cmd" "$@" >> "$(dirname "$0")/args.log"
if [ "$cmd" = "lb" ]; then
  printf 'hello.txt\nsub/inner.txt\n'
  exit 0
fi
if [ "$cmd" = "t" ]; then
  exit 0
fi
if [ "$cmd" = "x" ]; then
  for last; do :; done
  dest="$last"
  mkdir -p "$dest/sub"
  printf 'hello external\n' > "$dest/hello.txt"
  printf 'inner data\n' > "$dest/sub/inner.txt"
  exit 0
fi
exit 1
"#;

    #[test]
    fn external_fallback_lists_extracts_and_tests() {
        let dir = temp_dir("basic");
        let tool = script(&dir, "fake-rar.sh", BASIC_TOOL);
        let archive = fake_archive(&dir);
        let mut reader = RarReader::open_external(
            &archive,
            None,
            SecurityLimits::default(),
            tool.clone(),
            "RAR 1.4".into(),
        )
        .unwrap();
        assert_eq!(reader.info().entries.len(), 2);
        assert!(reader.info().format_label.contains("external"));
        assert!(reader.info().warnings.iter().any(|w| w.contains("RAR 1.4")));

        let out = dir.join("out");
        let report = reader
            .extract(
                &ExtractOptions::new(&out),
                &ProgressSink::none(),
                &CancelToken::new(),
            )
            .unwrap();
        assert_eq!(report.files_extracted, 2);
        assert_eq!(
            fs::read_to_string(out.join("hello.txt")).unwrap(),
            "hello external\n"
        );
        assert_eq!(
            fs::read_to_string(out.join("sub/inner.txt")).unwrap(),
            "inner data\n"
        );
        let test = reader
            .test(&ProgressSink::none(), &CancelToken::new())
            .unwrap();
        assert!(test.ok);
        assert_eq!(test.files_checked, 2);

        // Selection only extracts the requested file (and creates its parent).
        let selected = dir.join("selected");
        let mut options = ExtractOptions::new(&selected);
        options.selection = Some(vec!["sub/inner.txt".into()]);
        let report = reader
            .extract(&options, &ProgressSink::none(), &CancelToken::new())
            .unwrap();
        assert_eq!(report.files_extracted, 1);
        assert!(selected.join("sub/inner.txt").is_file());
        assert!(!selected.join("hello.txt").exists());

        let log = fs::read_to_string(dir.join("args.log")).unwrap();
        assert!(log.contains("x\n"), "{log}");
        assert!(log.contains("lb\n"), "{log}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn external_fallback_password_args_and_errors() {
        let dir = temp_dir("password");
        let tool = script(
            &dir,
            "password-rar.sh",
            r#"#!/bin/sh
cmd="$1"; shift
printf '%s\n' "$cmd" "$@" >> "$(dirname "$0")/args.log"
case " $* " in
  *" -psecret "*) ;;
  *) echo "Enter password" >&2; exit 1 ;;
esac
if [ "$cmd" = "lb" ]; then printf 'secret.txt\n'; exit 0; fi
if [ "$cmd" = "x" ]; then for last; do :; done; printf 'secret data\n' > "$last/secret.txt"; exit 0; fi
exit 0
"#,
        );
        let archive = fake_archive(&dir);
        let mut reader = RarReader::open_external(
            &archive,
            Some("secret".into()),
            SecurityLimits::default(),
            tool.clone(),
            "PKWARE strong encryption".into(),
        )
        .unwrap();
        let out = dir.join("out");
        reader
            .extract(
                &ExtractOptions::new(&out),
                &ProgressSink::none(),
                &CancelToken::new(),
            )
            .unwrap();
        assert_eq!(
            fs::read_to_string(out.join("secret.txt")).unwrap(),
            "secret data\n"
        );
        let log = fs::read_to_string(dir.join("args.log")).unwrap();
        assert!(log.contains("-psecret"), "{log}");

        // Missing password maps to PasswordRequired; wrong password to WrongPassword.
        let err = RarReader::open_external(
            &archive,
            None,
            SecurityLimits::default(),
            tool.clone(),
            "encrypted".into(),
        )
        .err()
        .unwrap();
        assert!(matches!(err, KratError::PasswordRequired), "got {err:?}");
        let err = RarReader::open_external(
            &archive,
            Some("wrong".into()),
            SecurityLimits::default(),
            tool,
            "encrypted".into(),
        )
        .err()
        .unwrap();
        assert!(matches!(err, KratError::WrongPassword), "got {err:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn external_fallback_rejects_unsafe_names_and_symlinks() {
        let dir = temp_dir("unsafe");
        let traversal_tool = script(
            &dir,
            "traversal-rar.sh",
            "#!/bin/sh\nif [ \"$1\" = \"lb\" ]; then printf '../escape.txt\\n'; exit 0; fi\nexit 1\n",
        );
        let archive = fake_archive(&dir);
        let err = RarReader::open_external(
            &archive,
            None,
            SecurityLimits::default(),
            traversal_tool,
            "old".into(),
        )
        .err()
        .unwrap();
        assert!(matches!(err, KratError::UnsafePath(_)), "got {err:?}");

        let link_tool = script(
            &dir,
            "link-rar.sh",
            r#"#!/bin/sh
if [ "$1" = "lb" ]; then printf 'hello.txt\nlink\n'; exit 0; fi
if [ "$1" = "x" ]; then
  for last; do :; done
  dest="$last"
  printf 'hello\n' > "$dest/hello.txt"
  ln -s hello.txt "$dest/link"
  exit 0
fi
exit 1
"#,
        );
        let mut reader = RarReader::open_external(
            &archive,
            None,
            SecurityLimits::default(),
            link_tool.clone(),
            "custom RarVM".into(),
        )
        .unwrap();
        let err = reader
            .extract(
                &ExtractOptions::new(dir.join("denied")),
                &ProgressSink::none(),
                &CancelToken::new(),
            )
            .unwrap_err();
        assert!(matches!(err, KratError::UnsafePath(_)), "got {err:?}");

        let mut options = ExtractOptions::new(dir.join("allowed"));
        options.limits.allow_symlinks = true;
        reader
            .extract(&options, &ProgressSink::none(), &CancelToken::new())
            .unwrap();
        let link = dir.join("allowed/link");
        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read_link(&link).unwrap(), Path::new("hello.txt"));
        let _ = fs::remove_dir_all(&dir);
    }
}
