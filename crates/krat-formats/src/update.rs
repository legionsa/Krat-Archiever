use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use krat_core::{
    collect_sources, CancelToken, CreateOptions, CreateReport, ExtractOptions, Format, KgbFlavor,
    KratError, OpenOptions, ProgressReporter, ProgressSink, Result, SecurityLimits,
};
use zip::result::ZipError;
use zip::{AesMode, CompressionMethod, ZipArchive, ZipWriter};

use crate::util::{check_destination, next_temp_counter};
use crate::zip::unix_to_zip_datetime;

/// Options for updating an existing archive in place.
#[derive(Debug, Clone, Default)]
pub struct UpdateOptions {
    pub level: Option<u8>,
    pub preset: Option<krat_core::Preset>,
    pub password: Option<String>,
    pub allow_symlinks: bool,
    pub limits: SecurityLimits,
}

impl UpdateOptions {
    pub fn effective_level(&self) -> u8 {
        self.level.unwrap_or(0)
    }

    pub fn effective_preset(&self, format: Format) -> krat_core::Preset {
        self.preset
            .unwrap_or_else(|| krat_core::Preset::from_format(format))
    }

    pub fn effective_password(&self) -> Option<&str> {
        self.password.as_deref().filter(|p| !p.is_empty())
    }
}

/// Add or replace entries in an existing archive, preserving unmatched entries.
///
/// ZIP fast path copies existing entries with `raw_copy_file` (no recompression) and
/// appends/replaces new sources. Other formats fall back to an extract-then-rewrite.
/// The operation is atomic: the original archive is never corrupted on error.
pub fn update_archive(
    archive: &Path,
    sources: &[PathBuf],
    options: &UpdateOptions,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<CreateReport> {
    let started = Instant::now();
    cancel.check()?;
    if sources.is_empty() {
        return Err(KratError::Other(
            "no input files or folders were provided".into(),
        ));
    }
    let detection = krat_core::sniff(archive)?;
    match detection.format {
        Format::Zip => {
            update_zip_fast_path(archive, sources, options, progress, cancel, started)
        }
        Format::SevenZip => {
            update_rewrite(archive, sources, options, Format::SevenZip, progress, cancel, started)
        }
        Format::Kgb => match detection.kgb_flavor {
            Some(KgbFlavor::Krat) => {
                update_rewrite(archive, sources, options, Format::Kgb, progress, cancel, started)
            }
            _ => Err(KratError::UnsupportedFeature(
                "legacy KGB archives (KGB_arch / KGB2) cannot be updated: they are read-only foreign formats; extract and re-pack with Krat instead".into(),
            )),
        },
        Format::Zpaq => {
            update_rewrite(archive, sources, options, Format::Zpaq, progress, cancel, started)
        }
        Format::Rar => Err(KratError::UnsupportedFeature(
            "RAR archives cannot be updated: creating or modifying .rar is intentionally unsupported (proprietary algorithm)".into(),
        )),
        Format::Lha
        | Format::Arj
        | Format::Zoo
        | Format::Arc
        | Format::Pak
        | Format::Cab => Err(KratError::UnsupportedFeature(format!(
            "{} archives cannot be updated: legacy formats are read-only in Krat; extract and re-pack with a supported format instead", detection.format
        ))),
    }
}

fn update_zip_fast_path(
    archive: &Path,
    sources: &[PathBuf],
    options: &UpdateOptions,
    progress: &ProgressSink,
    cancel: &CancelToken,
    started: Instant,
) -> Result<CreateReport> {
    cancel.check()?;
    let collection = collect_sources(sources, archive)?;
    check_destination(archive)?;
    let password = options.effective_password().map(str::to_string);
    let level = options.effective_level().min(9) as i64;

    let src_file = File::open(archive)?;
    let mut src_archive = ZipArchive::new(src_file).map_err(map_zip_err)?;
    let src_comment = src_archive.comment().to_vec();

    // Pre-scan: refuse to mix encryption if the archive is encrypted and no password given.
    let mut encrypted = false;
    for index in 0..src_archive.len() {
        cancel.check()?;
        let entry = src_archive.by_index(index).map_err(map_zip_err)?;
        if entry.encrypted() {
            encrypted = true;
            break;
        }
    }
    if encrypted && password.is_none() {
        return Err(KratError::PasswordRequired);
    }

    // New source archive paths (normalized, dirs without trailing slash).
    let mut new_paths = std::collections::HashSet::new();
    for source in &collection.entries {
        let norm = source.archive_path.trim_end_matches('/');
        if !new_paths.insert(norm.to_string()) {
            return Err(KratError::Other(format!(
                "duplicate archive path '{}' in sources",
                norm
            )));
        }
    }

    let temp_path = temp_archive_path(archive)?;
    let temp_file = File::create(&temp_path)?;
    let mut zip = ZipWriter::new(temp_file).set_auto_large_file();
    if !src_comment.is_empty() {
        let comment = String::from_utf8_lossy(&src_comment).into_owned();
        zip.set_comment(comment).map_err(map_zip_err)?;
    }

    let reporter = ProgressReporter::new(
        "update",
        collection.total_bytes,
        collection.file_count,
        progress.clone(),
    );
    reporter.set_stage("Updating ZIP archive");

    let mut buf = vec![0u8; 256 * 1024];
    let mut copied_bytes = 0u64;

    // Copy existing non-colliding entries via raw copy (no recompression).
    for index in 0..src_archive.len() {
        cancel.check()?;
        let (name, norm, is_dir, is_encrypted, size) = {
            let e = src_archive.by_index(index).map_err(map_zip_err)?;
            let name = e
                .name()
                .map(|n| n.into_owned())
                .unwrap_or_else(|_| String::from_utf8_lossy(e.name_raw()).into_owned());
            let norm = name.trim_end_matches('/').to_string();
            let is_dir = e.is_dir();
            let is_encrypted = e.encrypted();
            let size = e.size();
            (name, norm, is_dir, is_encrypted, size)
        };
        if new_paths.contains(&norm) {
            continue; // replaced by a new source below
        }
        if is_dir {
            let e = src_archive.by_index(index).map_err(map_zip_err)?;
            zip.raw_copy_file(e).map_err(map_zip_err)?;
            continue;
        }
        if is_encrypted {
            let pw = password.as_deref().ok_or(KratError::PasswordRequired)?;
            let dec = src_archive
                .by_index_decrypt(index, pw.as_bytes())
                .map_err(map_zip_err)?;
            zip.raw_copy_file(dec).map_err(map_zip_err)?;
        } else {
            let e = src_archive.by_index(index).map_err(map_zip_err)?;
            zip.raw_copy_file(e).map_err(map_zip_err)?;
        }
        copied_bytes = copied_bytes.saturating_add(size);
        reporter.add_bytes(size, Some(&name));
        reporter.add_file();
    }
    drop(src_archive);

    // Append/replace new sources (sequential, same handling as create_zip).
    let bytes_in = collection.total_bytes;
    let mut files = 0u32;
    let mut dirs = 0u32;
    for source in &collection.entries {
        cancel.check()?;
        let mtime = fs::metadata(&source.source_path)
            .ok()
            .and_then(|m| m.modified().ok())
            .map(krat_core::system_time_to_unix)
            .and_then(unix_to_zip_datetime);
        if source.is_dir {
            let mut file_options = zip::write::SimpleFileOptions::default()
                .compression_method(CompressionMethod::Stored)
                .unix_permissions(0o755);
            if let Some(dt) = mtime {
                file_options = file_options.last_modified_time(dt);
            }
            zip.add_directory(source.archive_path.trim_end_matches('/'), file_options)
                .map_err(map_zip_err)?;
            dirs += 1;
            reporter.add_file();
            continue;
        }
        let (method, compression_level) = if level <= 0 {
            (CompressionMethod::Stored, None)
        } else {
            (CompressionMethod::Deflated, Some(level.clamp(1, 9)))
        };
        let mut file_options = zip::write::SimpleFileOptions::default()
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
            cancel.check()?;
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            zip.write_all(&buf[..n]).map_err(KratError::Io)?;
            reporter.add_bytes(n as u64, Some(&source.archive_path));
        }
        files += 1;
        reporter.add_file();
    }

    if cancel.is_cancelled() {
        let _ = fs::remove_file(&temp_path);
        return Err(KratError::Cancelled);
    }
    zip.finish().map_err(map_zip_err)?;
    reporter.finish("Archive updated");

    let bytes_out = fs::metadata(&temp_path)?.len();
    let ratio = if bytes_in > 0 {
        bytes_out as f64 / bytes_in as f64
    } else {
        0.0
    };
    atomic_replace(&temp_path, archive)?;
    Ok(CreateReport {
        format: Format::Zip,
        destination: archive.display().to_string(),
        files,
        dirs,
        bytes_in,
        bytes_out,
        ratio,
        elapsed_ms: started.elapsed().as_millis() as u64,
        warnings: collection.skipped.clone(),
    })
}

fn update_rewrite(
    archive: &Path,
    sources: &[PathBuf],
    options: &UpdateOptions,
    format: Format,
    progress: &ProgressSink,
    cancel: &CancelToken,
    _started: Instant,
) -> Result<CreateReport> {
    cancel.check()?;
    let collection = collect_sources(sources, archive)?;
    check_destination(archive)?;

    let new_roots: Vec<String> = collection
        .entries
        .iter()
        .map(|s| {
            let parts: Vec<&str> = s.archive_path.trim_end_matches('/').split('/').collect();
            parts.first().copied().unwrap_or("").to_string()
        })
        .filter(|s| !s.is_empty())
        .collect();

    // Extract existing archive to a private temp dir.
    let extract_dir = temp_extract_dir(archive)?;
    let _ = fs::remove_dir_all(&extract_dir);
    fs::create_dir_all(&extract_dir)?;

    let extract_options = ExtractOptions {
        dest: extract_dir.clone(),
        selection: None,
        overwrite: true,
        conflict: krat_core::ConflictPolicy::Overwrite,
        limits: SecurityLimits {
            allow_symlinks: options.allow_symlinks,
            ..options.limits.clone()
        },
    };

    let extract_result = (|| -> Result<ExtractOptions> {
        let mut reader = crate::open_archive(
            archive,
            OpenOptions::with_password(options.effective_password().map(str::to_string)),
        )?;
        let _report = reader.extract(&extract_options, progress, cancel)?;
        Ok(extract_options)
    })();
    if let Err(err) = extract_result {
        let _ = fs::remove_dir_all(&extract_dir);
        return Err(err);
    }

    // Remove extracted top-level entries that collide with new source roots.
    let extract_entries: Vec<PathBuf> = fs::read_dir(&extract_dir)
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    for entry in &extract_entries {
        let name = entry
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if new_roots.contains(&name) {
            if entry.is_dir() {
                let _ = fs::remove_dir_all(entry);
            } else {
                let _ = fs::remove_file(entry);
            }
        }
    }

    // Build combined sources: extracted top-level children + new sources.
    let mut combined: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = fs::read_dir(&extract_dir) {
        let mut children: Vec<PathBuf> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        children.sort();
        combined.append(&mut children);
    }
    for source in sources {
        combined.push(source.clone());
    }

    let temp_archive = temp_archive_path(archive)?;

    let preset = options.effective_preset(format);
    let create_options = CreateOptions {
        sources: combined,
        destination: temp_archive.clone(),
        format,
        preset,
        level: options.level,
        password: options.password.clone(),
    };

    let report = match crate::create_archive(&create_options, progress, cancel) {
        Err(err) => {
            let _ = fs::remove_file(&temp_archive);
            let _ = fs::remove_dir_all(&extract_dir);
            return Err(err);
        }
        Ok(r) => r,
    };

    if cancel.is_cancelled() {
        let _ = fs::remove_file(&temp_archive);
        let _ = fs::remove_dir_all(&extract_dir);
        return Err(KratError::Cancelled);
    }

    atomic_replace(&temp_archive, archive)?;
    let _ = fs::remove_dir_all(&extract_dir);
    Ok(report)
}

fn temp_archive_path(archive: &Path) -> Result<PathBuf> {
    let parent = archive
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = archive
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("archive");
    let counter = next_temp_counter();
    Ok(parent.join(format!(
        ".{stem}.krat-update-{}-{counter}",
        std::process::id()
    )))
}

fn temp_extract_dir(archive: &Path) -> Result<PathBuf> {
    let parent = archive
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let counter = next_temp_counter();
    Ok(parent.join(format!(
        ".krat-update-extract-{}-{counter}",
        std::process::id()
    )))
}

fn atomic_replace(temp: &Path, destination: &Path) -> Result<()> {
    // rename atomically replaces the destination on the same filesystem.
    fs::rename(temp, destination).map_err(|e| {
        KratError::Io(std::io::Error::new(
            e.kind(),
            format!(
                "failed to replace {} with updated archive: {e}",
                destination.display()
            ),
        ))
    })?;
    Ok(())
}

fn map_zip_err(err: ZipError) -> KratError {
    match err {
        ZipError::Io(e) => KratError::Io(e),
        ZipError::InvalidPassword => KratError::WrongPassword,
        ZipError::UnsupportedArchive(msg) if msg == ZipError::PASSWORD_REQUIRED => {
            KratError::PasswordRequired
        }
        ZipError::UnsupportedArchive(msg) => KratError::UnsupportedFeature(format!("ZIP: {msg}")),
        ZipError::InvalidArchive(msg) => KratError::InvalidArchive(format!("ZIP: {msg}")),
        other => KratError::InvalidArchive(format!("ZIP: {other}")),
    }
}
