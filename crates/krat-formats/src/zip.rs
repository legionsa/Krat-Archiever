use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use krat_core::{
    collect_sources, sanitize_entry_path, validate_symlink_target, ArchiveInfo, BombGuard,
    CancelToken, CreateOptions, CreateReport, EntryMeta, ExtractOptions, ExtractReport, Format,
    KratError, OpenOptions, ProgressReporter, ProgressSink, Result, SecurityLimits,
    SourceCollection, StagedFile, TestReport,
};
use zip::read::ZipFileEntry;
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, DateTime, ZipArchive, ZipWriter};

use crate::util::{
    check_destination, civil_to_unix, ensure_directory, is_wanted, make_selection, place_symlink,
    resolve_conflict_target, ConflictOutcome,
};

pub(crate) fn map_zip_err(err: ZipError) -> KratError {
    match err {
        ZipError::Io(e) => KratError::Io(e),
        ZipError::InvalidPassword => KratError::WrongPassword,
        ZipError::UnsupportedArchive(msg) if msg == ZipError::PASSWORD_REQUIRED => {
            KratError::PasswordRequired
        }
        ZipError::UnsupportedArchive(msg) => KratError::UnsupportedFeature(format!("ZIP: {msg}")),
        ZipError::CompressionMethodNotSupported(method) => KratError::UnsupportedFeature(format!(
            "ZIP compression method {method} is not supported"
        )),
        ZipError::InvalidArchive(msg) => KratError::InvalidArchive(format!("ZIP: {msg}")),
        ZipError::FileNotFound => KratError::InvalidArchive("ZIP entry was not found".into()),
        ZipError::DecompressedSizeLimitExceeded { size, limit } => KratError::BombGuard(format!(
            "ZIP declares {size} total decompressed bytes, above the {limit}-byte limit"
        )),
        ZipError::DecompressedSizeUnknown => {
            KratError::InvalidArchive("ZIP decompressed size is unknown".into())
        }
        other => KratError::InvalidArchive(format!("ZIP: {other}")),
    }
}

fn method_label(method: &CompressionMethod) -> String {
    match method {
        CompressionMethod::Stored => "Stored".into(),
        CompressionMethod::Deflated => "Deflate".into(),
        CompressionMethod::Bzip2 => "BZip2".into(),
        CompressionMethod::Zstd => "Zstd".into(),
        CompressionMethod::Lzma => "LZMA".into(),
        CompressionMethod::Xz => "XZ".into(),
        CompressionMethod::Ppmd => "PPMd".into(),
        CompressionMethod::Deflate64 => "Deflate64".into(),
        CompressionMethod::Aes => "AES".into(),
        other => format!("{other:?}"),
    }
}

fn zip_time_to_unix(time: Option<DateTime>) -> Option<i64> {
    let dt = time?;
    civil_to_unix(
        dt.year() as i64,
        dt.month() as i64,
        dt.day() as i64,
        dt.hour() as i64,
        dt.minute() as i64,
        dt.second() as i64,
    )
}

#[allow(deprecated)]
fn meta_from_entry(entry: &ZipFileEntry<'_>) -> EntryMeta {
    let path = entry
        .name()
        .map(|n| n.into_owned())
        .unwrap_or_else(|_| String::from_utf8_lossy(entry.name_raw()).into_owned());
    let method = entry.compression();
    let mut meta = if entry.is_dir() {
        EntryMeta::dir(path)
    } else {
        let mut meta = EntryMeta::file(path, entry.size());
        meta.crc32 = Some(entry.crc32());
        meta
    };
    meta.compressed_size = Some(entry.compressed_size());
    meta.is_symlink = entry.is_symlink();
    meta.encrypted = entry.encrypted();
    meta.method = Some(method_label(&method));
    meta.modified = zip_time_to_unix(entry.last_modified());
    if let CompressionMethod::Unsupported(code) = method {
        meta.supported = false;
        meta.unsupported_reason = Some(format!("unsupported compression method {code}"));
    }
    meta
}

pub struct ZipReader {
    path: PathBuf,
    info: ArchiveInfo,
    password: Option<String>,
    limits: SecurityLimits,
}

impl ZipReader {
    pub fn open(path: &Path, options: OpenOptions) -> Result<Self> {
        let file = File::open(path)?;
        let archive = ZipArchive::new(file).map_err(map_zip_err)?;
        let archive_size = fs::metadata(path)?.len();
        let mut entries = Vec::with_capacity(archive.len());
        let mut total_size = 0u64;
        let mut total_compressed = 0u64;
        let mut encrypted = false;
        for index in 0..archive.len() {
            let entry = archive.by_index_data(index).map_err(map_zip_err)?;
            let meta = meta_from_entry(&entry);
            total_size = total_size.saturating_add(meta.size);
            total_compressed = total_compressed.saturating_add(meta.compressed_size.unwrap_or(0));
            encrypted |= meta.encrypted;
            entries.push(meta);
        }
        let comment = {
            let raw = archive.comment();
            if raw.is_empty() {
                None
            } else {
                Some(String::from_utf8_lossy(raw).into_owned())
            }
        };
        let info = ArchiveInfo {
            format: Format::Zip,
            format_label: "ZIP".into(),
            path: path.display().to_string(),
            archive_size,
            entries,
            total_size,
            total_compressed: Some(total_compressed),
            encrypted,
            solid: false,
            comment,
            warnings: Vec::new(),
        };
        Ok(Self {
            path: path.to_path_buf(),
            info,
            password: options.password.filter(|p| !p.is_empty()),
            limits: options.limits,
        })
    }

    pub fn info(&self) -> &ArchiveInfo {
        &self.info
    }

    fn open_entry<'a>(
        archive: &'a mut ZipArchive<File>,
        index: usize,
        meta: &EntryMeta,
        password: Option<&str>,
    ) -> Result<zip::read::ZipFile<'a, File>> {
        if meta.encrypted {
            let password = password.ok_or(KratError::PasswordRequired)?;
            archive
                .by_index_decrypt(index, password.as_bytes())
                .map_err(map_zip_err)
        } else {
            archive.by_index(index).map_err(map_zip_err)
        }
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
            if meta.is_symlink
                && is_wanted(&selection, &meta.path)
                && !options.limits.allow_symlinks
            {
                return Err(KratError::UnsafePath(format!(
                    "archive contains symbolic link '{}'; symlinks are rejected by default",
                    meta.path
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

        let mut archive = ZipArchive::new(File::open(&self.path)?).map_err(map_zip_err)?;
        fs::create_dir_all(&options.dest)?;

        let selected_files = self
            .info
            .entries
            .iter()
            .filter(|e| !e.is_dir && is_wanted(&selection, &e.path))
            .count() as u32;
        let bytes_total: u64 = self
            .info
            .entries
            .iter()
            .filter(|e| !e.is_dir && is_wanted(&selection, &e.path))
            .map(|e| e.size)
            .sum();
        let reporter =
            ProgressReporter::new("extract", bytes_total, selected_files, progress.clone());
        reporter.set_stage("Extracting ZIP entries");

        let policy = options.effective_conflict();

        let mut files_extracted = 0u32;
        let mut dirs_created = 0u32;
        let mut bytes_written = 0u64;
        let mut entries_skipped = 0u32;
        let mut buf = vec![0u8; 128 * 1024];

        for (index, meta) in self.info.entries.iter().enumerate() {
            cancel.check()?;
            if !is_wanted(&selection, &meta.path) {
                entries_skipped += 1;
                continue;
            }
            if !meta.supported {
                return Err(KratError::UnsupportedFeature(format!(
                    "entry '{}' cannot be extracted: {}",
                    meta.path,
                    meta.unsupported_reason
                        .clone()
                        .unwrap_or_else(|| "unsupported feature".into())
                )));
            }
            if meta.is_dir {
                if ensure_directory(&options.dest, &meta.path)? {
                    dirs_created += 1;
                }
                continue;
            }
            if meta.is_symlink {
                let mut entry =
                    Self::open_entry(&mut archive, index, meta, self.password.as_deref())?;
                let mut target = Vec::new();
                entry.by_ref().take(64 * 1024).read_to_end(&mut target)?;
                let target = String::from_utf8_lossy(&target)
                    .trim_end_matches('\0')
                    .to_string();
                validate_symlink_target(&meta.path, &target)?;
                match place_symlink(&options.dest, &meta.path, &target, policy)? {
                    true => {
                        files_extracted += 1;
                        reporter.add_file();
                    }
                    false => entries_skipped += 1,
                }
                continue;
            }

            let mut entry = Self::open_entry(&mut archive, index, meta, self.password.as_deref())?;
            let target_path = match resolve_conflict_target(&options.dest, &meta.path, policy)? {
                ConflictOutcome::Skip => {
                    entries_skipped += 1;
                    continue;
                }
                ConflictOutcome::Use(path) => path,
            };
            let mut staged = StagedFile::create(&target_path, true)?;
            let mut hasher = crc32fast::Hasher::new();
            let mut written = 0u64;
            loop {
                cancel.check()?;
                let n = match entry.read(&mut buf) {
                    Ok(n) => n,
                    Err(e) => {
                        if meta.encrypted {
                            return Err(KratError::InvalidArchive(format!(
                                "failed to read encrypted ZIP entry '{}' (wrong password or corrupted data): {e}",
                                meta.path
                            )));
                        }
                        return Err(KratError::Io(e));
                    }
                };
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                guard.record_written(n as u64)?;
                staged.write_all(&buf[..n])?;
                written += n as u64;
                reporter.add_bytes(n as u64, Some(&meta.path));
            }
            if written != meta.size {
                return Err(KratError::InvalidArchive(format!(
                    "size mismatch for '{}' (expected {}, got {written})",
                    meta.path, meta.size
                )));
            }
            if let Some(expected) = meta.crc32 {
                let actual = hasher.finalize();
                if actual != expected {
                    return Err(KratError::InvalidArchive(format!(
                        "CRC-32 mismatch for '{}' (expected {expected:08x}, got {actual:08x}); wrong password or corrupted archive",
                        meta.path
                    )));
                }
            }
            staged.commit()?;
            files_extracted += 1;
            bytes_written += written;
            reporter.add_file();
        }

        reporter.finish("Extraction complete");
        Ok(ExtractReport {
            format: Format::Zip,
            dest: options.dest.display().to_string(),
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
        let mut archive = ZipArchive::new(File::open(&self.path)?).map_err(map_zip_err)?;
        let file_count = self.info.entries.iter().filter(|e| !e.is_dir).count() as u32;
        let reporter =
            ProgressReporter::new("test", self.info.total_size, file_count, progress.clone());
        reporter.set_stage("Verifying ZIP entries");
        let mut files_checked = 0u32;
        let mut bytes_verified = 0u64;
        let mut failures = Vec::new();
        let mut buf = vec![0u8; 128 * 1024];

        for (index, meta) in self.info.entries.iter().enumerate() {
            cancel.check()?;
            if meta.is_dir {
                continue;
            }
            files_checked += 1;
            if !meta.supported {
                failures.push(format!(
                    "{}: {}",
                    meta.path,
                    meta.unsupported_reason
                        .clone()
                        .unwrap_or_else(|| "unsupported compression method".into())
                ));
                reporter.add_file();
                continue;
            }
            let mut entry =
                match Self::open_entry(&mut archive, index, meta, self.password.as_deref()) {
                    Ok(entry) => entry,
                    Err(KratError::WrongPassword) => return Err(KratError::WrongPassword),
                    Err(KratError::PasswordRequired) => return Err(KratError::PasswordRequired),
                    Err(e) => {
                        failures.push(format!("{}: {e}", meta.path));
                        reporter.add_file();
                        continue;
                    }
                };
            let mut hasher = crc32fast::Hasher::new();
            let mut read_total = 0u64;
            let mut read_failed = None;
            loop {
                cancel.check()?;
                match entry.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        guard.record_written(n as u64)?;
                        hasher.update(&buf[..n]);
                        read_total += n as u64;
                        bytes_verified += n as u64;
                        reporter.add_bytes(n as u64, Some(&meta.path));
                    }
                    Err(e) => {
                        read_failed = Some(e.to_string());
                        break;
                    }
                }
            }
            if let Some(err) = read_failed {
                failures.push(format!("{}: read failed: {err}", meta.path));
            } else {
                if read_total != meta.size {
                    failures.push(format!(
                        "{}: size mismatch (expected {}, got {read_total})",
                        meta.path, meta.size
                    ));
                }
                if let Some(expected) = meta.crc32 {
                    let actual = hasher.finalize();
                    if actual != expected {
                        failures.push(format!(
                            "{}: CRC-32 mismatch (expected {expected:08x}, got {actual:08x})",
                            meta.path
                        ));
                    }
                }
            }
            reporter.add_file();
        }
        reporter.finish("Verification complete");
        Ok(TestReport {
            format: Format::Zip,
            ok: failures.is_empty(),
            files_checked,
            bytes_verified,
            failures,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
}

pub(crate) fn unix_to_zip_datetime(unix: i64) -> Option<DateTime> {
    if unix <= 0 {
        return None;
    }
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = (y + if m <= 2 { 1 } else { 0 }) as u16;
    let hour = (secs / 3_600) as u8;
    let minute = ((secs % 3_600) / 60) as u8;
    let second = (secs % 60) as u8;
    DateTime::from_date_and_time(year, m as u8, d as u8, hour, minute, second).ok()
}

pub fn create_zip(
    options: &CreateOptions,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<CreateReport> {
    let started = Instant::now();
    cancel.check()?;
    let collection = collect_sources(&options.sources, &options.destination)?;
    check_destination(&options.destination)?;
    let password = options.effective_password().map(str::to_string);
    let level = options.effective_level().min(9) as i64;

    let use_parallel = password.is_none() && level > 0;
    if use_parallel {
        return create_zip_parallel(options, &collection, progress, cancel, started);
    }

    let result = (|| -> Result<()> {
        let file = File::create(&options.destination)?;
        let mut zip = ZipWriter::new(file).set_auto_large_file();
        let reporter = ProgressReporter::new(
            "create",
            collection.total_bytes,
            collection.file_count,
            progress.clone(),
        );
        reporter.set_stage("Writing ZIP entries");
        let mut buf = vec![0u8; 256 * 1024];

        for source in &collection.entries {
            cancel.check()?;
            let mtime = fs::metadata(&source.source_path)
                .ok()
                .and_then(|m| m.modified().ok())
                .map(krat_core::system_time_to_unix)
                .and_then(unix_to_zip_datetime);
            if source.is_dir {
                let mut file_options = SimpleFileOptions::default()
                    .compression_method(CompressionMethod::Stored)
                    .unix_permissions(0o755);
                if let Some(dt) = mtime {
                    file_options = file_options.last_modified_time(dt);
                }
                zip.add_directory(source.archive_path.trim_end_matches('/'), file_options)
                    .map_err(map_zip_err)?;
                continue;
            }
            let (method, compression_level) = if level <= 0 {
                (CompressionMethod::Stored, None)
            } else {
                (CompressionMethod::Deflated, Some(level.clamp(1, 9)))
            };
            let mut file_options = SimpleFileOptions::default()
                .compression_method(method)
                .compression_level(compression_level)
                .unix_permissions(0o644);
            if let Some(dt) = mtime {
                file_options = file_options.last_modified_time(dt);
            }
            if let Some(password) = password.as_deref() {
                file_options = file_options.with_aes_encryption(AesMode::Aes256, password);
            }
            zip.start_file(source.archive_path.clone(), file_options)
                .map_err(map_zip_err)?;
            let mut input = File::open(&source.source_path)?;
            loop {
                if cancel.is_cancelled() {
                    return Err(KratError::Cancelled);
                }
                let n = input.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                zip.write_all(&buf[..n]).map_err(KratError::Io)?;
                reporter.add_bytes(n as u64, Some(&source.archive_path));
            }
            reporter.add_file();
        }
        zip.finish().map_err(map_zip_err)?;
        reporter.finish("Archive written");
        Ok(())
    })();

    if let Err(err) = result {
        let _ = fs::remove_file(&options.destination);
        return Err(err);
    }
    let bytes_out = fs::metadata(&options.destination)?.len();
    let ratio = if collection.total_bytes > 0 {
        bytes_out as f64 / collection.total_bytes as f64
    } else {
        0.0
    };
    Ok(CreateReport {
        format: Format::Zip,
        destination: options.destination.display().to_string(),
        files: collection.file_count,
        dirs: collection.dir_count,
        bytes_in: collection.total_bytes,
        bytes_out,
        ratio,
        elapsed_ms: started.elapsed().as_millis() as u64,
        warnings: collection.skipped,
    })
}

fn create_zip_parallel(
    options: &CreateOptions,
    collection: &SourceCollection,
    progress: &ProgressSink,
    cancel: &CancelToken,
    started: Instant,
) -> Result<CreateReport> {
    cancel.check()?;
    let level = options.effective_level().min(9) as i64;
    let compression_level = level.clamp(1, 9);

    let file = File::create(&options.destination)?;
    let mut zip = ZipWriter::new(file).set_auto_large_file();
    let reporter = ProgressReporter::new(
        "create",
        collection.total_bytes,
        collection.file_count,
        progress.clone(),
    );
    reporter.set_stage("Writing ZIP entries (parallel)");

    for source in &collection.entries {
        cancel.check()?;
        if source.is_dir {
            let mtime = fs::metadata(&source.source_path)
                .ok()
                .and_then(|m| m.modified().ok())
                .map(krat_core::system_time_to_unix)
                .and_then(unix_to_zip_datetime);
            let mut file_options = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Stored)
                .unix_permissions(0o755);
            if let Some(dt) = mtime {
                file_options = file_options.last_modified_time(dt);
            }
            zip.add_directory(source.archive_path.trim_end_matches('/'), file_options)
                .map_err(map_zip_err)?;
        }
    }

    let file_entries: Vec<(String, PathBuf, SimpleFileOptions)> = collection
        .entries
        .iter()
        .filter(|s| !s.is_dir)
        .map(|source| {
            let mtime = fs::metadata(&source.source_path)
                .ok()
                .and_then(|m| m.modified().ok())
                .map(krat_core::system_time_to_unix)
                .and_then(unix_to_zip_datetime);
            let mut file_options = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .compression_level(Some(compression_level))
                .unix_permissions(0o644);
            if let Some(dt) = mtime {
                file_options = file_options.last_modified_time(dt);
            }
            (
                source.archive_path.clone(),
                source.source_path.clone(),
                file_options,
            )
        })
        .collect();

    if !file_entries.is_empty() {
        zip.par_append_from_paths(file_entries)
            .map_err(map_zip_err)?;
    }

    if cancel.is_cancelled() {
        let _ = fs::remove_file(&options.destination);
        return Err(KratError::Cancelled);
    }

    zip.finish().map_err(map_zip_err)?;
    reporter.finish("Archive written");

    let bytes_out = fs::metadata(&options.destination)?.len();
    let ratio = if collection.total_bytes > 0 {
        bytes_out as f64 / collection.total_bytes as f64
    } else {
        0.0
    };
    Ok(CreateReport {
        format: Format::Zip,
        destination: options.destination.display().to_string(),
        files: collection.file_count,
        dirs: collection.dir_count,
        bytes_in: collection.total_bytes,
        bytes_out,
        ratio,
        elapsed_ms: started.elapsed().as_millis() as u64,
        warnings: collection.skipped.clone(),
    })
}
