use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use krat_core::{
    collect_sources, create_symlink, prepare_output_path, resolve_conflict_target,
    sanitize_entry_path, system_time_to_unix, validate_symlink_target, ArchiveInfo, BombGuard,
    CancelToken, CreateOptions, CreateReport, EntryMeta, ExtractOptions, ExtractReport, Format,
    KratError, ProgressReporter, ProgressSink, Result, SecurityLimits, StagedFile, TestReport,
};

use crate::codec::{CmDecoder, CmEncoder};
use crate::crypto::{derive_key, random_16, sha256_16, ChunkDecryptReader, ChunkEncryptWriter};

pub const KGB_MAGIC: &[u8; 8] = b"KRATKGB\x01";
pub const KGB_MAGIC_V2: &[u8; 8] = b"KRATKGB\x02";
pub const KGB_CODEC_PROFILE_V2: u8 = 1;
const MAX_ENTRIES: usize = 4_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KgbEntryKind {
    File,
    Dir,
    Symlink,
}

#[derive(Debug, Clone)]
pub struct KgbEntry {
    pub path: String,
    pub kind: KgbEntryKind,
    pub size: u64,
    pub crc32: u32,
    pub mtime: i64,
    pub target: Option<String>,
}

impl KgbEntry {
    pub fn to_meta(&self, level: u8) -> EntryMeta {
        let mut meta = match self.kind {
            KgbEntryKind::File => EntryMeta::file(self.path.clone(), self.size),
            KgbEntryKind::Dir => EntryMeta::dir(self.path.clone()),
            KgbEntryKind::Symlink => {
                let mut meta = EntryMeta::file(self.path.clone(), 0);
                meta.is_symlink = true;
                meta
            }
        };
        if self.kind == KgbEntryKind::File {
            meta.crc32 = Some(self.crc32);
        }
        meta.method = Some(format!("CM -m{level}"));
        if self.mtime > 0 {
            meta.modified = Some(self.mtime);
        }
        meta
    }
}

#[derive(Debug, Clone)]
pub struct KgbHeader {
    pub mem_level: u8,
    pub codec_profile: u8,
    pub encrypted: bool,
    pub entries: Vec<KgbEntry>,
    pub total_uncompressed: u64,
    pub salt: Option<[u8; 16]>,
    pub nonce_base: Option<[u8; 16]>,
    pub header_hash: [u8; 16],
    pub header_len: u64,
}

fn legacy_error() -> KratError {
    KratError::UnsupportedFeature(
        "this is a legacy 2006-era KGB/PAQ6 archive (KGB_arch / KGB2). Bit-exact legacy PAQ6 decoding is not implemented yet; run the original KGB Archiver or keep a reference copy. Krat writes .kgb files in its own documented v1 container instead.".into(),
    )
}

struct TrackedReader<'a, R: Read> {
    inner: &'a mut R,
    raw: &'a mut Vec<u8>,
}

impl<R: Read> Read for TrackedReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.raw.extend_from_slice(&buf[..n]);
        Ok(n)
    }
}

fn read_string<R: Read>(reader: &mut R) -> Result<String> {
    let mut len_buf = [0u8; 2];
    reader.read_exact(&mut len_buf)?;
    let len = u16::from_le_bytes(len_buf) as usize;
    let mut bytes = vec![0u8; len];
    reader.read_exact(&mut bytes)?;
    String::from_utf8(bytes)
        .map_err(|_| KratError::InvalidArchive("entry name is not valid UTF-8".into()))
}

fn write_string(out: &mut Vec<u8>, value: &str) -> Result<()> {
    let bytes = value.as_bytes();
    if bytes.len() > u16::MAX as usize {
        return Err(KratError::InvalidArchive(format!(
            "entry name is too long ({} bytes)",
            bytes.len()
        )));
    }
    out.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

pub fn encode_header(
    mem_level: u8,
    encrypted: bool,
    salt: Option<[u8; 16]>,
    nonce_base: Option<[u8; 16]>,
    entries: &[KgbEntry],
) -> Result<Vec<u8>> {
    encode_header_with_profile(
        mem_level,
        encrypted,
        salt,
        nonce_base,
        entries,
        KGB_CODEC_PROFILE_V2,
    )
}

pub fn encode_header_with_profile(
    mem_level: u8,
    encrypted: bool,
    salt: Option<[u8; 16]>,
    nonce_base: Option<[u8; 16]>,
    entries: &[KgbEntry],
    codec_profile: u8,
) -> Result<Vec<u8>> {
    if entries.len() > u32::MAX as usize {
        return Err(KratError::InvalidArchive("too many entries".into()));
    }
    if codec_profile > 1 {
        return Err(KratError::Other(format!(
            "unsupported KGB codec profile {codec_profile}"
        )));
    }
    let mut out = Vec::new();
    out.extend_from_slice(if codec_profile == 0 {
        KGB_MAGIC
    } else {
        KGB_MAGIC_V2
    });
    out.push(u8::from(encrypted));
    out.push(mem_level.min(9));
    out.extend_from_slice(&[codec_profile, 0]);
    if encrypted {
        out.extend_from_slice(
            &salt.ok_or_else(|| KratError::Other("missing encryption salt".into()))?,
        );
        out.extend_from_slice(
            &nonce_base.ok_or_else(|| KratError::Other("missing encryption nonce".into()))?,
        );
    }
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for entry in entries {
        let kind = match entry.kind {
            KgbEntryKind::File => 0u8,
            KgbEntryKind::Dir => 1u8,
            KgbEntryKind::Symlink => 2u8,
        };
        out.push(kind);
        write_string(&mut out, &entry.path)?;
        if entry.kind == KgbEntryKind::Symlink {
            let target = entry.target.as_deref().ok_or_else(|| {
                KratError::InvalidArchive(format!("symlink '{}' has no target", entry.path))
            })?;
            write_string(&mut out, target)?;
        }
        out.extend_from_slice(&entry.mtime.to_le_bytes());
        if entry.kind == KgbEntryKind::File {
            out.extend_from_slice(&entry.size.to_le_bytes());
            out.extend_from_slice(&entry.crc32.to_le_bytes());
        }
    }
    let hash = sha256_16(&out);
    out.extend_from_slice(&hash);
    Ok(out)
}

pub fn parse_header<R: Read>(reader: &mut R) -> Result<KgbHeader> {
    let mut raw: Vec<u8> = Vec::with_capacity(256);
    let mut tracked = TrackedReader {
        inner: reader,
        raw: &mut raw,
    };
    let mut fixed = [0u8; 12];
    tracked.read_exact(&mut fixed)?;
    let codec_profile = if &fixed[..8] == KGB_MAGIC {
        0
    } else if &fixed[..8] == KGB_MAGIC_V2 {
        fixed[10]
    } else {
        if fixed.starts_with(b"KGB_arch -") || fixed.starts_with(b"KGB2") {
            return Err(legacy_error());
        }
        return Err(KratError::InvalidArchive(
            "not a Krat KGB archive (bad magic)".into(),
        ));
    };
    if codec_profile > 1 {
        return Err(KratError::UnsupportedFeature(format!(
            "unsupported KGB codec profile {codec_profile}"
        )));
    }
    let flags = fixed[8];
    let mem_level = fixed[9];
    if flags & !0x01 != 0 {
        return Err(KratError::UnsupportedFeature(format!(
            "unknown KGB header flags 0x{flags:02x}"
        )));
    }
    if mem_level > 9 {
        return Err(KratError::InvalidArchive(format!(
            "invalid KGB memory level -m{mem_level}"
        )));
    }
    let encrypted = flags & 0x01 != 0;
    let (mut salt, mut nonce_base) = (None, None);
    if encrypted {
        let mut s = [0u8; 16];
        let mut n = [0u8; 16];
        tracked.read_exact(&mut s)?;
        tracked.read_exact(&mut n)?;
        salt = Some(s);
        nonce_base = Some(n);
    }
    let mut count_buf = [0u8; 4];
    tracked.read_exact(&mut count_buf)?;
    let count = u32::from_le_bytes(count_buf) as usize;
    if count > MAX_ENTRIES {
        return Err(KratError::InvalidArchive(format!(
            "header declares {count} entries, above the sanity limit of {MAX_ENTRIES}"
        )));
    }
    let mut entries = Vec::with_capacity(count.min(65_536));
    let mut total_uncompressed = 0u64;
    for _ in 0..count {
        let mut kind_buf = [0u8; 1];
        tracked.read_exact(&mut kind_buf)?;
        let kind = match kind_buf[0] {
            0 => KgbEntryKind::File,
            1 => KgbEntryKind::Dir,
            2 => KgbEntryKind::Symlink,
            other => {
                return Err(KratError::InvalidArchive(format!(
                    "unknown KGB entry kind {other}"
                )));
            }
        };
        let path = read_string(&mut tracked)?;
        let target = if kind == KgbEntryKind::Symlink {
            Some(read_string(&mut tracked)?)
        } else {
            None
        };
        let mut mtime_buf = [0u8; 8];
        tracked.read_exact(&mut mtime_buf)?;
        let mtime = i64::from_le_bytes(mtime_buf);
        let (size, crc32) = if kind == KgbEntryKind::File {
            let mut size_buf = [0u8; 8];
            let mut crc_buf = [0u8; 4];
            tracked.read_exact(&mut size_buf)?;
            tracked.read_exact(&mut crc_buf)?;
            (u64::from_le_bytes(size_buf), u32::from_le_bytes(crc_buf))
        } else {
            (0, 0)
        };
        total_uncompressed = total_uncompressed
            .checked_add(size)
            .ok_or_else(|| KratError::InvalidArchive("declared size overflow".into()))?;
        entries.push(KgbEntry {
            path,
            kind,
            size,
            crc32,
            mtime,
            target,
        });
    }
    let _ = tracked;
    let mut stored_hash = [0u8; 16];
    reader.read_exact(&mut stored_hash)?;
    let computed = sha256_16(&raw);
    if computed != stored_hash {
        return Err(KratError::InvalidArchive(
            "KGB header checksum mismatch (corrupted or tampered header)".into(),
        ));
    }
    let header_len = raw.len() as u64 + 16;
    Ok(KgbHeader {
        mem_level,
        codec_profile,
        encrypted,
        entries,
        total_uncompressed,
        salt,
        nonce_base,
        header_hash: computed,
        header_len,
    })
}

fn map_stream_error(err: KratError) -> KratError {
    match err {
        KratError::Io(e) if e.kind() == io::ErrorKind::PermissionDenied => KratError::WrongPassword,
        KratError::Io(e) if e.kind() == io::ErrorKind::InvalidData => {
            KratError::InvalidArchive(format!("encrypted payload failed authentication: {e}"))
        }
        other => other,
    }
}

enum KgbOutput {
    Plain(File),
    Encrypted(ChunkEncryptWriter<File>),
}

impl Write for KgbOutput {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            KgbOutput::Plain(file) => file.write(buf),
            KgbOutput::Encrypted(enc) => enc.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            KgbOutput::Plain(file) => file.flush(),
            KgbOutput::Encrypted(_) => Ok(()),
        }
    }
}

fn normalize_archive_name(name: &str) -> Result<String> {
    let trimmed = name.trim_end_matches('/');
    let path = sanitize_entry_path(trimmed)?;
    let parts: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    Ok(parts.join("/"))
}

pub struct KgbReader {
    path: PathBuf,
    header: KgbHeader,
    password: Option<String>,
    archive_size: u64,
}

impl KgbReader {
    pub fn open(path: impl AsRef<Path>, password: Option<String>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let meta = fs::metadata(&path)?;
        if !meta.is_file() {
            return Err(KratError::InvalidArchive(
                "KGB archive path is not a file".into(),
            ));
        }
        let mut file = File::open(&path)?;
        let header = parse_header(&mut file)?;
        Ok(Self {
            path,
            header,
            password: password.filter(|p| !p.is_empty()),
            archive_size: meta.len(),
        })
    }

    pub fn header(&self) -> &KgbHeader {
        &self.header
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn info(&self) -> ArchiveInfo {
        let entries = self
            .header
            .entries
            .iter()
            .map(|e| {
                let mut meta = e.to_meta(self.header.mem_level);
                meta.encrypted = self.header.encrypted;
                meta
            })
            .collect();
        ArchiveInfo {
            format: Format::Kgb,
            format_label: "KGB · Krat v1".into(),
            path: self.path.display().to_string(),
            archive_size: self.archive_size,
            entries,
            total_size: self.header.total_uncompressed,
            total_compressed: Some(self.archive_size),
            encrypted: self.header.encrypted,
            solid: true,
            comment: None,
            warnings: Vec::new(),
        }
    }

    fn payload_reader(&self) -> Result<CmDecoder<Box<dyn Read + Send>>> {
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(self.header.header_len))?;
        let stream: Box<dyn Read + Send> =
            if self.header.encrypted {
                let password = self
                    .password
                    .as_deref()
                    .ok_or(KratError::PasswordRequired)?;
                let salt = self.header.salt.ok_or_else(|| {
                    KratError::InvalidArchive("encrypted header has no salt".into())
                })?;
                let nonce = self.header.nonce_base.ok_or_else(|| {
                    KratError::InvalidArchive("encrypted header has no nonce".into())
                })?;
                let key = derive_key(password, &salt)?;
                Box::new(ChunkDecryptReader::new(
                    file,
                    &key,
                    nonce,
                    self.header.header_hash,
                )?)
            } else {
                Box::new(file)
            };
        CmDecoder::new_profile(stream, self.header.mem_level, self.header.codec_profile)
            .map_err(map_stream_error)
    }

    pub fn extract(
        &mut self,
        options: &ExtractOptions,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ExtractReport> {
        let started = Instant::now();
        cancel.check()?;
        let header = &self.header;
        let selection: Option<HashSet<&str>> = options
            .selection
            .as_ref()
            .map(|names| names.iter().map(String::as_str).collect());
        let wants = |name: &str| match &selection {
            Some(set) => set.contains(name),
            None => true,
        };
        let mut warnings: Vec<String> = Vec::new();

        let mut guard = BombGuard::new(options.limits.clone());
        for entry in &header.entries {
            sanitize_entry_path(&entry.path).map_err(|e| match e {
                KratError::UnsafePath(msg) => {
                    KratError::UnsafePath(format!("entry '{}': {msg}", entry.path))
                }
                other => other,
            })?;
            guard.check_entry(&entry.to_meta(header.mem_level))?;
            if entry.kind == KgbEntryKind::Symlink {
                let target = entry.target.as_deref().ok_or_else(|| {
                    KratError::InvalidArchive(format!("symlink '{}' has no target", entry.path))
                })?;
                validate_symlink_target(&entry.path, target)?;
                if wants(&entry.path) && !options.limits.allow_symlinks {
                    return Err(KratError::UnsafePath(format!(
                        "archive contains symbolic link '{}'; symlinks are rejected by default",
                        entry.path
                    )));
                }
            }
        }
        if let Some(names) = &options.selection {
            let known: HashSet<&str> = header.entries.iter().map(|e| e.path.as_str()).collect();
            for name in names {
                if !known.contains(name.as_str()) {
                    warnings.push(format!("requested entry '{name}' was not found"));
                }
            }
        }

        fs::create_dir_all(&options.dest)?;
        let selected_files = header
            .entries
            .iter()
            .filter(|e| e.kind == KgbEntryKind::File && wants(&e.path))
            .count() as u32;
        let last_wanted = header
            .entries
            .iter()
            .rposition(|e| e.kind == KgbEntryKind::File && wants(&e.path));
        let bytes_total: u64 = last_wanted
            .map(|idx| {
                header.entries[..=idx]
                    .iter()
                    .filter(|e| e.kind == KgbEntryKind::File)
                    .map(|e| e.size)
                    .sum()
            })
            .unwrap_or(0);

        let mut decoder = match last_wanted {
            Some(_) => Some(self.payload_reader()?),
            None => None,
        };
        let reporter =
            ProgressReporter::new("extract", bytes_total, selected_files, progress.clone());
        reporter.set_stage("Extracting (KGB solid stream)");

        let mut files_extracted = 0u32;
        let mut dirs_created = 0u32;
        let mut bytes_written = 0u64;
        let mut entries_skipped = 0u32;
        let mut buf = vec![0u8; 128 * 1024];
        let policy = options.effective_conflict();

        for (index, entry) in header.entries.iter().enumerate() {
            cancel.check()?;
            match entry.kind {
                KgbEntryKind::Dir => {
                    if wants(&entry.path) {
                        let target = prepare_output_path(&options.dest, &entry.path)?;
                        match fs::symlink_metadata(&target) {
                            Ok(meta) if meta.file_type().is_symlink() => {
                                return Err(KratError::UnsafePath(format!(
                                    "refusing to use existing symlink as directory: {}",
                                    target.display()
                                )));
                            }
                            Ok(meta) if meta.is_dir() => {}
                            Ok(_) => {
                                return Err(KratError::Io(io::Error::new(
                                    io::ErrorKind::AlreadyExists,
                                    format!("{} exists and is not a directory", target.display()),
                                )));
                            }
                            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                                fs::create_dir_all(&target)?;
                                dirs_created += 1;
                            }
                            Err(e) => return Err(e.into()),
                        }
                    }
                }
                KgbEntryKind::Symlink => {
                    if wants(&entry.path) {
                        if !options.limits.allow_symlinks {
                            return Err(KratError::UnsafePath(format!(
                                "archive contains symbolic link '{}'; symlinks are rejected by default",
                                entry.path
                            )));
                        }
                        let link_target = entry.target.as_deref().ok_or_else(|| {
                            KratError::InvalidArchive(format!(
                                "symlink '{}' has no target",
                                entry.path
                            ))
                        })?;
                        let Some(target_path) =
                            resolve_conflict_target(&options.dest, &entry.path, policy)?
                        else {
                            entries_skipped += 1;
                            continue;
                        };
                        if let Ok(meta) = fs::symlink_metadata(&target_path) {
                            if meta.is_dir() {
                                return Err(KratError::Io(io::Error::new(
                                    io::ErrorKind::AlreadyExists,
                                    format!("{} is a directory", target_path.display()),
                                )));
                            }
                            let _ = fs::remove_file(&target_path);
                        }
                        create_symlink(link_target, &target_path)?;
                        files_extracted += 1;
                        reporter.add_file();
                    }
                }
                KgbEntryKind::File => {
                    let Some(last_idx) = last_wanted else {
                        break;
                    };
                    if index > last_idx {
                        break;
                    }
                    let wanted = wants(&entry.path);
                    let resolved = if wanted {
                        resolve_conflict_target(&options.dest, &entry.path, policy)?
                    } else {
                        None
                    };
                    if let Some(target_path) = resolved {
                        let mut staged = StagedFile::create(&target_path, true)?;
                        let mut hasher = crc32fast::Hasher::new();
                        let mut remaining = entry.size;
                        while remaining > 0 {
                            cancel.check()?;
                            let take = remaining.min(buf.len() as u64) as usize;
                            decoder
                                .as_mut()
                                .expect("decoder exists when files are selected")
                                .decompress(&mut buf[..take])
                                .map_err(map_stream_error)?;
                            hasher.update(&buf[..take]);
                            guard.record_written(take as u64)?;
                            staged.write_all(&buf[..take])?;
                            remaining -= take as u64;
                            reporter.add_bytes(take as u64, Some(&entry.path));
                        }
                        let crc = hasher.finalize();
                        if crc != entry.crc32 {
                            return Err(KratError::InvalidArchive(format!(
                                "CRC-32 mismatch for '{}' (expected {:08x}, got {crc:08x}); archive is corrupted",
                                entry.path, entry.crc32
                            )));
                        }
                        staged.commit()?;
                        files_extracted += 1;
                        bytes_written += entry.size;
                        reporter.add_file();
                    } else {
                        let mut remaining = entry.size;
                        let decoder = decoder
                            .as_mut()
                            .expect("decoder exists while skipping solid data");
                        while remaining > 0 {
                            cancel.check()?;
                            let take = remaining.min(buf.len() as u64) as usize;
                            decoder
                                .decompress(&mut buf[..take])
                                .map_err(map_stream_error)?;
                            remaining -= take as u64;
                            reporter.add_bytes(take as u64, Some(&entry.path));
                        }
                        entries_skipped += 1;
                    }
                }
            }
        }

        reporter.finish("Extraction complete");
        Ok(ExtractReport {
            format: Format::Kgb,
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
        let header = &self.header;
        let limits = SecurityLimits::default();
        let mut guard = BombGuard::new(limits);
        for entry in &header.entries {
            guard.check_entry(&entry.to_meta(header.mem_level))?;
        }
        let file_count = header
            .entries
            .iter()
            .filter(|e| e.kind == KgbEntryKind::File)
            .count() as u32;
        let reporter = ProgressReporter::new(
            "test",
            header.total_uncompressed,
            file_count,
            progress.clone(),
        );
        reporter.set_stage("Verifying KGB archive");
        let mut decoder = self.payload_reader()?;
        let mut buf = vec![0u8; 128 * 1024];
        let mut files_checked = 0u32;
        let mut bytes_verified = 0u64;
        let mut failures: Vec<String> = Vec::new();

        for entry in &header.entries {
            cancel.check()?;
            if entry.kind != KgbEntryKind::File {
                continue;
            }
            let mut remaining = entry.size;
            let mut hasher = crc32fast::Hasher::new();
            while remaining > 0 {
                cancel.check()?;
                let take = remaining.min(buf.len() as u64) as usize;
                decoder
                    .decompress(&mut buf[..take])
                    .map_err(map_stream_error)?;
                hasher.update(&buf[..take]);
                remaining -= take as u64;
                bytes_verified += take as u64;
                reporter.add_bytes(take as u64, Some(&entry.path));
            }
            let crc = hasher.finalize();
            files_checked += 1;
            reporter.add_file();
            if crc != entry.crc32 {
                failures.push(format!(
                    "{}: CRC-32 mismatch (expected {:08x}, got {crc:08x})",
                    entry.path, entry.crc32
                ));
            }
        }
        reporter.finish("Verification complete");
        Ok(TestReport {
            format: Format::Kgb,
            ok: failures.is_empty(),
            files_checked,
            bytes_verified,
            failures,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
}

pub fn create_kgb(
    options: &CreateOptions,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<CreateReport> {
    let started = Instant::now();
    cancel.check()?;
    let level = options.effective_level().min(9);
    let collection = collect_sources(&options.sources, &options.destination)?;

    if let Some(parent) = options.destination.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            fs::create_dir_all(parent)?;
        }
    }
    if let Ok(meta) = fs::symlink_metadata(&options.destination) {
        if meta.file_type().is_symlink() {
            return Err(KratError::UnsafePath(format!(
                "refusing to write an archive through symlink {}",
                options.destination.display()
            )));
        }
        if meta.is_dir() {
            return Err(KratError::Other(format!(
                "destination {} is a directory",
                options.destination.display()
            )));
        }
    }

    let crc_reporter = ProgressReporter::new(
        "create",
        collection.total_bytes,
        collection.file_count,
        progress.clone(),
    );
    crc_reporter.set_stage("Checksumming inputs");
    let mut buf = vec![0u8; 256 * 1024];
    let mut entries: Vec<KgbEntry> = Vec::with_capacity(collection.entries.len());
    let mut files_done = 0u32;

    for source in &collection.entries {
        cancel.check()?;
        let mtime = fs::metadata(&source.source_path)
            .ok()
            .and_then(|m| m.modified().ok())
            .map(system_time_to_unix)
            .unwrap_or(0);
        let archive_path = normalize_archive_name(&source.archive_path)?;
        if source.is_dir {
            entries.push(KgbEntry {
                path: archive_path,
                kind: KgbEntryKind::Dir,
                size: 0,
                crc32: 0,
                mtime,
                target: None,
            });
            continue;
        }
        let mut file = File::open(&source.source_path)?;
        let mut hasher = crc32fast::Hasher::new();
        let mut size = 0u64;
        loop {
            cancel.check()?;
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            size += n as u64;
            crc_reporter.add_bytes(n as u64, Some(&archive_path));
        }
        files_done += 1;
        crc_reporter.set_files(files_done);
        entries.push(KgbEntry {
            path: archive_path,
            kind: KgbEntryKind::File,
            size,
            crc32: hasher.finalize(),
            mtime,
            target: None,
        });
    }
    crc_reporter.finish("Inputs checksummed");

    let encrypted = options.effective_password().is_some();
    let (salt, nonce_base, key) = if encrypted {
        let salt = random_16()?;
        let nonce = random_16()?;
        let key = derive_key(options.effective_password().unwrap_or_default(), &salt)?;
        (Some(salt), Some(nonce), Some(key))
    } else {
        (None, None, None)
    };
    let header_bytes = encode_header(level, encrypted, salt, nonce_base, &entries)?;
    let body_len = header_bytes.len() - 16;
    let header_hash = sha256_16(&header_bytes[..body_len]);

    let result = (|| -> Result<()> {
        let mut file = File::create(&options.destination)?;
        file.write_all(&header_bytes)?;
        let output = if let Some(key) = &key {
            KgbOutput::Encrypted(ChunkEncryptWriter::new(
                file,
                key,
                nonce_base.expect("nonce present when encrypted"),
                header_hash,
            )?)
        } else {
            KgbOutput::Plain(file)
        };
        let comp_reporter = ProgressReporter::new(
            "create",
            collection.total_bytes,
            collection.file_count,
            progress.clone(),
        );
        comp_reporter.set_stage(&format!(
            "Compressing solid stream (PAQ6 lineage -m{level})"
        ));
        let mut encoder = CmEncoder::new_profile(output, level, KGB_CODEC_PROFILE_V2)?;
        for source in &collection.entries {
            if source.is_dir {
                continue;
            }
            cancel.check()?;
            let archive_path = normalize_archive_name(&source.archive_path)?;
            let mut file = File::open(&source.source_path)?;
            loop {
                cancel.check()?;
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                encoder.compress(&buf[..n])?;
                comp_reporter.add_bytes(n as u64, Some(&archive_path));
            }
            comp_reporter.add_file();
        }
        comp_reporter.set_stage("Sealing archive");
        let output = encoder.finish()?;
        let file = match output {
            KgbOutput::Plain(mut file) => {
                file.flush()?;
                file
            }
            KgbOutput::Encrypted(enc) => enc.finish()?,
        };
        file.sync_all()?;
        comp_reporter.finish("Archive written");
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
        format: Format::Kgb,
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
