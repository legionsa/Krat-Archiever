use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions as FsOpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use krat_core::{
    ArchiveInfo, ArchiveReader, CancelToken, ExtractOptions, ExtractReport, KratError, OpenOptions,
    ProgressSink, Result, TestReport,
};

const BUF: usize = 64 * 1024;
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Default)]
pub struct SplitOptions {
    pub parts: Option<u32>,
    pub part_size: Option<u64>,
    pub output_base: Option<PathBuf>,
    pub remove_source: bool,
}

fn numeric_extension(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?;
    if ext.len() >= 3 && ext.chars().all(|c| c.is_ascii_digit()) {
        Some(ext.to_string())
    } else {
        None
    }
}

/// True when the file name looks like a numbered split part (`foo.zip.001`, `.002`, ...).
pub fn looks_like_split_part(path: &Path) -> bool {
    numeric_extension(path).is_some()
}

/// Return the contiguous `.001`, `.002`, ... part list for a split archive entry.
/// Passing any numeric part resolves to the sibling `.001` first part when it exists.
pub fn split_parts_for(path: &Path) -> Option<Vec<PathBuf>> {
    let ext = numeric_extension(path)?;
    let first = if ext == "001" {
        path.to_path_buf()
    } else {
        let mut candidate = path.to_path_buf();
        candidate.set_extension("001");
        if !candidate.is_file() {
            return None;
        }
        candidate
    };
    let mut parts = Vec::new();
    for index in 1u32.. {
        let mut candidate = first.clone();
        candidate.set_extension(format!("{index:03}"));
        if candidate.is_file() {
            parts.push(candidate);
        } else {
            break;
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts)
    }
}

pub fn is_split(path: &Path) -> bool {
    split_parts_for(path).is_some()
}

fn part_path(base: &Path, index: u32) -> PathBuf {
    let mut path = base.to_path_buf();
    let mut os = path.as_os_str().to_os_string();
    os.push(format!(".{index:03}"));
    path.set_file_name(os);
    path
}

pub fn split_archive(source: &Path, options: &SplitOptions) -> Result<Vec<PathBuf>> {
    if !source.is_file() {
        return Err(KratError::Io(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is not a readable file", source.display()),
        )));
    }
    if numeric_extension(source).as_deref() == Some("001") {
        return Err(KratError::Other(
            "the source is already a split part (.001); pass the original file".into(),
        ));
    }
    if options.parts.is_some() && options.part_size.is_some() {
        return Err(KratError::Other(
            "specify either --parts or --size, not both".into(),
        ));
    }
    let base = options
        .output_base
        .clone()
        .unwrap_or_else(|| source.to_path_buf());
    if options.output_base.as_deref() == Some(source) {
        return Err(KratError::Other(
            "output base must differ from the source path".into(),
        ));
    }
    if base.is_dir() {
        return Err(KratError::Other(format!(
            "output base {} is a directory; pass a file name prefix",
            base.display()
        )));
    }
    if let Some(parent) = base.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let total = fs::metadata(source)?.len();
    let (requested_parts, part_size) = match (options.parts, options.part_size) {
        (Some(parts), None) => {
            if parts < 2 {
                return Err(KratError::Other("--parts must be at least 2".into()));
            }
            let size = total.div_ceil(parts as u64).max(1);
            (parts, size)
        }
        (None, Some(size)) => {
            if size == 0 {
                return Err(KratError::Other("part size must be at least 1 byte".into()));
            }
            (u32::MAX, size)
        }
        (None, None) => {
            let size = total.div_ceil(2).max(1);
            (2, size)
        }
        (Some(_), Some(_)) => {
            return Err(KratError::Other(
                "specify either --parts or --size, not both".into(),
            ));
        }
    };

    let mut planned = Vec::new();
    for index in 1..=requested_parts {
        let path = part_path(&base, index);
        if fs::symlink_metadata(&path).is_ok() {
            return Err(KratError::Other(format!(
                "split part {} already exists",
                path.display()
            )));
        }
        planned.push(path);
        if planned.len() as u64 * part_size >= total {
            break;
        }
    }
    if planned.is_empty() {
        planned.push(part_path(&base, 1));
    }

    let mut reader = BufReader::with_capacity(BUF, File::open(source)?);
    let mut created: Vec<PathBuf> = Vec::new();
    let mut remaining_total = total;
    let result: Result<()> = (|| {
        for path in &planned {
            let parent = path.parent().unwrap_or_else(|| Path::new("."));
            let temp = parent.join(format!(
                ".{}.krat-split-{}-{}",
                path.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "part".into()),
                std::process::id(),
                TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let mut writer = BufWriter::with_capacity(BUF, File::create(&temp)?);
            let mut written = 0u64;
            while written < part_size && remaining_total > 0 {
                let take = ((part_size - written).min(remaining_total) as usize).min(BUF);
                let mut buf = [0u8; BUF];
                let n = reader.read(&mut buf[..take])?;
                if n == 0 {
                    break;
                }
                writer.write_all(&buf[..n])?;
                written += n as u64;
                remaining_total -= n as u64;
            }
            writer.flush()?;
            drop(writer);
            if let Err(err) = fs::rename(&temp, path) {
                let _ = fs::remove_file(&temp);
                return Err(err.into());
            }
            created.push(path.clone());
            if remaining_total == 0 {
                break;
            }
        }
        if remaining_total != 0 {
            return Err(KratError::Other(
                "source changed while splitting; output is incomplete".into(),
            ));
        }
        Ok(())
    })();
    if let Err(err) = result {
        for path in &created {
            let _ = fs::remove_file(path);
        }
        return Err(err);
    }
    if options.remove_source {
        fs::remove_file(source)?;
    }
    Ok(created)
}

fn split_base_extension(path: &Path) -> Option<std::ffi::OsString> {
    let mut base = path.to_path_buf();
    if numeric_extension(&base).is_some() {
        base.set_extension("");
    }
    base.extension().map(OsStr::to_os_string)
}

fn unique_join_temp_path(extension: Option<&OsStr>) -> Result<PathBuf> {
    let dir = std::env::temp_dir();
    fs::create_dir_all(&dir)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0..1000u64 {
        let mut os = dir
            .join(format!(
                "krat-split-{}-{}-{}-{}",
                std::process::id(),
                stamp,
                TEMP_COUNTER.fetch_add(1, Ordering::Relaxed),
                attempt
            ))
            .into_os_string();
        if let Some(ext) = extension {
            os.push(".");
            os.push(ext);
        }
        let path = PathBuf::from(os);
        let mut options = FsOpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(file) => {
                drop(file);
                return Ok(path);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(KratError::Io(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not create a temporary file for the joined archive",
    )))
}

fn join_split_parts_with_extension(
    parts: &[PathBuf],
    extension: Option<&OsStr>,
) -> Result<(PathBuf, u64)> {
    if parts.is_empty() {
        return Err(KratError::Other("no split parts supplied".into()));
    }
    let temp = unique_join_temp_path(extension)?;
    let result: Result<u64> = (|| {
        let mut writer = BufWriter::with_capacity(BUF, File::create(&temp)?);
        let mut total = 0u64;
        for part in parts {
            let mut reader = BufReader::with_capacity(BUF, File::open(part)?);
            let copied = io::copy(&mut reader, &mut writer)?;
            total += copied;
        }
        writer.flush()?;
        Ok(total)
    })();
    match result {
        Ok(total) => Ok((temp, total)),
        Err(err) => {
            let _ = fs::remove_file(&temp);
            Err(err)
        }
    }
}

pub fn join_split_parts(parts: &[PathBuf]) -> Result<(PathBuf, u64)> {
    join_split_parts_with_extension(parts, None)
}

pub fn join_split(path: &Path) -> Result<(PathBuf, u64)> {
    let parts = split_parts_for(path).ok_or_else(|| {
        KratError::Other(format!(
            "{} is not a split archive entry (.001)",
            path.display()
        ))
    })?;
    let extension = split_base_extension(path);
    join_split_parts_with_extension(&parts, extension.as_deref())
}

pub struct SplitArchiveReader {
    inner: Box<dyn ArchiveReader>,
    info: ArchiveInfo,
    temp: PathBuf,
}

impl Drop for SplitArchiveReader {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.temp);
    }
}

impl ArchiveReader for SplitArchiveReader {
    fn info(&self) -> &ArchiveInfo {
        &self.info
    }

    fn extract(
        &mut self,
        options: &ExtractOptions,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ExtractReport> {
        self.inner.extract(options, progress, cancel)
    }

    fn test(&mut self, progress: &ProgressSink, cancel: &CancelToken) -> Result<TestReport> {
        self.inner.test(progress, cancel)
    }
}

pub fn open_split_archive<F>(
    path: &Path,
    options: OpenOptions,
    opener: F,
) -> Result<Box<dyn ArchiveReader>>
where
    F: FnOnce(&Path, OpenOptions) -> Result<Box<dyn ArchiveReader>>,
{
    let parts = split_parts_for(path).ok_or_else(|| {
        KratError::Other(format!(
            "{} is not a split archive entry; open the .001 file",
            path.display()
        ))
    })?;
    let extension = split_base_extension(path);
    let (temp, joined_size) = join_split_parts_with_extension(&parts, extension.as_deref())?;
    let inner = match opener(&temp, options) {
        Ok(reader) => reader,
        Err(err) => {
            let _ = fs::remove_file(&temp);
            return Err(err);
        }
    };
    let mut info = inner.info().clone();
    info.path = path.to_string_lossy().to_string();
    info.archive_size = joined_size;
    if !info.format_label.contains("split") {
        info.format_label = format!("{} · split", info.format_label);
    }
    Ok(Box::new(SplitArchiveReader { inner, info, temp }))
}
