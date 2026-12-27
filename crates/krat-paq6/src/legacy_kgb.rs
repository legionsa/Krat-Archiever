use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use krat_core::{
    prepare_output_path, resolve_conflict_target, sanitize_entry_path, ArchiveInfo, BombGuard,
    CancelToken, EntryMeta, ExtractOptions, ExtractReport, Format, KratError, ProgressReporter,
    ProgressSink, Result, SecurityLimits, StagedFile, TestReport,
};

use crate::legacy_aes::Aes256;
use crate::legacy_paq6::LegacyPaq6Decoder;

const AES_BLOCK_SIZE: usize = 16;
const CHECKSUM_MOD: u128 = 9_223_372_036_854_780_000;
const TEMP_PREFIX: &str = "krat-kgb2-";
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyFlavor {
    V1,
    V2,
}

#[derive(Debug, Clone)]
pub struct LegacyEntry {
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
    pub mtime: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct LegacyHeader {
    pub flavor: LegacyFlavor,
    pub mem: u8,
    pub algorithm: u8,
    pub encrypted: bool,
    pub encryption_checksum: Option<u64>,
    pub data_offset: u64,
    pub entries: Vec<LegacyEntry>,
    pub total_size: u64,
    pub archive_size: u64,
}

impl LegacyHeader {
    pub fn supported(&self) -> bool {
        self.algorithm == 0 || self.algorithm == 6
    }

    pub fn method_label(&self) -> String {
        match self.algorithm {
            0 => "Stored".into(),
            6 => format!("PAQ6 -m{}", self.mem),
            other => format!("Algorithm {other}"),
        }
    }

    pub fn unsupported_reason(&self) -> Option<String> {
        if self.algorithm != 0 && self.algorithm != 6 {
            Some(format!(
                "legacy KGB2 algorithm {} is not supported (only stored and PAQ6 archives are decoded)",
                self.algorithm
            ))
        } else {
            None
        }
    }

    pub fn format_label(&self) -> &'static str {
        match self.flavor {
            LegacyFlavor::V1 => "KGB · legacy 1.x",
            LegacyFlavor::V2 => "KGB · legacy 2 beta",
        }
    }

    pub fn to_entry_meta(&self, entry: &LegacyEntry) -> EntryMeta {
        let mut meta = if entry.is_dir {
            EntryMeta::dir(entry.path.clone())
        } else {
            EntryMeta::file(entry.path.clone(), entry.size)
        };
        meta.method = Some(self.method_label());
        meta.modified = entry.mtime;
        meta.encrypted = self.encrypted;
        if let Some(reason) = self.unsupported_reason() {
            meta.supported = false;
            meta.unsupported_reason = Some(reason);
        }
        meta
    }
}

struct ByteReader<'a> {
    file: &'a mut File,
    pos: u64,
}

impl<'a> ByteReader<'a> {
    fn new(file: &'a mut File) -> Self {
        Self { file, pos: 0 }
    }

    fn getb(&mut self) -> Result<Option<u8>> {
        let mut buf = [0u8; 1];
        loop {
            match self.file.read(&mut buf) {
                Ok(0) => return Ok(None),
                Ok(_) => {
                    self.pos += 1;
                    return Ok(Some(buf[0]));
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(KratError::Io(e)),
            }
        }
    }
}

fn read_legacy_line(reader: &mut ByteReader<'_>) -> Result<(Vec<u8>, Option<u8>)> {
    let mut out = Vec::new();
    loop {
        match reader.getb()? {
            None => return Ok((out, None)),
            Some(b) if b >= 32 || b == b'\t' => out.push(b),
            Some(b) if b == b'\r' || b == b'\n' => {
                if b == b'\r' {
                    let _ = reader.getb()?;
                }
                return Ok((out, Some(b)));
            }
            Some(b) => return Ok((out, Some(b))),
        }
    }
}

fn decode_legacy_name(bytes: &[u8]) -> String {
    match String::from_utf8(bytes.to_vec()) {
        Ok(text) => text,
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

fn parse_kgb1(file: &mut File, archive_size: u64) -> Result<LegacyHeader> {
    file.seek(SeekFrom::Start(0))?;
    let mut reader = ByteReader::new(file);
    let (first, terminator) = read_legacy_line(&mut reader)?;
    let first_text = String::from_utf8_lossy(&first).to_string();
    if !first_text.starts_with("KGB_arch") {
        return Err(KratError::UnsupportedFormat(
            "not a legacy KGB 1.x archive".into(),
        ));
    }
    let mut mem = 3u8;
    let trimmed = first_text.trim_end();
    if trimmed.len() >= 2 {
        let bytes = trimmed.as_bytes();
        if bytes[bytes.len() - 2] == b'-' && bytes[bytes.len() - 1].is_ascii_digit() {
            mem = bytes[bytes.len() - 1] - b'0';
        }
    }
    if terminator.is_none() {
        return Err(KratError::InvalidArchive(
            "legacy KGB header is truncated".into(),
        ));
    }

    let mut entries = Vec::new();
    let mut total_size = 0u64;
    loop {
        let (line, term) = read_legacy_line(&mut reader)?;
        if term.is_none() && line.is_empty() {
            return Err(KratError::InvalidArchive(
                "legacy KGB header is truncated".into(),
            ));
        }
        if line.len() <= 1 {
            if term == Some(26) {
                break;
            }
            if line.is_empty() {
                break;
            }
            continue;
        }
        let Some(tab) = line.iter().position(|&b| b == b'\t') else {
            return Err(KratError::InvalidArchive(
                "legacy KGB header line has no tab separator".into(),
            ));
        };
        let size_text = String::from_utf8_lossy(&line[..tab]);
        let size: i64 = size_text.trim().parse().map_err(|_| {
            KratError::InvalidArchive("invalid file size in legacy KGB header".into())
        })?;
        if size < 0 {
            continue;
        }
        let name = decode_legacy_name(&line[tab + 1..]);
        let size = size as u64;
        total_size = total_size.checked_add(size).ok_or_else(|| {
            KratError::InvalidArchive("size overflow in legacy KGB header".into())
        })?;
        entries.push(LegacyEntry {
            path: name,
            size,
            is_dir: false,
            mtime: None,
        });
    }
    let c1 = reader.getb()?;
    let c2 = reader.getb()?;
    if c1 != Some(12) || c2 != Some(0) {
        return Err(KratError::InvalidArchive(
            "legacy KGB header terminator is invalid".into(),
        ));
    }
    Ok(LegacyHeader {
        flavor: LegacyFlavor::V1,
        mem,
        algorithm: 6,
        encrypted: false,
        encryption_checksum: None,
        data_offset: reader.pos,
        entries,
        total_size,
        archive_size,
    })
}

fn read_uint(file: &mut File, width: usize) -> Result<Option<u64>> {
    let mut buf = vec![0u8; width];
    let mut filled = 0usize;
    while filled < width {
        match file.read(&mut buf[filled..]) {
            Ok(0) => return Ok(None),
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(KratError::Io(e)),
        }
    }
    Ok(Some(
        buf.iter()
            .enumerate()
            .fold(0u64, |acc, (i, &b)| acc | ((b as u64) << (8 * i))),
    ))
}

fn try_parse_kgb2(
    file: &mut File,
    width: usize,
    archive_size: u64,
) -> Result<Option<LegacyHeader>> {
    file.seek(SeekFrom::Start(0))?;
    let mut fixed = [0u8; 7];
    if file.read_exact(&mut fixed).is_err() {
        return Ok(None);
    }
    if &fixed[..4] != b"KGB2" {
        return Ok(None);
    }
    let enabled = fixed[4];
    let algorithm = fixed[5];
    let algo_mode = fixed[6];
    if enabled > 1 {
        return Ok(None);
    }
    let Some(count) = read_uint(file, width)? else {
        return Ok(None);
    };
    if count > 1_000_000 {
        return Ok(None);
    }
    let mut entries = Vec::with_capacity((count as usize).min(65536));
    let mut total_size = 0u64;
    for _ in 0..count {
        let Some(tmp_size) = read_uint(file, width)? else {
            return Ok(None);
        };
        if !(520..=4096).contains(&tmp_size) {
            return Ok(None);
        }
        let mut raw = vec![0u8; tmp_size as usize];
        if file.read_exact(&mut raw).is_err() {
            return Ok(None);
        }
        let attrib = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
        let mut time_bytes = [0u8; 8];
        time_bytes.copy_from_slice(&raw[24..32]);
        let time_write = i64::from_le_bytes(time_bytes);
        let mut size_bytes = [0u8; 8];
        size_bytes.copy_from_slice(&raw[32..40]);
        let raw_size = i64::from_le_bytes(size_bytes);
        let name_end = 40 + 260 * 2;
        let name_units: Vec<u16> = raw[40..name_end.min(raw.len())]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        if name_units.is_empty() {
            return Ok(None);
        }
        let name = String::from_utf16_lossy(&name_units);
        if name.is_empty() || name.contains('\u{fffd}') {
            return Ok(None);
        }
        let Some(_checksum) = read_uint(file, 8)? else {
            return Ok(None);
        };
        let is_dir = (attrib & 0x10) != 0 || raw_size < 0;
        let size = if is_dir { 0 } else { raw_size as u64 };
        total_size = total_size.saturating_add(size);
        entries.push(LegacyEntry {
            path: name,
            size,
            is_dir,
            mtime: (time_write > 0).then_some(time_write),
        });
    }
    let encryption_checksum = if enabled == 1 {
        match read_uint(file, 8)? {
            Some(value) => Some(value),
            None => return Ok(None),
        }
    } else {
        None
    };
    let data_offset = file.stream_position()?;
    if data_offset > archive_size {
        return Ok(None);
    }
    if algorithm == 0 && enabled == 0 && data_offset + total_size != archive_size {
        return Ok(None);
    }
    if algorithm != 0 && data_offset >= archive_size && total_size > 0 {
        return Ok(None);
    }
    let mem = if algorithm == 6 && algo_mode <= 9 {
        algo_mode
    } else if algorithm == 6 {
        3
    } else {
        0
    };
    Ok(Some(LegacyHeader {
        flavor: LegacyFlavor::V2,
        mem,
        algorithm,
        encrypted: enabled == 1,
        encryption_checksum,
        data_offset,
        entries,
        total_size,
        archive_size,
    }))
}

pub fn parse_legacy_header(path: &Path) -> Result<LegacyHeader> {
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("kge"))
        .unwrap_or(false)
    {
        return Err(KratError::UnsupportedFeature(
            "legacy .kge archives are not supported (encrypted KGB1 variant)".into(),
        ));
    }
    let meta = fs::metadata(path)?;
    let archive_size = meta.len();
    let mut file = File::open(path)?;
    let mut magic = [0u8; 8];
    let n = file.read(&mut magic)?;
    file.seek(SeekFrom::Start(0))?;
    if n >= 4 && &magic[..4] == b"KGB2" {
        if let Some(header) = try_parse_kgb2(&mut file, 4, archive_size)? {
            return Ok(header);
        }
        if let Some(header) = try_parse_kgb2(&mut file, 8, archive_size)? {
            return Ok(header);
        }
        return Err(KratError::InvalidArchive(
            "legacy KGB2 header could not be parsed".into(),
        ));
    }
    if n >= 8 && &magic[..8] == b"KGB_arch" {
        return parse_kgb1(&mut file, archive_size);
    }
    Err(KratError::UnsupportedFormat(
        "not a legacy KGB archive".into(),
    ))
}

struct TempGuard {
    path: PathBuf,
}

impl TempGuard {
    fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn remove(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        self.remove();
    }
}

struct TempArchive {
    inner: BufReader<File>,
    guard: TempGuard,
}

impl Drop for TempArchive {
    fn drop(&mut self) {
        self.guard.remove();
    }
}

impl Read for TempArchive {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.inner.read(buffer)
    }
}

fn create_temp_file() -> Result<(PathBuf, File)> {
    let directory = std::env::temp_dir();
    let pid = std::process::id();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    for _ in 0..64 {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!("{TEMP_PREFIX}{pid}-{stamp}-{counter}"));
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(KratError::Io(error)),
        }
    }
    Err(KratError::InvalidArchive(
        "could not create a temporary decryption file".into(),
    ))
}

fn password_key(password: &str) -> [u8; 32] {
    let mut key = [0u8; 32];
    let bytes = password.as_bytes();
    let length = bytes.len().min(key.len());
    key[..length].copy_from_slice(&bytes[..length]);
    key
}

fn decrypt_encrypted_body(
    archive: &Path,
    data_offset: u64,
    body_len: u64,
    cipher: &Aes256,
    expected_checksum: u64,
) -> Result<(PathBuf, File, TempGuard)> {
    let (path, mut output) = create_temp_file()?;
    let guard = TempGuard::new(path.clone());
    let mut input = File::open(archive)?;
    input.seek(SeekFrom::Start(data_offset))?;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut remaining = body_len;
    let mut checksum: u128 = 0;
    while remaining > 0 {
        let take = remaining.min(buffer.len() as u64) as usize;
        debug_assert_eq!(take % AES_BLOCK_SIZE, 0);
        input.read_exact(&mut buffer[..take])?;
        cipher
            .decrypt_ecb_in_place(&mut buffer[..take])
            .map_err(|_| KratError::InvalidArchive("AES block decryption failed".into()))?;
        checksum = checksum.wrapping_add(
            buffer[..take]
                .iter()
                .map(|&byte| byte as u128)
                .sum::<u128>(),
        );
        output.write_all(&buffer[..take])?;
        remaining -= take as u64;
    }
    output.flush()?;
    output.seek(SeekFrom::Start(0))?;
    if checksum % CHECKSUM_MOD != expected_checksum as u128 {
        return Err(KratError::WrongPassword);
    }
    Ok((path, output, guard))
}

enum LegacyStream {
    Stored(BufReader<File>),
    Paq6(Box<LegacyPaq6Decoder<BufReader<File>>>),
    TempStored(TempArchive),
    TempPaq6(Box<LegacyPaq6Decoder<TempArchive>>),
}

impl LegacyStream {
    fn read_exact_into(&mut self, buffer: &mut [u8]) -> Result<()> {
        match self {
            LegacyStream::Stored(reader) => {
                reader.read_exact(buffer)?;
                Ok(())
            }
            LegacyStream::Paq6(decoder) => decoder.decode_into(buffer),
            LegacyStream::TempStored(archive) => {
                archive.read_exact(buffer)?;
                Ok(())
            }
            LegacyStream::TempPaq6(decoder) => decoder.decode_into(buffer),
        }
    }
}

pub struct LegacyKgbReader {
    path: PathBuf,
    header: LegacyHeader,
    password: Option<String>,
}

impl LegacyKgbReader {
    pub fn open(path: impl AsRef<Path>, password: Option<String>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let header = parse_legacy_header(&path)?;
        Ok(Self {
            path,
            header,
            password: password.filter(|candidate| !candidate.is_empty()),
        })
    }

    pub fn header(&self) -> &LegacyHeader {
        &self.header
    }

    pub fn info(&self) -> ArchiveInfo {
        let entries = self
            .header
            .entries
            .iter()
            .map(|entry| self.header.to_entry_meta(entry))
            .collect();
        let mut warnings = Vec::new();
        if let Some(reason) = self.header.unsupported_reason() {
            warnings.push(reason);
        }
        ArchiveInfo {
            format: Format::Kgb,
            format_label: self.header.format_label().into(),
            path: self.path.display().to_string(),
            archive_size: self.header.archive_size,
            entries,
            total_size: self.header.total_size,
            total_compressed: Some(self.header.archive_size),
            encrypted: self.header.encrypted,
            solid: true,
            comment: None,
            warnings,
        }
    }

    fn open_stream(&self) -> Result<LegacyStream> {
        if let Some(reason) = self.header.unsupported_reason() {
            return Err(KratError::UnsupportedFeature(reason));
        }
        if self.header.encrypted {
            let password = self
                .password
                .as_deref()
                .ok_or(KratError::PasswordRequired)?;
            let expected_checksum = self.header.encryption_checksum.ok_or_else(|| {
                KratError::InvalidArchive(
                    "encrypted legacy KGB2 archive is missing its encryption checksum".into(),
                )
            })?;
            let body_len = self
                .header
                .archive_size
                .checked_sub(self.header.data_offset)
                .ok_or_else(|| KratError::InvalidArchive("invalid KGB2 data offset".into()))?;
            if body_len % AES_BLOCK_SIZE as u64 != 0 {
                return Err(KratError::InvalidArchive(
                    "encrypted legacy KGB2 body is not block aligned".into(),
                ));
            }
            let key = password_key(password);
            let cipher = Aes256::new(&key);
            let (_path, file, guard) = decrypt_encrypted_body(
                &self.path,
                self.header.data_offset,
                body_len,
                &cipher,
                expected_checksum,
            )?;
            return match self.header.algorithm {
                0 => Ok(LegacyStream::TempStored(TempArchive {
                    inner: BufReader::new(file),
                    guard,
                })),
                6 => {
                    let archive = TempArchive {
                        inner: BufReader::new(file),
                        guard,
                    };
                    Ok(LegacyStream::TempPaq6(Box::new(LegacyPaq6Decoder::new(
                        archive,
                        self.header.mem,
                    )?)))
                }
                _ => unreachable!(),
            };
        }
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(self.header.data_offset))?;
        match self.header.algorithm {
            0 => Ok(LegacyStream::Stored(BufReader::new(file))),
            6 => Ok(LegacyStream::Paq6(Box::new(LegacyPaq6Decoder::new(
                BufReader::new(file),
                self.header.mem,
            )?))),
            _ => unreachable!(),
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
        let header = &self.header;
        if let Some(reason) = header.unsupported_reason() {
            return Err(KratError::UnsupportedFeature(reason));
        }
        let selection: Option<HashSet<&str>> = options
            .selection
            .as_ref()
            .map(|names| names.iter().map(String::as_str).collect());
        let wants = |name: &str| match &selection {
            Some(set) => set.contains(name),
            None => true,
        };
        let mut warnings = Vec::new();
        let mut guard = BombGuard::new(options.limits.clone());
        for entry in &header.entries {
            sanitize_entry_path(&entry.path).map_err(|e| match e {
                KratError::UnsafePath(msg) => {
                    KratError::UnsafePath(format!("entry '{}': {msg}", entry.path))
                }
                other => other,
            })?;
            guard.check_entry(&header.to_entry_meta(entry))?;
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
        let wanted_files: Vec<usize> = header
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| !entry.is_dir && wants(&entry.path))
            .map(|(index, _)| index)
            .collect();
        let last_wanted = wanted_files.last().copied();
        let bytes_total: u64 = last_wanted
            .map(|last| {
                header.entries[..=last]
                    .iter()
                    .filter(|entry| !entry.is_dir)
                    .map(|entry| entry.size)
                    .sum()
            })
            .unwrap_or(0);
        let reporter = ProgressReporter::new(
            "extract",
            bytes_total,
            wanted_files.len() as u32,
            progress.clone(),
        );
        reporter.set_stage("Extracting legacy KGB stream");
        let mut stream = if last_wanted.is_some() {
            Some(self.open_stream()?)
        } else {
            None
        };

        let mut files_extracted = 0u32;
        let mut dirs_created = 0u32;
        let mut bytes_written = 0u64;
        let mut entries_skipped = 0u32;
        let mut buf = vec![0u8; 128 * 1024];
        let policy = options.effective_conflict();

        for (index, entry) in header.entries.iter().enumerate() {
            cancel.check()?;
            let Some(last) = last_wanted else {
                break;
            };
            if index > last {
                break;
            }
            if entry.is_dir {
                if wants(&entry.path) {
                    let target = prepare_output_path(&options.dest, &entry.path)?;
                    if !target.exists() {
                        fs::create_dir_all(&target)?;
                        dirs_created += 1;
                    }
                }
                continue;
            }
            let wanted = wants(&entry.path);
            let resolved = if wanted {
                resolve_conflict_target(&options.dest, &entry.path, policy)?
            } else {
                None
            };
            if let Some(target_path) = resolved {
                let mut staged = StagedFile::create(&target_path, true)?;
                let mut remaining = entry.size;
                while remaining > 0 {
                    cancel.check()?;
                    let take = remaining.min(buf.len() as u64) as usize;
                    stream
                        .as_mut()
                        .expect("stream exists for selected files")
                        .read_exact_into(&mut buf[..take])?;
                    guard.record_written(take as u64)?;
                    staged.write_all(&buf[..take])?;
                    remaining -= take as u64;
                    reporter.add_bytes(take as u64, Some(&entry.path));
                }
                staged.commit()?;
                files_extracted += 1;
                bytes_written += entry.size;
                reporter.add_file();
            } else {
                let mut remaining = entry.size;
                let stream = stream.as_mut().expect("stream exists while skipping");
                while remaining > 0 {
                    cancel.check()?;
                    let take = remaining.min(buf.len() as u64) as usize;
                    stream.read_exact_into(&mut buf[..take])?;
                    remaining -= take as u64;
                    reporter.add_bytes(take as u64, Some(&entry.path));
                }
                entries_skipped += 1;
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
        if let Some(reason) = header.unsupported_reason() {
            return Err(KratError::UnsupportedFeature(reason));
        }
        let mut guard = BombGuard::new(SecurityLimits::default());
        for entry in &header.entries {
            guard.check_entry(&header.to_entry_meta(entry))?;
        }
        let file_count = header.entries.iter().filter(|entry| !entry.is_dir).count() as u32;
        let reporter =
            ProgressReporter::new("test", header.total_size, file_count, progress.clone());
        reporter.set_stage("Verifying legacy KGB stream");
        let mut stream = self.open_stream()?;
        let mut buf = vec![0u8; 128 * 1024];
        let mut files_checked = 0u32;
        let mut bytes_verified = 0u64;
        for entry in &header.entries {
            cancel.check()?;
            if entry.is_dir {
                continue;
            }
            let mut remaining = entry.size;
            while remaining > 0 {
                cancel.check()?;
                let take = remaining.min(buf.len() as u64) as usize;
                stream.read_exact_into(&mut buf[..take])?;
                remaining -= take as u64;
                bytes_verified += take as u64;
                reporter.add_bytes(take as u64, Some(&entry.path));
            }
            files_checked += 1;
            reporter.add_file();
        }
        reporter.finish("Verification complete");
        Ok(TestReport {
            format: Format::Kgb,
            ok: true,
            files_checked,
            bytes_verified,
            failures: Vec::new(),
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
}
