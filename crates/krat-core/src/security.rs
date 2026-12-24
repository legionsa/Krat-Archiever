use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{KratError, Result};
use crate::model::{ConflictPolicy, EntryMeta, SecurityLimits};

fn has_drive_prefix(part: &str) -> bool {
    let bytes = part.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn is_windows_reserved_name(part: &str) -> bool {
    let trimmed = part.trim_end_matches([' ', '.']);
    let stem = trimmed.split('.').next().unwrap_or("");
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let bytes = upper.as_bytes();
    bytes.len() == 4
        && (upper.starts_with("COM") || upper.starts_with("LPT"))
        && matches!(bytes[3], b'1'..=b'9')
}

pub fn sanitize_entry_path(name: &str) -> Result<PathBuf> {
    if name.is_empty() {
        return Err(KratError::UnsafePath("empty entry name".into()));
    }
    if name.contains('\0') {
        return Err(KratError::UnsafePath(
            "entry name contains a NUL byte".into(),
        ));
    }
    let normalized = name.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(KratError::UnsafePath(format!(
            "absolute path is not allowed: {name}"
        )));
    }
    let mut clean: Vec<&str> = Vec::new();
    for part in normalized.split('/') {
        match part {
            "" | "." => continue,
            ".." => {
                return Err(KratError::UnsafePath(format!(
                    "path traversal segment '..' is not allowed: {name}"
                )));
            }
            other => {
                if has_drive_prefix(other) {
                    return Err(KratError::UnsafePath(format!(
                        "absolute drive path is not allowed: {name}"
                    )));
                }
                if other.chars().any(|c| c == '\u{7f}' || (c as u32) < 0x20) {
                    return Err(KratError::UnsafePath(format!(
                        "entry name contains control characters: {name}"
                    )));
                }
                if other.contains(':') {
                    return Err(KratError::UnsafePath(format!(
                        "colon is not allowed in entry names (Windows drive/alternate data stream): {name}"
                    )));
                }
                if other.ends_with('.') || other.ends_with(' ') {
                    return Err(KratError::UnsafePath(format!(
                        "entry component ends with a dot or space (unsafe on Windows): {name}"
                    )));
                }
                if is_windows_reserved_name(other) {
                    return Err(KratError::UnsafePath(format!(
                        "entry uses a reserved Windows device name: {name}"
                    )));
                }
                clean.push(other);
            }
        }
    }
    if clean.is_empty() {
        return Err(KratError::UnsafePath(format!(
            "entry resolves to an empty path: {name}"
        )));
    }
    let mut path = PathBuf::new();
    for part in clean {
        path.push(part);
    }
    Ok(path)
}

pub fn prepare_output_path(root: &Path, archive_name: &str) -> Result<PathBuf> {
    let rel = sanitize_entry_path(archive_name)?;
    let target = root.join(rel);
    let parent = target.parent().ok_or_else(|| {
        KratError::UnsafePath(format!("entry has no parent directory: {archive_name}"))
    })?;
    fs::create_dir_all(parent)?;
    let root_canon = fs::canonicalize(root)?;
    let parent_canon = fs::canonicalize(parent)?;
    if !parent_canon.starts_with(&root_canon) {
        return Err(KratError::UnsafePath(format!(
            "entry escapes the output directory: {archive_name}"
        )));
    }
    Ok(target)
}

/// Resolve where an extracted file or symlink should be written when the
/// destination already exists. Returns `Ok(None)` when the entry should be
/// skipped under [`ConflictPolicy::Skip`], or the concrete path to write
/// (with a numbered suffix for [`ConflictPolicy::Rename`]).
pub fn resolve_conflict_target(
    dest: &Path,
    archive_path: &str,
    policy: ConflictPolicy,
) -> Result<Option<PathBuf>> {
    let target = prepare_output_path(dest, archive_path)?;
    match fs::symlink_metadata(&target) {
        Ok(meta) if meta.file_type().is_symlink() || meta.is_dir() => match policy {
            ConflictPolicy::Skip => Ok(None),
            ConflictPolicy::Rename => Ok(Some(rename_conflict_target(&target)?)),
            ConflictPolicy::Overwrite if meta.is_dir() => Err(KratError::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} is an existing directory", target.display()),
            ))),
            ConflictPolicy::Overwrite => Ok(Some(target)),
        },
        Ok(_) => match policy {
            ConflictPolicy::Skip => Ok(None),
            ConflictPolicy::Rename => Ok(Some(rename_conflict_target(&target)?)),
            ConflictPolicy::Overwrite => Ok(Some(target)),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Some(target)),
        Err(e) => Err(e.into()),
    }
}

fn rename_conflict_target(target: &Path) -> Result<PathBuf> {
    let parent = target.parent().ok_or_else(|| {
        KratError::UnsafePath(format!("{} has no parent directory", target.display()))
    })?;
    let file_name = target
        .file_name()
        .ok_or_else(|| KratError::UnsafePath(format!("{} has no file name", target.display())))?;
    let name = file_name.to_string_lossy().to_string();
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name.as_str(), ""),
    };
    for attempt in 1..=10_000u64 {
        let candidate = if ext.is_empty() {
            format!("{} ({attempt})", stem)
        } else {
            format!("{} ({attempt}){}", stem, ext)
        };
        let candidate_path = parent.join(&candidate);
        match fs::symlink_metadata(&candidate_path) {
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(candidate_path),
            Err(e) => return Err(e.into()),
        }
    }
    Err(KratError::Other(format!(
        "could not find a non-conflicting name for {} after 10000 attempts",
        target.display()
    )))
}

pub fn validate_symlink_target(entry_name: &str, target: &str) -> Result<()> {
    if target.is_empty() || target.contains('\0') {
        return Err(KratError::UnsafePath(format!(
            "symlink '{entry_name}' has an empty or invalid target"
        )));
    }
    let normalized = target.replace('\\', "/");
    let first = normalized.split('/').next().unwrap_or("");
    if normalized.starts_with('/') || has_drive_prefix(first) {
        return Err(KratError::UnsafePath(format!(
            "symlink '{entry_name}' points to an absolute location '{target}'"
        )));
    }
    let rel = sanitize_entry_path(entry_name)?;
    let mut depth = rel.parent().map(|p| p.components().count()).unwrap_or(0) as isize;
    for part in normalized.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                depth -= 1;
                if depth < 0 {
                    return Err(KratError::UnsafePath(format!(
                        "symlink '{entry_name}' escapes the output directory via '{target}'"
                    )));
                }
            }
            other => {
                if has_drive_prefix(other) {
                    return Err(KratError::UnsafePath(format!(
                        "symlink '{entry_name}' contains a drive prefix"
                    )));
                }
                depth += 1;
            }
        }
    }
    Ok(())
}

pub fn create_symlink(target: &str, link_path: &Path) -> Result<()> {
    if let Some(parent) = link_path.parent() {
        fs::create_dir_all(parent)?;
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link_path)?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (target, link_path);
        Err(KratError::UnsupportedFeature(
            "symlink extraction is not supported on this platform".into(),
        ))
    }
}

#[derive(Debug)]
pub struct BombGuard {
    limits: SecurityLimits,
    entries: usize,
    declared_total: u64,
    written_total: u64,
}

impl BombGuard {
    pub fn new(limits: SecurityLimits) -> Self {
        Self {
            limits,
            entries: 0,
            declared_total: 0,
            written_total: 0,
        }
    }

    pub fn check_entry(&mut self, entry: &EntryMeta) -> Result<()> {
        self.entries += 1;
        if self.entries > self.limits.max_entries {
            return Err(KratError::BombGuard(format!(
                "archive declares more than {} entries",
                self.limits.max_entries
            )));
        }
        if entry.size > self.limits.max_entry_bytes {
            return Err(KratError::BombGuard(format!(
                "entry '{}' declares {} bytes, above the per-entry limit of {} bytes",
                entry.path, entry.size, self.limits.max_entry_bytes
            )));
        }
        self.declared_total = self.declared_total.saturating_add(entry.size);
        if self.declared_total > self.limits.max_total_bytes {
            return Err(KratError::BombGuard(format!(
                "archive declares more than the total output limit of {} bytes",
                self.limits.max_total_bytes
            )));
        }
        if self.limits.max_compression_ratio > 0 {
            if let Some(compressed) = entry.compressed_size {
                if compressed > 0
                    && entry.size > self.limits.ratio_grace_bytes
                    && entry.size > compressed.saturating_mul(self.limits.max_compression_ratio)
                {
                    return Err(KratError::BombGuard(format!(
                        "entry '{}' expands {} bytes from {} compressed bytes (limit {}:1)",
                        entry.path, entry.size, compressed, self.limits.max_compression_ratio
                    )));
                }
            }
        }
        Ok(())
    }

    pub fn record_written(&mut self, bytes: u64) -> Result<()> {
        self.written_total = self.written_total.saturating_add(bytes);
        if self.written_total > self.limits.max_total_bytes {
            return Err(KratError::BombGuard(format!(
                "extraction exceeded the total output limit of {} bytes",
                self.limits.max_total_bytes
            )));
        }
        if self.written_total > self.declared_total.saturating_add(64 * 1024 * 1024) {
            return Err(KratError::BombGuard(
                "archive wrote more data than its headers declared".into(),
            ));
        }
        Ok(())
    }

    pub fn written_total(&self) -> u64 {
        self.written_total
    }
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct StagedFile {
    temp_path: PathBuf,
    final_path: PathBuf,
    file: Option<File>,
    committed: bool,
    overwrite: bool,
}

impl StagedFile {
    pub fn create(final_path: &Path, overwrite: bool) -> Result<Self> {
        if let Ok(meta) = fs::symlink_metadata(final_path) {
            if meta.file_type().is_symlink() {
                return Err(KratError::UnsafePath(format!(
                    "refusing to overwrite symlink {}",
                    final_path.display()
                )));
            }
            if meta.is_dir() {
                return Err(KratError::Io(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} is an existing directory", final_path.display()),
                )));
            }
            if !overwrite {
                return Err(KratError::Io(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} already exists", final_path.display()),
                )));
            }
        }
        let parent = final_path.parent().ok_or_else(|| {
            KratError::UnsafePath(format!("{} has no parent directory", final_path.display()))
        })?;
        fs::create_dir_all(parent)?;
        let base = final_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "file".to_string());
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_path = parent.join(format!(
            ".{base}.krat-part-{}-{counter}",
            std::process::id()
        ));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        Ok(Self {
            temp_path,
            final_path: final_path.to_path_buf(),
            file: Some(file),
            committed: false,
            overwrite,
        })
    }

    pub fn write_all(&mut self, buf: &[u8]) -> Result<()> {
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| KratError::Other("staged file is already closed".into()))?;
        file.write_all(buf)?;
        Ok(())
    }

    pub fn file_mut(&mut self) -> Result<&mut File> {
        self.file
            .as_mut()
            .ok_or_else(|| KratError::Other("staged file is already closed".into()))
    }

    pub fn commit(mut self) -> Result<()> {
        if let Some(mut file) = self.file.take() {
            file.flush()?;
        }
        if self.overwrite {
            #[cfg(windows)]
            {
                let _ = fs::remove_file(&self.final_path);
            }
        }
        fs::rename(&self.temp_path, &self.final_path)?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        if !self.committed {
            self.file.take();
            let _ = fs::remove_file(&self.temp_path);
        }
    }
}
