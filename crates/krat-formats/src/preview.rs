use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use crate::split;
use krat_core::{Format, KgbFlavor, KratError, Result};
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
        "Quick Look preview is available for ZIP entries and non-solid 7z/RAR archives only."
            .into(),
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
        Format::Kgb if detection.kgb_flavor == Some(KgbFlavor::Krat) => {
            Err(KratError::UnsupportedFeature(
                "Quick Look preview is available for ZIP entries and non-solid 7z/RAR archives only. KGB is a solid stream.".into(),
            ))
        }
        Format::Kgb => Err(KratError::UnsupportedFeature(
            "Legacy KGB is a solid PAQ6 stream. Quick Look preview is available for ZIP entries and non-solid 7z/RAR archives only.".into(),
        )),
        _ => Err(unsupported()),
    }
}

const RAR_PREVIEW_STOP: &str = "krat rar preview cap reached";

struct RarPreviewSink<'a> {
    entry_name: &'a str,
    max_bytes: usize,
    out: Vec<u8>,
    found: bool,
    size: u64,
    stopped: bool,
    is_link: bool,
    is_dir: bool,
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
        Ok(false)
    }

    fn data(&mut self, bytes: &[u8]) -> io::Result<()> {
        if !self.found {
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
        Ok(())
    }

    fn end(&mut self, _: &rarchive::Entry) -> io::Result<()> {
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
    if archive.is_solid() {
        return Err(KratError::UnsupportedFeature(
            "Quick Look preview is available for non-solid RAR archives only. This archive is a solid block.".into(),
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
    let mut sink = RarPreviewSink {
        entry_name,
        max_bytes,
        out: Vec::with_capacity(max_bytes.min(64 * 1024)),
        found: false,
        size: 0,
        stopped: false,
        is_link: false,
        is_dir: false,
    };
    let result = archive.extract(&mut sink);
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
    if reader.archive().is_solid {
        return Err(KratError::UnsupportedFeature(
            "Quick Look preview is available for non-solid 7z archives only. This archive is one solid block.".into(),
        ));
    }
    let mut out = Vec::new();
    let mut found = false;
    let mut size = 0u64;
    let mut read_error: Option<KratError> = None;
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
        Ok(EntryDecision::Continue)
    });
    if let Some(err) = read_error {
        return Err(err);
    }
    if let Err(err) = iteration {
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
