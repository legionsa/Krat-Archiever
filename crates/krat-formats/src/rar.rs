use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use krat_core::{
    sanitize_entry_path, system_time_to_unix, validate_symlink_target, ArchiveInfo, BombGuard,
    CancelToken, CreateOptions, CreateReport, EntryMeta, ExtractOptions, ExtractReport, Format,
    KratError, OpenOptions, ProgressReporter, ProgressSink, Result, SecurityLimits, StagedFile,
    TestReport,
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
        rarchive::Error::OldFormat => {
            KratError::UnsupportedFeature("RAR 1.3 / 1.4 archives are not supported".into())
        }
        rarchive::Error::Unsupported(what) => KratError::UnsupportedFeature(format!("RAR: {what}")),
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

pub struct RarReader {
    path: PathBuf,
    info: ArchiveInfo,
    password: Option<String>,
    limits: SecurityLimits,
}

impl RarReader {
    pub fn open(path: &Path, options: OpenOptions) -> Result<Self> {
        let password = options.password.filter(|p| !p.is_empty());
        let archive =
            Archive::open_with_password(path, password.as_deref()).map_err(map_rar_err)?;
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
}

pub fn create_rar(
    _options: &CreateOptions,
    _progress: &ProgressSink,
    _cancel: &CancelToken,
) -> Result<CreateReport> {
    Err(KratError::UnsupportedFeature(
        "creating .rar archives is intentionally not supported: the RAR compression algorithm is proprietary and RARLAB's license forbids using UnRAR code to build a RAR encoder".into(),
    ))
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
