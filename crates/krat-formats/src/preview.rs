use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::split;
use krat_core::{
    sanitize_entry_path, CancelToken, ConflictPolicy, ExtractOptions, Format, KratError,
    OpenOptions, ProgressSink, Result, SecurityLimits,
};
use serde::Serialize;
use sevenz_rust2::{ArchiveReader, EntryDecision, Password};

#[derive(Debug, Clone, Serialize)]
pub struct PreviewData {
    pub kind: String,
    pub text: String,
    pub bytes_shown: u64,
    pub total_size: u64,
    pub truncated: bool,
}

fn unsupported() -> KratError {
    KratError::UnsupportedFeature(
        "Quick Look preview is available for ZIP, 7z, RAR, KGB and ZPAQ archives.".into(),
    )
}

pub fn preview_entry(
    path: &Path,
    password: Option<&str>,
    entry_name: &str,
    max_bytes: usize,
) -> Result<PreviewData> {
    let max_bytes = max_bytes.clamp(1024, 256 * 1024);
    if split::split_parts_for(path).is_some() {
        let (tmp, _) = split::join_split(path)?;
        let result = preview_entry_raw(&tmp, Some(path), password, entry_name, max_bytes);
        let _ = std::fs::remove_file(&tmp);
        return result;
    }
    preview_entry_raw(path, None, password, entry_name, max_bytes)
}

fn preview_entry_raw(
    path: &Path,
    hint: Option<&Path>,
    password: Option<&str>,
    entry_name: &str,
    max_bytes: usize,
) -> Result<PreviewData> {
    let detection = crate::sniff_with_hint(path, hint)?;
    match detection.format {
        Format::Zip => preview_zip(path, password, entry_name, max_bytes),
        Format::SevenZip => preview_7z(path, password, entry_name, max_bytes),
        Format::Rar => preview_rar(path, password, entry_name, max_bytes),
        Format::Kgb
        | Format::Zpaq
        | Format::Lha
        | Format::Arj
        | Format::Zoo
        | Format::Arc
        | Format::Pak
        | Format::Cab => preview_by_extraction(path, password, entry_name, max_bytes),
        #[allow(unreachable_patterns)]
        _ => Err(unsupported()),
    }
}

const RAR_PREVIEW_STOP: &str = "krat rar preview cap reached";
const RAR_DECODE_STOP: &str = "krat rar decode cap reached";
const RAR_DECODE_LIMIT: u64 = 256 * 1024 * 1024;

struct RarPreviewSink<'a> {
    entry_name: &'a str,
    max_bytes: usize,
    out: Vec<u8>,
    found: bool,
    size: u64,
    stopped: bool,
    too_far: bool,
    is_link: bool,
    is_dir: bool,
    abort_after_target: bool,
    decoded: u64,
}

impl<'a> rarchive::Sink for RarPreviewSink<'a> {
    fn begin(&mut self, entry: &rarchive::Entry) -> io::Result<bool> {
        if entry.name == self.entry_name {
            self.found = true;
            self.size = entry.size;
            self.is_link = entry.is_link;
            self.is_dir = entry.is_dir;
            return Ok(true);
        }
        Ok(self.abort_after_target)
    }

    fn data(&mut self, bytes: &[u8]) -> io::Result<()> {
        if !self.found {
            if self.abort_after_target {
                self.decoded = self.decoded.saturating_add(bytes.len() as u64);
                if self.decoded > RAR_DECODE_LIMIT {
                    self.too_far = true;
                    return Err(io::Error::other(RAR_DECODE_STOP));
                }
            }
            return Ok(());
        }
        let remaining = self.max_bytes.saturating_sub(self.out.len());
        if remaining > 0 {
            let take = remaining.min(bytes.len());
            self.out.extend_from_slice(&bytes[..take]);
        }
        if self.size > self.max_bytes as u64 && self.out.len() >= self.max_bytes {
            self.stopped = true;
            return Err(io::Error::other(RAR_PREVIEW_STOP));
        }
        if self.abort_after_target && self.out.len() as u64 >= self.size {
            self.stopped = true;
            return Err(io::Error::other(RAR_PREVIEW_STOP));
        }
        Ok(())
    }

    fn end(&mut self, entry: &rarchive::Entry) -> io::Result<()> {
        if self.abort_after_target
            && entry.name == self.entry_name
            && self.found
            && self.out.len() as u64 >= self.size
        {
            self.stopped = true;
            return Err(io::Error::other(RAR_PREVIEW_STOP));
        }
        Ok(())
    }
}

fn preview_rar(
    path: &Path,
    password: Option<&str>,
    entry_name: &str,
    max_bytes: usize,
) -> Result<PreviewData> {
    let password = password.filter(|p| !p.is_empty());
    let archive =
        rarchive::Archive::open_with_password(path, password).map_err(crate::rar::map_rar_error)?;
    let target = archive
        .entries()
        .iter()
        .find(|entry| entry.name == entry_name);
    let Some(target) = target else {
        return Err(KratError::InvalidArchive(format!(
            "entry '{entry_name}' was not found in the archive"
        )));
    };
    if target.is_dir {
        return Err(KratError::InvalidArchive(
            "folders cannot be previewed".into(),
        ));
    }
    if target.is_link {
        return Err(KratError::InvalidArchive(
            "symbolic links cannot be previewed".into(),
        ));
    }
    if let Some((entry, why)) = archive.unsupported() {
        if entry.name == entry_name {
            return Err(KratError::UnsupportedFeature(format!(
                "RAR member '{}' cannot be previewed: {why}",
                entry.name
            )));
        }
    }
    archive
        .verify_password()
        .map_err(crate::rar::map_rar_error)?;
    let solid = archive.is_solid();
    let mut sink = RarPreviewSink {
        entry_name,
        max_bytes,
        out: Vec::with_capacity(max_bytes.min(64 * 1024)),
        found: false,
        size: 0,
        stopped: false,
        too_far: false,
        is_link: false,
        is_dir: false,
        abort_after_target: solid,
        decoded: 0,
    };
    let result = archive.extract(&mut sink);
    if sink.too_far {
        return Err(KratError::UnsupportedFeature(format!(
            "solid RAR entry '{entry_name}' is too far into the archive (exceeded 256 MiB decoded before it)"
        )));
    }
    if !(sink.stopped && result.is_err()) {
        result.map_err(crate::rar::map_rar_error)?;
    }
    if !sink.found {
        return Err(KratError::InvalidArchive(format!(
            "entry '{entry_name}' was not found in the archive"
        )));
    }
    if sink.is_dir {
        return Err(KratError::InvalidArchive(
            "folders cannot be previewed".into(),
        ));
    }
    if sink.is_link {
        return Err(KratError::InvalidArchive(
            "symbolic links cannot be previewed".into(),
        ));
    }
    let truncated = sink.size > sink.out.len() as u64;
    Ok(build_preview(&sink.out, sink.size, truncated))
}

fn preview_zip(
    path: &Path,
    password: Option<&str>,
    entry_name: &str,
    max_bytes: usize,
) -> Result<PreviewData> {
    let file = File::open(path)?;
    let mut archive = zip::ZipArchive::new(file).map_err(crate::zip::map_zip_err)?;
    let mut found: Option<(usize, u64, bool)> = None;
    for index in 0..archive.len() {
        let entry = archive
            .by_index_data(index)
            .map_err(crate::zip::map_zip_err)?;
        if entry.name().map(|name| name == entry_name).unwrap_or(false) {
            if entry.is_dir() {
                return Err(KratError::InvalidArchive(
                    "folders cannot be previewed".into(),
                ));
            }
            found = Some((index, entry.size(), entry.encrypted()));
            break;
        }
    }
    let (index, size, encrypted) = found.ok_or_else(|| {
        KratError::InvalidArchive(format!("entry '{entry_name}' was not found in the archive"))
    })?;
    let mut entry = if encrypted {
        let password = password.ok_or(KratError::PasswordRequired)?;
        archive
            .by_index_decrypt(index, password.as_bytes())
            .map_err(crate::zip::map_zip_err)?
    } else {
        archive.by_index(index).map_err(crate::zip::map_zip_err)?
    };
    let mut out = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    let want_total = max_bytes as u64;
    while (out.len() as u64) < want_total {
        let want = (want_total - out.len() as u64).min(buf.len() as u64) as usize;
        let n = match entry.read(&mut buf[..want]) {
            Ok(n) => n,
            Err(err) => {
                if encrypted {
                    return Err(KratError::InvalidArchive(format!(
                        "could not read encrypted entry '{entry_name}' (wrong password or corrupted data): {err}"
                    )));
                }
                return Err(KratError::Io(err));
            }
        };
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
    }
    let truncated = size > out.len() as u64;
    Ok(build_preview(&out, size, truncated))
}

const SEVENZ_SOLID_PREVIEW_STOP: &str = "krat 7z solid decode cap reached";
const SEVENZ_SOLID_DECODE_LIMIT: u64 = 256 * 1024 * 1024;
const PREVIEW_TEMP_SLACK: u64 = 1024 * 1024;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "krat-preview-{}-{}-{}",
            std::process::id(),
            stamp,
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o700));
        }
        Ok(Self { path })
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn preview_by_extraction(
    path: &Path,
    password: Option<&str>,
    entry_name: &str,
    max_bytes: usize,
) -> Result<PreviewData> {
    let mut reader = crate::open_archive(
        path,
        OpenOptions::with_password(password.map(|p| p.to_string())),
    )?;
    let info = reader.info().clone();
    let target = info
        .entries
        .iter()
        .find(|entry| entry.path == entry_name)
        .ok_or_else(|| {
            KratError::InvalidArchive(format!("entry '{entry_name}' was not found in the archive"))
        })?;
    if target.is_dir {
        return Err(KratError::InvalidArchive(
            "folders cannot be previewed".into(),
        ));
    }
    if target.is_symlink {
        return Err(KratError::InvalidArchive(
            "symbolic links cannot be previewed".into(),
        ));
    }
    if !target.supported {
        let reason = target
            .unsupported_reason
            .as_deref()
            .unwrap_or("unsupported format");
        return Err(KratError::UnsupportedFeature(format!(
            "entry '{entry_name}' cannot be previewed: {reason}"
        )));
    }

    let temp = TempDir::new()?;
    let cap = max_bytes as u64;
    let limits = SecurityLimits {
        max_total_bytes: info.total_size.max(cap + PREVIEW_TEMP_SLACK),
        max_entry_bytes: cap + PREVIEW_TEMP_SLACK,
        max_entries: info.entries.len().max(1),
        max_compression_ratio: 0,
        ratio_grace_bytes: 0,
        allow_symlinks: false,
    };
    let options = ExtractOptions {
        dest: temp.path.clone(),
        selection: Some(vec![entry_name.to_string()]),
        overwrite: true,
        conflict: ConflictPolicy::Overwrite,
        limits,
    };
    reader.extract(&options, &ProgressSink::none(), &CancelToken::new())?;
    let relative = sanitize_entry_path(entry_name).map_err(|err| match err {
        KratError::UnsafePath(message) => KratError::InvalidArchive(format!(
            "entry '{entry_name}' is not previewable: {message}"
        )),
        other => other,
    })?;
    let mut file = File::open(temp.path.join(relative)).map_err(|err| {
        KratError::InvalidArchive(format!("extracted entry '{entry_name}' is missing: {err}"))
    })?;
    let mut out = Vec::with_capacity(max_bytes.min(64 * 1024));
    let mut buf = [0u8; 64 * 1024];
    let mut remaining = max_bytes as u64;
    while remaining > 0 {
        let want = remaining.min(buf.len() as u64) as usize;
        let n = file.read(&mut buf[..want]).map_err(KratError::Io)?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        remaining -= n as u64;
    }
    let truncated = target.size > out.len() as u64;
    Ok(build_preview(&out, target.size, truncated))
}

fn preview_7z(
    path: &Path,
    password: Option<&str>,
    entry_name: &str,
    max_bytes: usize,
) -> Result<PreviewData> {
    let password = password.unwrap_or("");
    let password_supplied = !password.is_empty();
    let mut reader = ArchiveReader::open(path, Password::from(password))
        .map_err(|err| crate::sevenz::map_open_7z(err, password_supplied))?;
    let mut target_exists = false;
    let mut target_is_directory = false;
    for file in reader.archive().files.iter() {
        if file.name == entry_name {
            if file.is_directory {
                target_is_directory = true;
            } else {
                target_exists = true;
            }
        }
    }
    if target_is_directory && !target_exists {
        return Err(KratError::InvalidArchive(
            "folders cannot be previewed".into(),
        ));
    }
    if !target_exists {
        return Err(KratError::InvalidArchive(format!(
            "entry '{entry_name}' was not found in the archive"
        )));
    }
    let solid = reader.archive().is_solid;
    let mut out = Vec::new();
    let mut found = false;
    let mut size = 0u64;
    let mut read_error: Option<KratError> = None;
    let mut skipped = 0u64;
    let iteration = reader.for_each_entries_with_decision(|entry, data| {
        if !found && entry.name == entry_name && !entry.is_directory {
            found = true;
            size = entry.size;
            let mut buf = [0u8; 64 * 1024];
            while (out.len() as u64) < max_bytes as u64 {
                let want = (max_bytes as u64 - out.len() as u64).min(buf.len() as u64) as usize;
                match data.read(&mut buf[..want]) {
                    Ok(0) => break,
                    Ok(n) => out.extend_from_slice(&buf[..n]),
                    Err(err) => {
                        read_error = Some(KratError::Io(err));
                        return Err(sevenz_rust2::Error::Other("krat preview stop".into()));
                    }
                }
            }
            return Ok(EntryDecision::Stop);
        }
        if solid {
            let mut buf = [0u8; 64 * 1024];
            loop {
                match data.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        skipped = skipped.saturating_add(n as u64);
                        if skipped > SEVENZ_SOLID_DECODE_LIMIT {
                            return Err(sevenz_rust2::Error::Other(
                                SEVENZ_SOLID_PREVIEW_STOP.into(),
                            ));
                        }
                    }
                    Err(err) => {
                        read_error = Some(KratError::Io(err));
                        return Err(sevenz_rust2::Error::Other("krat preview stop".into()));
                    }
                }
            }
        }
        Ok(EntryDecision::Continue)
    });
    if let Some(err) = read_error {
        return Err(err);
    }
    if let Err(err) = iteration {
        if let sevenz_rust2::Error::Other(message) = &err {
            if message == SEVENZ_SOLID_PREVIEW_STOP {
                return Err(KratError::UnsupportedFeature(format!(
                    "solid 7z entry '{entry_name}' is too far into the archive (exceeded 256 MiB decoded before it)"
                )));
            }
        }
        return Err(match err {
            sevenz_rust2::Error::ChecksumVerificationFailed
            | sevenz_rust2::Error::NextHeaderCrcMismatch
                if password_supplied =>
            {
                KratError::WrongPassword
            }
            sevenz_rust2::Error::MaybeBadPassword(_) => KratError::WrongPassword,
            other => crate::sevenz::map_open_7z(other, password_supplied),
        });
    }
    if !found {
        return Err(KratError::InvalidArchive(format!(
            "entry '{entry_name}' was not found in the archive"
        )));
    }
    let truncated = size > out.len() as u64;
    Ok(build_preview(&out, size, truncated))
}

fn build_preview(bytes: &[u8], total_size: u64, truncated: bool) -> PreviewData {
    if total_size == 0 || bytes.is_empty() {
        return PreviewData {
            kind: "empty".into(),
            text: "This file is empty.".into(),
            bytes_shown: 0,
            total_size,
            truncated: false,
        };
    }
    let controls = bytes
        .iter()
        .filter(|&&b| b < 9 || (b > 13 && b < 32))
        .count();
    let text_like = !bytes.contains(&0) && controls * 50 <= bytes.len();
    if text_like {
        let text = String::from_utf8_lossy(bytes).to_string();
        PreviewData {
            kind: "text".into(),
            text,
            bytes_shown: bytes.len() as u64,
            total_size,
            truncated,
        }
    } else {
        let shown = bytes.len().min(512);
        let mut text = String::new();
        for (row, chunk) in bytes[..shown].chunks(16).enumerate() {
            text.push_str(&format!("{:08x}  ", row * 16));
            for byte in chunk {
                text.push_str(&format!("{byte:02x} "));
            }
            for _ in chunk.len()..16 {
                text.push_str("   ");
            }
            text.push(' ');
            for &byte in chunk {
                text.push(if (32..127).contains(&byte) {
                    byte as char
                } else {
                    '.'
                });
            }
            text.push('\n');
        }
        PreviewData {
            kind: "hex".into(),
            text,
            bytes_shown: shown as u64,
            total_size,
            truncated: total_size > shown as u64,
        }
    }
}
