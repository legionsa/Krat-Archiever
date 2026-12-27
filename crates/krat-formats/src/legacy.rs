//! Read-only support for legacy archive formats backed by `unarc-rs` (MIT OR
//! Apache-2.0). Krat only consumes these archives; creation and updates are
//! rejected in [`crate::create_archive`] and [`crate::update_archive`].
//!
//! The reader delegates parsing/decompression to `unarc-rs` but owns Krat's
//! path sanitization, conflict policy, bomb guard, staging, and reporting.

use std::fs::{self, File};
use std::io::{self, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use krat_core::{
    sanitize_entry_path, validate_symlink_target, ArchiveInfo, ArchiveReader, BombGuard,
    CancelToken, EntryMeta, ExtractOptions, ExtractReport, Format, KratError, OpenOptions,
    ProgressReporter, ProgressSink, Result, SecurityLimits, TestReport,
};
use unarc_rs::error::ArchiveError;
use unarc_rs::unified::{
    ArchiveEntry, ArchiveEntryKind, ArchiveFormat, ArchiveOptions, UnifiedArchive,
};

use crate::util::{
    ensure_directory, is_wanted, make_selection, place_symlink, resolve_conflict_target,
    ConflictOutcome,
};

/// Reader for LHA/LZH, ARJ, ZOO, ARC/PAK, and CAB archives.
pub struct LegacyReader {
    path: PathBuf,
    krat_format: Format,
    info: ArchiveInfo,
    password: Option<String>,
    limits: SecurityLimits,
}

impl LegacyReader {
    /// Open a legacy archive and collect its metadata.
    pub fn open(path: &Path, options: OpenOptions, format: Format) -> Result<Self> {
        let unarc_format = unarc_archive_format(format).ok_or_else(|| {
            KratError::UnsupportedFeature(format!(
                "{} is not supported by the legacy reader",
                format.label()
            ))
        })?;
        let reader = LegacyReader {
            path: path.to_path_buf(),
            krat_format: format,
            info: ArchiveInfo {
                format,
                format_label: format.label().to_string(),
                path: path.display().to_string(),
                archive_size: 0,
                entries: Vec::new(),
                total_size: 0,
                total_compressed: None,
                encrypted: false,
                solid: false,
                comment: None,
                warnings: Vec::new(),
            },
            password: options.password,
            limits: options.limits,
        };
        let info = reader.read_info(unarc_format)?;
        Ok(LegacyReader { info, ..reader })
    }

    fn open_unified(&self) -> Result<UnifiedArchive<BufReader<File>>> {
        let format = self.unarc_format();
        let file = BufReader::new(File::open(&self.path)?);
        UnifiedArchive::open_with_format_and_options(file, format, self.read_options())
            .map_err(map_archive_error)
    }

    fn unarc_format(&self) -> ArchiveFormat {
        unarc_archive_format(self.krat_format)
            .expect("legacy reader constructed with a known format")
    }

    fn read_options(&self) -> ArchiveOptions {
        let mut options = ArchiveOptions::new()
            .with_verify_crc(true)
            .with_max_entry_size(Some(self.limits.max_entry_bytes))
            .with_max_total_size(Some(self.limits.max_total_bytes));
        if let Some(password) = &self.password {
            options = options.with_password(password.clone());
        }
        options
    }

    fn read_info(&self, format: ArchiveFormat) -> Result<ArchiveInfo> {
        let file = BufReader::new(File::open(&self.path)?);
        let mut archive =
            UnifiedArchive::open_with_format_and_options(file, format, self.read_options())
                .map_err(map_archive_error)?;
        let entries = archive.entries().map_err(map_archive_error)?;
        let mut metas = Vec::with_capacity(entries.len());
        let mut total_size = 0u64;
        let mut encrypted = false;
        let mut symlinks = 0usize;
        for entry in &entries {
            let meta = entry_meta(entry);
            if !meta.is_dir {
                total_size = total_size.saturating_add(meta.size);
            }
            encrypted |= meta.encrypted;
            symlinks += usize::from(meta.is_symlink);
            metas.push(meta);
        }
        let archive_size = fs::metadata(&self.path).map(|meta| meta.len()).unwrap_or(0);
        let mut warnings = Vec::new();
        if encrypted {
            warnings.push(
                "archive contains encrypted entries; provide a password to extract or test them"
                    .to_string(),
            );
        }
        if symlinks > 0 {
            warnings.push(format!(
                "archive contains {symlinks} link entr{}; extraction rejects links unless limits.allow_symlinks is set",
                if symlinks == 1 { "y" } else { "ies" }
            ));
        }
        Ok(ArchiveInfo {
            format: self.krat_format,
            format_label: self.krat_format.label().to_string(),
            path: self.path.display().to_string(),
            archive_size,
            entries: metas,
            total_size,
            total_compressed: None,
            encrypted,
            solid: false,
            comment: None,
            warnings,
        })
    }
}

fn unarc_archive_format(format: Format) -> Option<ArchiveFormat> {
    match format {
        Format::Lha => Some(ArchiveFormat::Lha),
        Format::Arj => Some(ArchiveFormat::Arj),
        Format::Zoo => Some(ArchiveFormat::Zoo),
        Format::Arc | Format::Pak => Some(ArchiveFormat::Arc),
        Format::Cab => Some(ArchiveFormat::Cab),
        _ => None,
    }
}

fn entry_meta(entry: &ArchiveEntry) -> EntryMeta {
    let kind = entry.kind();
    let mut meta = if kind == ArchiveEntryKind::Directory {
        EntryMeta::dir(entry.name())
    } else {
        EntryMeta::file(entry.name(), entry.original_size())
    };
    meta.compressed_size = Some(entry.compressed_size());
    meta.method = Some(normalize_method(entry.compression_method()));
    meta.modified = entry.modified_time().and_then(|dt| {
        crate::util::civil_to_unix(
            dt.year() as i64,
            dt.month() as i64,
            dt.day() as i64,
            dt.hour() as i64,
            dt.minute() as i64,
            dt.second() as i64,
        )
    });
    meta.is_symlink = matches!(
        kind,
        ArchiveEntryKind::SymbolicLink | ArchiveEntryKind::HardLink
    );
    meta.encrypted = entry.is_encrypted();
    meta
}

fn normalize_method(method: &str) -> String {
    // `unarc-rs` exposes LHA methods through the delharc enum's Debug naming.
    let mapped = match method {
        "Lhd" => "-lhd-",
        "Lh0" => "-lh0-",
        "Lh1" => "-lh1-",
        "Lh4" => "-lh4-",
        "Lh5" => "-lh5-",
        "Lh6" => "-lh6-",
        "Lh7" => "-lh7-",
        "Lhx" => "-lhx-",
        "Lzs" => "-lzs-",
        "Lz4" => "-lz4-",
        "Lz5" => "-lz5-",
        "Pm0" => "-pm0-",
        "Pm1" => "-pm1-",
        "Pm2" => "-pm2-",
        _ => method,
    };
    mapped.to_string()
}

fn map_archive_error(err: ArchiveError) -> KratError {
    match err {
        ArchiveError::Io(err) => KratError::Io(err),
        ArchiveError::UnsupportedFormat(message) => KratError::UnsupportedFeature(message),
        ArchiveError::InvalidHeader { format } => {
            KratError::InvalidArchive(format!("{format} header is invalid or corrupted"))
        }
        ArchiveError::CorruptedEntry {
            format,
            entry_name,
            reason,
        } => KratError::InvalidArchive(format!(
            "{format} entry '{entry_name}' is corrupted: {reason}"
        )),
        ArchiveError::IndexMismatch(message) => {
            KratError::InvalidArchive(format!("entry index mismatch: {message}"))
        }
        ArchiveError::CrcMismatch { entry, .. } => {
            KratError::InvalidArchive(format!("CRC mismatch for '{entry}'"))
        }
        ArchiveError::DecompressionFailed { entry, reason } => {
            KratError::InvalidArchive(format!("failed to decompress '{entry}': {reason}"))
        }
        ArchiveError::UnsupportedMethod { format, method } => KratError::UnsupportedFeature(
            format!("{format} does not support compression method '{method}'"),
        ),
        ArchiveError::PasswordRequired { .. } => KratError::PasswordRequired,
        ArchiveError::EncryptionRequired { .. } => KratError::PasswordRequired,
        ArchiveError::InvalidPassword { .. } => KratError::WrongPassword,
        ArchiveError::ExternalLibrary { library, message } => {
            KratError::InvalidArchive(format!("{library} error: {message}"))
        }
        ArchiveError::SizeLimitExceeded { entry, limit } => KratError::LimitExceeded(format!(
            "entry '{entry}' exceeds the size limit of {limit} bytes"
        )),
    }
}

struct StagedWriter<'a> {
    staged: &'a mut krat_core::StagedFile,
}

impl<'a> StagedWriter<'a> {
    fn new(staged: &'a mut krat_core::StagedFile) -> Self {
        Self { staged }
    }
}

impl Write for StagedWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.staged.write_all(buf).map_err(io::Error::other)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.staged.file_mut().map_err(io::Error::other)?.flush()
    }
}

#[derive(Default)]
struct CountingSink {
    bytes: u64,
}

impl Write for CountingSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes = self.bytes.saturating_add(buf.len() as u64);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl ArchiveReader for LegacyReader {
    fn info(&self) -> &ArchiveInfo {
        &self.info
    }

    fn extract(
        &mut self,
        options: &ExtractOptions,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ExtractReport> {
        let started = Instant::now();
        cancel.check()?;
        let selection = make_selection(&options.selection);
        let conflict = options.effective_conflict();

        // First pass: validate every declared entry before touching the
        // destination, and collect the metadata needed for the second pass.
        let mut probe = self.open_unified()?;
        let entries = probe.entries().map_err(map_archive_error)?;
        drop(probe);

        let mut guard = BombGuard::new(self.limits.clone());
        let mut all_metas: Vec<EntryMeta> = Vec::with_capacity(entries.len());
        let mut selected: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut bytes_total = 0u64;
        let mut files_total = 0u32;
        let mut warnings = Vec::new();

        for entry in &entries {
            let meta = entry_meta(entry);
            sanitize_entry_path(&meta.path).map_err(|err| match err {
                KratError::UnsafePath(message) => {
                    KratError::UnsafePath(format!("entry '{}': {message}", meta.path))
                }
                other => other,
            })?;
            guard.check_entry(&meta)?;
            if !is_wanted(&selection, &meta.path) {
                all_metas.push(meta);
                continue;
            }
            if meta.is_symlink && !self.limits.allow_symlinks {
                return Err(KratError::UnsafePath(format!(
                    "legacy link member '{}' is rejected by default (set limits.allow_symlinks to extract links)",
                    meta.path
                )));
            }
            if meta.encrypted && self.password.is_none() {
                return Err(KratError::PasswordRequired);
            }
            selected.insert(meta.path.clone());
            bytes_total = bytes_total.saturating_add(meta.size);
            files_total += 1;
            all_metas.push(meta);
        }

        if let Some(names) = &options.selection {
            for name in names {
                if !selected.contains(name) {
                    warnings.push(format!("requested entry '{name}' was not found"));
                }
            }
        }

        fs::create_dir_all(&options.dest)?;
        let mut archive = self.open_unified()?;
        let reporter = ProgressReporter::new("extract", bytes_total, files_total, progress.clone());
        reporter.set_stage("Extracting legacy archive");

        let mut files_extracted = 0u32;
        let mut dirs_created = 0u32;
        let mut bytes_written = 0u64;
        let mut entries_skipped = 0u32;
        let mut index = 0usize;

        while index < all_metas.len() {
            cancel.check()?;
            let entry = archive
                .next_entry()
                .map_err(map_archive_error)?
                .ok_or_else(|| {
                    KratError::InvalidArchive("archive ended before all entries were read".into())
                })?;
            let meta = &all_metas[index];
            if entry.name() != meta.path {
                return Err(KratError::InvalidArchive(format!(
                    "archive entry order changed at index {index}: expected '{}', got '{}'",
                    meta.path,
                    entry.name()
                )));
            }
            let wanted = is_wanted(&selection, &meta.path);

            if meta.is_dir {
                if wanted {
                    if ensure_directory(&options.dest, &meta.path)? {
                        dirs_created += 1;
                    }
                } else {
                    entries_skipped += 1;
                }
                archive.skip(&entry).map_err(map_archive_error)?;
                index += 1;
                continue;
            }

            if !wanted {
                entries_skipped += 1;
                archive.skip(&entry).map_err(map_archive_error)?;
                index += 1;
                continue;
            }

            if meta.is_symlink {
                let target = entry.link_target().ok_or_else(|| {
                    KratError::InvalidArchive(format!(
                        "link member '{}' has no recorded target",
                        meta.path
                    ))
                })?;
                validate_symlink_target(&meta.path, target)?;
                match resolve_conflict_target(&options.dest, &meta.path, conflict)? {
                    ConflictOutcome::Skip => {
                        entries_skipped += 1;
                    }
                    ConflictOutcome::Use(_) => {
                        place_symlink(&options.dest, &meta.path, target, conflict)?;
                        files_extracted += 1;
                        bytes_written = bytes_written.saturating_add(target.len() as u64);
                        reporter.add_bytes(target.len() as u64, Some(&meta.path));
                        reporter.add_file();
                    }
                }
                archive.skip(&entry).map_err(map_archive_error)?;
                index += 1;
                continue;
            }

            let target = match resolve_conflict_target(&options.dest, &meta.path, conflict)? {
                ConflictOutcome::Skip => {
                    entries_skipped += 1;
                    archive.skip(&entry).map_err(map_archive_error)?;
                    index += 1;
                    continue;
                }
                ConflictOutcome::Use(path) => path,
            };

            let mut staged = krat_core::StagedFile::create(&target, true)?;
            let written = {
                let mut writer = StagedWriter::new(&mut staged);
                archive
                    .read_to_with_options(&entry, &mut writer, &self.read_options())
                    .map_err(map_archive_error)?
            };
            staged.commit()?;
            guard.record_written(written)?;
            files_extracted += 1;
            bytes_written = bytes_written.saturating_add(written);
            reporter.add_bytes(written, Some(&meta.path));
            reporter.add_file();
            index += 1;
        }

        if index != all_metas.len() {
            return Err(KratError::InvalidArchive(
                "archive ended before all entries were read".into(),
            ));
        }
        reporter.finish("Extraction complete");
        Ok(ExtractReport {
            format: self.krat_format,
            dest: options.dest.display().to_string(),
            files_extracted,
            dirs_created,
            bytes_written,
            entries_skipped,
            elapsed_ms: started.elapsed().as_millis() as u64,
            warnings,
        })
    }

    fn test(&mut self, progress: &ProgressSink, cancel: &CancelToken) -> Result<TestReport> {
        let started = Instant::now();
        cancel.check()?;
        if self.info.encrypted && self.password.is_none() {
            return Err(KratError::PasswordRequired);
        }

        let mut archive = self.open_unified()?;
        let mut guard = BombGuard::new(self.limits.clone());
        let mut files_checked = 0u32;
        let mut bytes_verified = 0u64;
        let mut failures: Vec<String> = Vec::new();
        let reporter = ProgressReporter::new(
            "test",
            self.info.total_size,
            self.info.file_count() as u32,
            progress.clone(),
        );
        reporter.set_stage("Verifying legacy archive");

        while let Some(entry) = archive.next_entry().map_err(map_archive_error)? {
            cancel.check()?;
            let meta = entry_meta(&entry);
            if meta.is_dir || meta.is_symlink {
                archive.skip(&entry).map_err(map_archive_error)?;
                continue;
            }
            guard.check_entry(&meta)?;
            let mut sink = CountingSink::default();
            match archive.read_to_with_options(&entry, &mut sink, &self.read_options()) {
                Ok(count) => {
                    if let Err(err) = guard.record_written(count) {
                        failures.push(format!("{}: {err}", meta.path));
                    }
                    files_checked += 1;
                    bytes_verified = bytes_verified.saturating_add(count);
                    reporter.add_bytes(count, Some(&meta.path));
                }
                Err(err) => {
                    if cancel.is_cancelled() {
                        return Err(KratError::Cancelled);
                    }
                    failures.push(format!("{}: {}", meta.path, map_archive_error(err)));
                }
            }
            reporter.add_file();
        }
        reporter.finish("Verification complete");
        Ok(TestReport {
            format: self.krat_format,
            ok: failures.is_empty(),
            files_checked,
            bytes_verified,
            failures,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
}
