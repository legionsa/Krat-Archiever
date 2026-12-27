use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use krat_core::{
    CancelToken, ConflictPolicy, CreateOptions, CreateReport, ExtractOptions, Format, KgbFlavor,
    KratError, OpenOptions, ProgressSink, Result, SecurityLimits,
};

use crate::update::UpdateOptions;
use crate::util::{check_destination, next_temp_counter};
use crate::SplitOptions;

pub type EditOptions = UpdateOptions;

#[derive(Debug, Clone)]
pub struct ConvertOptions {
    pub source_password: Option<String>,
    pub dest_password: Option<String>,
    pub format: Option<Format>,
    pub preset: Option<krat_core::Preset>,
    pub level: Option<u8>,
    pub allow_symlinks: bool,
    pub limits: SecurityLimits,
}

fn temp_extract_dir(archive: &Path) -> Result<PathBuf> {
    let parent = archive
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let counter = next_temp_counter();
    Ok(parent.join(format!(
        ".krat-edit-extract-{}-{counter}",
        std::process::id()
    )))
}

fn temp_archive_path(dest: &Path) -> Result<PathBuf> {
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("archive");
    let counter = next_temp_counter();
    Ok(parent.join(format!(
        ".{stem}.krat-edit-{}-{counter}",
        std::process::id()
    )))
}

fn normalize(p: &str) -> String {
    p.replace('\\', "/").trim_end_matches('/').to_string()
}

fn reject_readonly_format(fmt: Format, kgb_flavor: Option<KgbFlavor>) -> Result<()> {
    match fmt {
        Format::Rar => Err(KratError::UnsupportedFeature(
            "RAR archives cannot be modified".into(),
        )),
        Format::Kgb => {
            if kgb_flavor != Some(KgbFlavor::Krat) {
                Err(KratError::UnsupportedFeature(
                    "legacy KGB archives are read-only".into(),
                ))
            } else {
                Ok(())
            }
        }
        _ => Ok(()),
    }
}

fn sniff_format(path: &Path) -> Result<(Format, Option<KgbFlavor>)> {
    let d = krat_core::sniff(path)?;
    Ok((d.format, d.kgb_flavor))
}

fn extract_all(
    archive: &Path,
    password: Option<String>,
    extract_dir: &Path,
    progress: &ProgressSink,
    cancel: &CancelToken,
    allow_symlinks: bool,
    limits: SecurityLimits,
) -> Result<()> {
    let _ = fs::remove_dir_all(extract_dir);
    fs::create_dir_all(extract_dir)?;
    let mut reader = crate::open_archive(archive, OpenOptions::with_password(password))?;
    let opts = ExtractOptions {
        dest: extract_dir.to_path_buf(),
        selection: None,
        overwrite: true,
        conflict: ConflictPolicy::Overwrite,
        limits: SecurityLimits {
            allow_symlinks,
            ..limits
        },
    };
    if let Err(err) = reader.extract(&opts, progress, cancel) {
        let _ = fs::remove_dir_all(extract_dir);
        return Err(err);
    }
    Ok(())
}

fn rewrite_from_dir(
    extract_dir: &Path,
    dest: &Path,
    format: Format,
    options: &EditOptions,
    progress: &ProgressSink,
    cancel: &CancelToken,
    started: Instant,
) -> Result<CreateReport> {
    let mut combined: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = fs::read_dir(extract_dir) {
        let mut children: Vec<PathBuf> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        children.sort();
        combined.append(&mut children);
    }
    let temp_archive = temp_archive_path(dest)?;
    let create_options = CreateOptions {
        sources: combined,
        destination: temp_archive.clone(),
        format,
        preset: options.effective_preset(format),
        level: options.level,
        password: options.password.clone(),
    };
    let report = match crate::create_archive(&create_options, progress, cancel) {
        Err(e) => {
            let _ = fs::remove_file(&temp_archive);
            return Err(e);
        }
        Ok(r) => r,
    };
    if cancel.is_cancelled() {
        let _ = fs::remove_file(&temp_archive);
        return Err(KratError::Cancelled);
    }
    fs::rename(&temp_archive, dest).map_err(KratError::Io)?;
    let _ = fs::remove_dir_all(extract_dir);
    // rebuild report destination
    let mut r = report;
    r.destination = dest.display().to_string();
    r.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(r)
}

pub fn delete_entries(
    archive: &Path,
    names: &[String],
    options: &EditOptions,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<CreateReport> {
    cancel.check()?;
    if names.is_empty() {
        return Err(KratError::Other("no entries selected".into()));
    }
    let (fmt, flavor) = sniff_format(archive)?;
    reject_readonly_format(fmt, flavor)?;
    let started = Instant::now();
    let extract_dir = temp_extract_dir(archive)?;
    let pass = options.effective_password().map(str::to_string);
    extract_all(
        archive,
        pass.clone(),
        &extract_dir,
        progress,
        cancel,
        options.allow_symlinks,
        options.limits.clone(),
    )?;

    // validate existence
    let names_norm: Vec<String> = names
        .iter()
        .map(|n| {
            krat_core::sanitize_entry_path(n)
                .map(|_| normalize(n))
                .map_err(|e| KratError::UnsafePath(e.to_string()))
        })
        .collect::<Result<Vec<_>>>()?;
    for n in &names_norm {
        // check any file/dir under extract_dir
        let mut found = false;
        // walk
        for entry in walkdir(&extract_dir) {
            let rel = entry
                .strip_prefix(&extract_dir)
                .unwrap_or(&entry)
                .to_string_lossy()
                .replace('\\', "/");
            if rel == *n || rel.starts_with(&format!("{}/", n)) {
                found = true;
                break;
            }
        }
        if !found {
            let _ = fs::remove_dir_all(&extract_dir);
            return Err(KratError::Other(format!("entry not found: {n}")));
        }
    }

    // delete
    for n in &names_norm {
        let target = extract_dir.join(n);
        if target.exists() || target.symlink_metadata().is_ok() {
            if target.is_dir() && !target.is_symlink() {
                let _ = fs::remove_dir_all(&target);
            } else {
                let _ = fs::remove_file(&target);
            }
        }
        // also remove descendants already handled by dir removal; files at root done
    }

    // write to temp then atomic replace original
    check_destination(archive)?;
    let report = rewrite_from_dir(
        &extract_dir,
        archive,
        fmt,
        options,
        progress,
        cancel,
        started,
    )?;
    Ok(report)
}

fn walkdir(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        out.push(d.clone());
        if let Ok(rd) = fs::read_dir(&d) {
            for e in rd.flatten() {
                stack.push(e.path());
            }
        }
    }
    out
}

pub fn rename_entry(
    archive: &Path,
    from: &str,
    to: &str,
    options: &EditOptions,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<CreateReport> {
    cancel.check()?;
    let from_n = normalize(from);
    let to_n =
        krat_core::sanitize_entry_path(to).map_err(|e| KratError::UnsafePath(e.to_string()))?;
    let (fmt, flavor) = sniff_format(archive)?;
    reject_readonly_format(fmt, flavor)?;
    let started = Instant::now();
    let extract_dir = temp_extract_dir(archive)?;
    let pass = options.effective_password().map(str::to_string);
    extract_all(
        archive,
        pass,
        &extract_dir,
        progress,
        cancel,
        options.allow_symlinks,
        options.limits.clone(),
    )?;

    let src_path = extract_dir.join(&from_n);
    if !src_path.exists() && src_path.symlink_metadata().is_err() {
        let _ = fs::remove_dir_all(&extract_dir);
        return Err(KratError::Other(format!("entry not found: {from_n}")));
    }
    let dst_path = extract_dir.join(&to_n);
    if dst_path.exists() || dst_path.symlink_metadata().is_ok() {
        let _ = fs::remove_dir_all(&extract_dir);
        return Err(KratError::Other(format!(
            "destination already exists: {}",
            to_n.display()
        )));
    }
    if let Some(parent) = dst_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::rename(&src_path, &dst_path).map_err(KratError::Io)?;
    check_destination(archive)?;
    let report = rewrite_from_dir(
        &extract_dir,
        archive,
        fmt,
        options,
        progress,
        cancel,
        started,
    )?;
    Ok(report)
}

pub fn convert_archive(
    source: &Path,
    destination: &Path,
    options: &ConvertOptions,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<CreateReport> {
    cancel.check()?;
    let dest_fmt = match options.format {
        Some(f) => f,
        None => {
            // infer from extension
            let ext = destination
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_lowercase();
            match ext.as_str() {
                "zip" => Format::Zip,
                "7z" => Format::SevenZip,
                "kgb" => Format::Kgb,
                "zpaq" => Format::Zpaq,
                _ => return Err(KratError::Other("cannot infer destination format".into())),
            }
        }
    };
    if dest_fmt == Format::Rar {
        return Err(KratError::UnsupportedFeature(
            "RAR creation unsupported".into(),
        ));
    }
    if dest_fmt == Format::Kgb {
        // ok krat
    }
    let started = Instant::now();
    let extract_dir = temp_extract_dir(source)?;
    let edit_opts = EditOptions {
        level: options.level,
        preset: options.preset,
        password: options.dest_password.clone(),
        allow_symlinks: options.allow_symlinks,
        limits: options.limits.clone(),
    };
    // reject legacy source? just extract
    extract_all(
        source,
        options.source_password.clone(),
        &extract_dir,
        progress,
        cancel,
        options.allow_symlinks,
        options.limits.clone(),
    )?;
    check_destination(destination)?;
    let temp_dest = temp_archive_path(destination)?;
    // create archive at temp_dest
    let mut combined: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = fs::read_dir(&extract_dir) {
        let mut children: Vec<PathBuf> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        children.sort();
        combined.append(&mut children);
    }
    let create_options = CreateOptions {
        sources: combined,
        destination: temp_dest.clone(),
        format: dest_fmt,
        preset: edit_opts.effective_preset(dest_fmt),
        level: edit_opts.level,
        password: edit_opts.password.clone(),
    };
    let report = match crate::create_archive(&create_options, progress, cancel) {
        Err(e) => {
            let _ = fs::remove_file(&temp_dest);
            let _ = fs::remove_dir_all(&extract_dir);
            return Err(e);
        }
        Ok(r) => r,
    };
    if cancel.is_cancelled() {
        let _ = fs::remove_file(&temp_dest);
        let _ = fs::remove_dir_all(&extract_dir);
        return Err(KratError::Cancelled);
    }
    fs::rename(&temp_dest, destination).map_err(KratError::Io)?;
    let _ = fs::remove_dir_all(&extract_dir);
    let mut r = report;
    r.destination = destination.display().to_string();
    r.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(r)
}

pub fn create_archive_volumes(
    options: &CreateOptions,
    volume_size: u64,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<Vec<PathBuf>> {
    if volume_size < 1 {
        return Err(KratError::Other("volume_size must be >= 1".into()));
    }
    cancel.check()?;
    // create archive to a temp path first (destination's parent)
    let dest = options.destination.clone();
    let temp_archive = temp_archive_path(&dest)?;
    let mut opts = options.clone();
    opts.destination = temp_archive.clone();
    if let Err(err) = crate::create_archive(&opts, progress, cancel) {
        let _ = fs::remove_file(&temp_archive);
        return Err(err);
    }
    let split_opts = SplitOptions {
        parts: None,
        part_size: Some(volume_size),
        output_base: Some(dest.clone()),
        remove_source: true,
    };
    let parts = match crate::split::split_archive(&temp_archive, &split_opts) {
        Ok(parts) => parts,
        Err(err) => {
            let _ = fs::remove_file(&temp_archive);
            return Err(err);
        }
    };
    let _ = fs::remove_file(&temp_archive);
    Ok(parts)
}
