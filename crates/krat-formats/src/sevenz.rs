use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Instant;

use krat_core::{
    collect_sources, lzma2_dict_bytes, sanitize_entry_path, ArchiveInfo, BombGuard, CancelToken,
    CreateOptions, CreateReport, EntryMeta, ExtractOptions, ExtractReport, Format, KratError,
    OpenOptions, ProgressReporter, ProgressSink, Result, SecurityLimits, StagedFile, TestReport,
};
use sevenz_rust2::encoder_options::{AesEncoderOptions, Lzma2Options};
use sevenz_rust2::{
    ArchiveEntry, ArchiveReader, ArchiveWriter, EncoderConfiguration, Error as SevenZError,
    Password, SourceReader,
};

use crate::util::{
    check_destination, ensure_directory, is_wanted, make_selection, normalize_entry_name,
    resolve_conflict_target, ConflictOutcome,
};

const AES_METHOD_ID: &[u8] = &[0x06, 0xf1, 0x07, 0x01];

fn coder_label(id: &[u8]) -> &'static str {
    match id {
        [0x00] => "Store",
        [0x03, 0x01, 0x01] => "LZMA",
        [0x21] => "LZMA2",
        [0x03, 0x04, 0x01] => "PPMd",
        [0x04, 0x01] => "BCJ",
        [0x03, 0x03, 0x01, 0x03] => "BCJ",
        [0x03, 0x03, 0x01, 0x04] => "BCJ-PPC",
        [0x03, 0x03, 0x01, 0x05] => "BCJ-IA64",
        [0x03, 0x03, 0x01, 0x06] => "BCJ-ARM",
        [0x03, 0x03, 0x01, 0x07] => "BCJ-ARMT",
        [0x03, 0x03, 0x01, 0x08] => "BCJ-SPARC",
        [0x03, 0x03, 0x01, 0x1b] => "BCJ2",
        [0x03] => "Delta",
        [0x04] => "Delta",
        [0x06, 0xf1, 0x07, 0x01] => "AES-256",
        _ => "7z",
    }
}

pub(crate) fn map_open_7z(err: SevenZError, password_supplied: bool) -> KratError {
    match err {
        SevenZError::PasswordRequired => KratError::PasswordRequired,
        SevenZError::MaybeBadPassword(io_err) => {
            KratError::InvalidArchive(format!("could not decrypt 7z archive: {io_err}"))
        }
        SevenZError::ChecksumVerificationFailed | SevenZError::NextHeaderCrcMismatch
            if password_supplied =>
        {
            KratError::WrongPassword
        }
        SevenZError::ChecksumVerificationFailed => {
            KratError::InvalidArchive("7z checksum verification failed".into())
        }
        SevenZError::NextHeaderCrcMismatch => {
            KratError::InvalidArchive("7z next-header CRC mismatch".into())
        }
        SevenZError::UnsupportedCompressionMethod(method) => KratError::UnsupportedFeature(
            format!("7z compression method is not supported: {method}"),
        ),
        SevenZError::UnsupportedVersion { major, minor } => KratError::UnsupportedFeature(format!(
            "7z format version {major}.{minor} is not supported"
        )),
        SevenZError::BadSignature(sig) => {
            KratError::InvalidArchive(format!("7z bad signature {sig:02x?}"))
        }
        SevenZError::Io(io_err, ctx) => KratError::Io(io::Error::new(
            io_err.kind(),
            if ctx.is_empty() {
                io_err.to_string()
            } else {
                format!("{ctx}: {io_err}")
            },
        )),
        SevenZError::EntryLimitExceeded { max, actual } => KratError::BombGuard(format!(
            "7z declares {actual} entries, above the limit of {max}"
        )),
        SevenZError::TotalSizeLimitExceeded { max, actual } => KratError::BombGuard(format!(
            "7z declares {actual} bytes, above the limit of {max}"
        )),
        SevenZError::MaxMemLimited { max_kb, actaul_kb } => KratError::LimitExceeded(format!(
            "7z decoder needs {actaul_kb} KiB, above the {max_kb} KiB memory limit"
        )),
        other => KratError::InvalidArchive(format!("7z: {other}")),
    }
}

fn map_data_7z(
    err: SevenZError,
    encrypted: bool,
    password_supplied: bool,
    cancel: &CancelToken,
) -> KratError {
    if cancel.is_cancelled() {
        return KratError::Cancelled;
    }
    match err {
        SevenZError::ChecksumVerificationFailed if encrypted && password_supplied => {
            KratError::WrongPassword
        }
        SevenZError::NextHeaderCrcMismatch if encrypted && password_supplied => {
            KratError::WrongPassword
        }
        SevenZError::MaybeBadPassword(_) => KratError::WrongPassword,
        other => map_open_7z(other, password_supplied),
    }
}

fn nt_time_to_unix(time: sevenz_rust2::NtTime) -> i64 {
    let system: std::time::SystemTime = time.into();
    krat_core::system_time_to_unix(system)
}

pub struct SevenZReader {
    path: PathBuf,
    info: ArchiveInfo,
    password: Option<String>,
    limits: SecurityLimits,
}

impl SevenZReader {
    pub fn open(path: &Path, options: OpenOptions) -> Result<Self> {
        let password = options.password.clone().unwrap_or_default();
        let password_supplied = !password.is_empty();
        let reader = ArchiveReader::open(path, Password::from(password.as_str()))
            .map_err(|e| map_open_7z(e, password_supplied))?;
        let archive = reader.archive();
        let archive_size = fs::metadata(path)?.len();

        let block_encrypted: Vec<bool> = archive
            .blocks
            .iter()
            .map(|block| {
                block
                    .coders
                    .iter()
                    .any(|coder| coder.encoder_method_id() == AES_METHOD_ID)
            })
            .collect();
        let block_label: Vec<String> = archive
            .blocks
            .iter()
            .map(|block| {
                let mut labels: Vec<&'static str> = Vec::new();
                for coder in &block.coders {
                    let label = coder_label(coder.encoder_method_id());
                    if label != "AES-256" && label != "7z" && !labels.contains(&label) {
                        labels.push(label);
                    }
                }
                if labels.is_empty() {
                    "7z".to_string()
                } else {
                    labels.join("+")
                }
            })
            .collect();

        let mut entries = Vec::with_capacity(archive.files.len());
        let mut total_size = 0u64;
        let mut total_compressed = 0u64;
        let mut encrypted = false;
        for (index, file) in archive.files.iter().enumerate() {
            if file.is_anti_item {
                continue;
            }
            let mut meta = if file.is_directory {
                EntryMeta::dir(file.name.clone())
            } else {
                EntryMeta::file(file.name.clone(), file.size)
            };
            let block = archive.stream_map.file_block_index[index];
            meta.method = block.map(|b| {
                block_label
                    .get(b)
                    .cloned()
                    .unwrap_or_else(|| "7z".to_string())
            });
            meta.compressed_size = if file.compressed_size > 0 {
                Some(file.compressed_size)
            } else {
                None
            };
            meta.crc32 = if file.has_crc && !file.is_directory {
                Some(file.crc as u32)
            } else {
                None
            };
            meta.modified = if file.has_last_modified_date {
                Some(nt_time_to_unix(file.last_modified_date))
            } else {
                None
            };
            meta.encrypted =
                block.is_some_and(|b| block_encrypted.get(b).copied().unwrap_or(false));
            encrypted |= meta.encrypted;
            total_size = total_size.saturating_add(file.size);
            total_compressed = total_compressed.saturating_add(file.compressed_size);
            entries.push(meta);
        }
        let info = ArchiveInfo {
            format: Format::SevenZip,
            format_label: "7z".into(),
            path: path.display().to_string(),
            archive_size,
            entries,
            total_size,
            total_compressed: (total_compressed > 0).then_some(total_compressed),
            encrypted,
            solid: archive.is_solid,
            comment: None,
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

    fn open_reader(&self) -> Result<ArchiveReader<File>> {
        let password = self.password.clone().unwrap_or_default();
        ArchiveReader::open(&self.path, Password::from(password.as_str()))
            .map_err(|e| map_open_7z(e, !password.is_empty()))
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
        let selected_files = self
            .info
            .entries
            .iter()
            .filter(|e| !e.is_dir && is_wanted(&selection, &e.path))
            .count() as u32;
        let reporter = ProgressReporter::new(
            "extract",
            self.info.total_size,
            selected_files,
            progress.clone(),
        );
        reporter.set_stage("Extracting 7z archive");

        let mut state = ExtractState {
            options,
            selection,
            guard,
            reporter,
            cancel,
            failure: None,
            files_extracted: 0,
            dirs_created: 0,
            bytes_written: 0,
            entries_skipped: 0,
            buf: vec![0u8; 128 * 1024],
        };
        let mut reader = self.open_reader()?;
        let iteration =
            reader.for_each_entries(|entry, data| match step_extract(&mut state, entry, data) {
                Ok(()) => Ok(true),
                Err(err) => {
                    state.failure = Some(err);
                    Err(SevenZError::Other("krat: stop".into()))
                }
            });
        if let Some(err) = state.failure {
            return Err(err);
        }
        if let Err(err) = iteration {
            return Err(map_data_7z(
                err,
                self.info.encrypted,
                self.password.is_some(),
                cancel,
            ));
        }
        state.reporter.finish("Extraction complete");
        Ok(ExtractReport {
            format: Format::SevenZip,
            dest: options.dest.display().to_string(),
            files_extracted: state.files_extracted,
            dirs_created: state.dirs_created,
            bytes_written: state.bytes_written,
            entries_skipped: state.entries_skipped,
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
        reporter.set_stage("Verifying 7z archive");
        let mut state = TestState {
            guard,
            reporter,
            cancel,
            failure: None,
            files_checked: 0,
            bytes_verified: 0,
            failures: Vec::new(),
            buf: vec![0u8; 128 * 1024],
        };
        let mut reader = self.open_reader()?;
        let iteration =
            reader.for_each_entries(|entry, data| match step_test(&mut state, entry, data) {
                Ok(()) => Ok(true),
                Err(err) => {
                    state.failure = Some(err);
                    Err(SevenZError::Other("krat: stop".into()))
                }
            });
        if let Some(err) = state.failure {
            return Err(err);
        }
        if let Err(err) = iteration {
            return Err(map_data_7z(
                err,
                self.info.encrypted,
                self.password.is_some(),
                cancel,
            ));
        }
        state.reporter.finish("Verification complete");
        Ok(TestReport {
            format: Format::SevenZip,
            ok: state.failures.is_empty(),
            files_checked: state.files_checked,
            bytes_verified: state.bytes_verified,
            failures: state.failures,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
}

struct ExtractState<'a> {
    options: &'a ExtractOptions,
    selection: Option<HashSet<&'a str>>,
    guard: BombGuard,
    reporter: ProgressReporter,
    cancel: &'a CancelToken,
    failure: Option<KratError>,
    files_extracted: u32,
    dirs_created: u32,
    bytes_written: u64,
    entries_skipped: u32,
    buf: Vec<u8>,
}

fn step_extract(
    state: &mut ExtractState<'_>,
    entry: &ArchiveEntry,
    data: &mut dyn Read,
) -> Result<()> {
    state.cancel.check()?;
    if entry.is_anti_item {
        return Ok(());
    }
    let name = entry.name.clone();
    let wanted = is_wanted(&state.selection, &name);
    if entry.is_directory {
        if wanted {
            sanitize_entry_path(&name).map_err(|e| match e {
                KratError::UnsafePath(msg) => {
                    KratError::UnsafePath(format!("entry '{name}': {msg}"))
                }
                other => other,
            })?;
            if ensure_directory(&state.options.dest, &name)? {
                state.dirs_created += 1;
            }
        } else {
            state.entries_skipped += 1;
        }
        return Ok(());
    }
    if !wanted {
        loop {
            state.cancel.check()?;
            let n = data.read(&mut state.buf)?;
            if n == 0 {
                break;
            }
            state.reporter.add_bytes(n as u64, Some(&name));
        }
        state.entries_skipped += 1;
        return Ok(());
    }
    sanitize_entry_path(&name).map_err(|e| match e {
        KratError::UnsafePath(msg) => KratError::UnsafePath(format!("entry '{name}': {msg}")),
        other => other,
    })?;
    let policy = state.options.effective_conflict();
    let target = match resolve_conflict_target(&state.options.dest, &name, policy)? {
        ConflictOutcome::Skip => {
            state.entries_skipped += 1;
            return Ok(());
        }
        ConflictOutcome::Use(path) => path,
    };
    let mut staged = StagedFile::create(&target, true)?;
    let mut hasher = crc32fast::Hasher::new();
    let mut total = 0u64;
    loop {
        state.cancel.check()?;
        let n = data.read(&mut state.buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&state.buf[..n]);
        state.guard.record_written(n as u64)?;
        staged.write_all(&state.buf[..n])?;
        total += n as u64;
        state.reporter.add_bytes(n as u64, Some(&name));
    }
    if total != entry.size {
        return Err(KratError::InvalidArchive(format!(
            "size mismatch for '{name}' (expected {}, got {total})",
            entry.size
        )));
    }
    if entry.has_crc {
        let actual = hasher.finalize() as u64;
        if actual != entry.crc {
            return Err(KratError::InvalidArchive(format!(
                "CRC-32 mismatch for '{name}' (expected {:08x}, got {actual:08x}); wrong password or corrupted archive",
                entry.crc
            )));
        }
    }
    staged.commit()?;
    state.files_extracted += 1;
    state.bytes_written += total;
    state.reporter.add_file();
    Ok(())
}

fn step_test(state: &mut TestState<'_>, entry: &ArchiveEntry, data: &mut dyn Read) -> Result<()> {
    state.cancel.check()?;
    if entry.is_anti_item || entry.is_directory {
        return Ok(());
    }
    let name = entry.name.clone();
    let mut hasher = crc32fast::Hasher::new();
    let mut total = 0u64;
    loop {
        state.cancel.check()?;
        let n = data.read(&mut state.buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&state.buf[..n]);
        state.guard.record_written(n as u64)?;
        total += n as u64;
        state.bytes_verified += n as u64;
        state.reporter.add_bytes(n as u64, Some(&name));
    }
    state.files_checked += 1;
    state.reporter.add_file();
    if total != entry.size {
        state.failures.push(format!(
            "{name}: size mismatch (expected {}, got {total})",
            entry.size
        ));
    } else if entry.has_crc {
        let actual = hasher.finalize() as u64;
        if actual != entry.crc {
            state.failures.push(format!(
                "{name}: CRC-32 mismatch (expected {:08x}, got {actual:08x})",
                entry.crc
            ));
        }
    }
    Ok(())
}

struct TestState<'a> {
    guard: BombGuard,
    reporter: ProgressReporter,
    cancel: &'a CancelToken,
    failure: Option<KratError>,
    files_checked: u32,
    bytes_verified: u64,
    failures: Vec<String>,
    buf: Vec<u8>,
}

struct CreateReader {
    inner: File,
    name: String,
    reporter: ProgressReporter,
    cancel: CancelToken,
    notified: bool,
}

impl Read for CreateReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let n = self.inner.read(buf)?;
        if n == 0 {
            if !self.notified {
                self.notified = true;
                self.reporter.add_file();
            }
        } else {
            self.reporter.add_bytes(n as u64, Some(&self.name));
        }
        Ok(n)
    }
}

pub fn create_sevenz(
    options: &CreateOptions,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<CreateReport> {
    let started = Instant::now();
    cancel.check()?;
    let collection = collect_sources(&options.sources, &options.destination)?;
    check_destination(&options.destination)?;
    let level = options.effective_level().min(9);
    let password = options.effective_password().map(str::to_string);

    let result = (|| -> Result<()> {
        let mut writer =
            ArchiveWriter::create(&options.destination).map_err(|e| map_open_7z(e, false))?;
        let mut lzma = Lzma2Options::from_level(level as u32);
        lzma.set_dictionary_size(lzma2_dict_bytes(level));
        let methods: Vec<EncoderConfiguration> = if let Some(password) = password.as_deref() {
            writer.set_encrypt_header(true);
            vec![
                AesEncoderOptions::new(Password::from(password)).into(),
                lzma.into(),
            ]
        } else {
            vec![lzma.into()]
        };
        writer.set_content_methods(methods);

        let reporter = ProgressReporter::new(
            "create",
            collection.total_bytes,
            collection.file_count,
            progress.clone(),
        );
        reporter.set_stage("Compressing solid 7z block (LZMA2)");

        for source in &collection.entries {
            if !source.is_dir {
                continue;
            }
            cancel.check()?;
            let name = normalize_entry_name(&source.archive_path);
            let entry = ArchiveEntry::from_path(&source.source_path, name);
            writer
                .push_archive_entry::<io::Empty>(entry, None)
                .map_err(|e| map_open_7z(e, false))?;
        }

        let mut entries = Vec::new();
        let mut readers = Vec::new();
        for source in &collection.entries {
            if source.is_dir {
                continue;
            }
            cancel.check()?;
            let entry = ArchiveEntry::from_path(&source.source_path, source.archive_path.clone());
            let file = File::open(&source.source_path)?;
            entries.push(entry);
            readers.push(SourceReader::new(CreateReader {
                inner: file,
                name: source.archive_path.clone(),
                reporter: reporter.clone(),
                cancel: cancel.clone(),
                notified: false,
            }));
        }
        if !entries.is_empty() {
            writer
                .push_archive_entries(entries, readers)
                .map_err(|e| map_data_7z(e, password.is_some(), password.is_some(), cancel))?;
        }
        writer.finish().map_err(KratError::Io)?;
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
        format: Format::SevenZip,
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
