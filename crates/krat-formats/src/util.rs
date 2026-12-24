use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;

use krat_core::{create_symlink, prepare_output_path, KratError, Result};

pub(crate) fn make_selection(selection: &Option<Vec<String>>) -> Option<HashSet<&str>> {
    selection
        .as_ref()
        .map(|names| names.iter().map(String::as_str).collect())
}

pub(crate) fn is_wanted(selection: &Option<HashSet<&str>>, name: &str) -> bool {
    match selection {
        Some(set) => set.contains(name),
        None => true,
    }
}

pub(crate) fn ensure_directory(dest: &Path, archive_path: &str) -> Result<bool> {
    let target = prepare_output_path(dest, archive_path)?;
    match fs::symlink_metadata(&target) {
        Ok(meta) if meta.file_type().is_symlink() => Err(KratError::UnsafePath(format!(
            "refusing to use existing symlink as directory: {}",
            target.display()
        ))),
        Ok(meta) if meta.is_dir() => Ok(false),
        Ok(_) => Err(KratError::Io(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} exists and is not a directory", target.display()),
        ))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(&target)?;
            Ok(true)
        }
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn place_symlink(
    dest: &Path,
    archive_path: &str,
    target: &str,
    overwrite: bool,
) -> Result<()> {
    let target_path = prepare_output_path(dest, archive_path)?;
    if let Ok(meta) = fs::symlink_metadata(&target_path) {
        if meta.is_dir() {
            return Err(KratError::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} is a directory", target_path.display()),
            )));
        }
        if !overwrite {
            return Err(KratError::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} already exists", target_path.display()),
            )));
        }
        let _ = fs::remove_file(&target_path);
    }
    create_symlink(target, &target_path)
}

pub(crate) fn check_destination(destination: &Path) -> Result<()> {
    if let Some(parent) = destination.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            fs::create_dir_all(parent)?;
        }
    }
    if let Ok(meta) = fs::symlink_metadata(destination) {
        if meta.file_type().is_symlink() {
            return Err(KratError::UnsafePath(format!(
                "refusing to write through symlink {}",
                destination.display()
            )));
        }
        if meta.is_dir() {
            return Err(KratError::Other(format!(
                "destination {} is a directory",
                destination.display()
            )));
        }
    }
    Ok(())
}

pub(crate) fn normalize_entry_name(name: &str) -> String {
    name.replace('\\', "/").trim_end_matches('/').to_string()
}

pub(crate) fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + if month > 2 { -3 } else { 9 }) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub(crate) fn civil_to_unix(
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || !(1970..=3000).contains(&year) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second)
}
