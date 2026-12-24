use std::fs;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use krat_core::{
    collect_sources, CancelToken, CreateOptions, ExtractOptions, Format, Preset, ProgressSink,
};
use krat_formats::{create_archive, extract_archive, zpaq_supported};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct BenchRow {
    pub format: String,
    pub level: u8,
    pub input_bytes: u64,
    pub archive_bytes: u64,
    pub ratio: f64,
    pub compress_ms: u64,
    pub decompress_ms: u64,
    pub compress_mb_s: f64,
    pub decompress_mb_s: f64,
    pub verified: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(clap::Args, Debug)]
pub struct BenchArgs {
    /// Files or folders to benchmark. Omit to use the deterministic built-in corpus.
    #[arg(value_name = "PATH")]
    pub paths: Vec<PathBuf>,
    /// Comma-separated formats: zip, 7z, kgb, zpaq
    #[arg(long, default_value = "zip,7z,kgb")]
    pub formats: String,
    /// Override the compression level (0-9) for all selected formats
    #[arg(long)]
    pub level: Option<u8>,
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "krat-bench-{}-{}-{}-{}",
            tag,
            std::process::id(),
            stamp,
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path)?;
        Ok(Self { path })
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn parse_formats(spec: &str) -> Result<Vec<(Format, u8)>, String> {
    let mut out = Vec::new();
    for raw in spec.split(',') {
        let name = raw.trim().to_ascii_lowercase();
        if name.is_empty() {
            continue;
        }
        let (format, default_level) = match name.as_str() {
            "zip" => (Format::Zip, 6u8),
            "7z" | "sevenz" | "sevenzip" => (Format::SevenZip, 3),
            "kgb" => (Format::Kgb, 1),
            "zpaq" => (Format::Zpaq, 1),
            other => {
                return Err(format!(
                    "unknown format '{other}' (expected zip, 7z, kgb, or zpaq)"
                ))
            }
        };
        if format == Format::Zpaq && !zpaq_supported() {
            return Err(
                "zpaq support is not compiled into this build; rebuild with `--features zpaq`"
                    .into(),
            );
        }
        if out.iter().any(|(f, _)| *f == format) {
            continue;
        }
        out.push((format, default_level));
    }
    if out.is_empty() {
        return Err("no formats selected".into());
    }
    Ok(out)
}

fn build_corpus(root: &Path) -> Result<Vec<PathBuf>, String> {
    let corpus = root.join("corpus");
    fs::create_dir_all(&corpus).map_err(|e| e.to_string())?;

    let mut text = String::with_capacity(64 * 1024);
    let sentences = [
        "Krat Archiver keeps a clean-room PAQ6 lineage codec for archival .kgb files.\n",
        "The quick brown fox jumps over the lazy dog while the archiver verifies CRC-32.\n",
        "Context mixing models order-0 through order-8, sparse contexts, and a match model.\n",
        "Solid streams compress repeated structure but require decoding every preceding byte.\n",
        "Safe extraction rejects path traversal, symlink escapes, and decompression bombs.\n",
    ];
    for i in 0..900 {
        text.push_str(sentences[i % sentences.len()]);
    }
    fs::write(corpus.join("text.txt"), text.as_bytes()).map_err(|e| e.to_string())?;

    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut random = Vec::with_capacity(24 * 1024);
    for _ in 0..24 * 1024 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        random.push((x >> 24) as u8);
    }
    fs::write(corpus.join("random.bin"), &random).map_err(|e| e.to_string())?;

    let mut mixed = String::with_capacity(40 * 1024);
    for i in 0..700u32 {
        mixed.push_str(&format!(
            "{i},{},{},{}\n",
            i % 17,
            (i * i) % 101,
            if i % 5 == 0 {
                "repeat-repeat-repeat"
            } else {
                "value"
            }
        ));
    }
    fs::write(corpus.join("mixed.csv"), mixed.as_bytes()).map_err(|e| e.to_string())?;

    Ok(vec![
        corpus.join("text.txt"),
        corpus.join("random.bin"),
        corpus.join("mixed.csv"),
    ])
}

fn files_equal(left: &Path, right: &Path) -> io::Result<bool> {
    let left_meta = fs::metadata(left)?;
    let right_meta = fs::metadata(right)?;
    if left_meta.len() != right_meta.len() {
        return Ok(false);
    }
    let mut left_reader = BufReader::new(fs::File::open(left)?);
    let mut right_reader = BufReader::new(fs::File::open(right)?);
    let mut left_buf = [0u8; 64 * 1024];
    let mut right_buf = [0u8; 64 * 1024];
    loop {
        let n = left_reader.read(&mut left_buf)?;
        let m = right_reader.read(&mut right_buf[..n.max(1)])?;
        if n != m || left_buf[..n] != right_buf[..m] {
            return Ok(false);
        }
        if n == 0 {
            return Ok(true);
        }
    }
}

fn mb_per_second(bytes: u64, elapsed_ms: u64) -> f64 {
    if elapsed_ms == 0 {
        return 0.0;
    }
    let mb = bytes as f64 / (1024.0 * 1024.0);
    let seconds = elapsed_ms as f64 / 1000.0;
    (mb / seconds * 10.0).round() / 10.0
}

fn run_one(
    format: Format,
    level: u8,
    sources: &[PathBuf],
    root: &Path,
) -> Result<BenchRow, String> {
    let label = format.extension();
    let archive = root.join(format!("bench.{label}"));
    let out_dir = root.join(format!("out-{label}"));
    let sink = ProgressSink::none();
    let cancel = CancelToken::new();
    let input_bytes: u64 = collect_sources(sources, &archive)
        .map_err(|e| e.to_string())?
        .total_bytes;
    let collection = collect_sources(sources, &archive).map_err(|e| e.to_string())?;

    let mut options = CreateOptions::new(sources.to_vec(), archive.clone(), format);
    options.preset = Preset::from_format(format);
    options.level = Some(level.min(9));

    let start = Instant::now();
    let report = create_archive(&options, &sink, &cancel).map_err(|e| e.to_string())?;
    let compress_ms = start.elapsed().as_millis() as u64;
    let archive_bytes = fs::metadata(&archive).map_err(|e| e.to_string())?.len();

    let extract_options = ExtractOptions::new(out_dir.clone());
    let start = Instant::now();
    extract_archive(&archive, None, &extract_options, &sink, &cancel).map_err(|e| e.to_string())?;
    let decompress_ms = start.elapsed().as_millis() as u64;

    let mut verified = !collection.entries.is_empty();
    for entry in &collection.entries {
        if entry.is_dir {
            continue;
        }
        let extracted = out_dir.join(&entry.archive_path);
        let same = files_equal(&entry.source_path, &extracted).map_err(|e| e.to_string())?;
        if !same {
            verified = false;
            break;
        }
    }
    if report.files != collection.file_count {
        verified = false;
    }

    let ratio = if input_bytes > 0 {
        ((archive_bytes as f64 / input_bytes as f64) * 10000.0).round() / 10000.0
    } else {
        0.0
    };

    Ok(BenchRow {
        format: label.to_string(),
        level: level.min(9),
        input_bytes,
        archive_bytes,
        ratio,
        compress_ms,
        decompress_ms,
        compress_mb_s: mb_per_second(input_bytes, compress_ms),
        decompress_mb_s: mb_per_second(input_bytes, decompress_ms),
        verified,
        error: None,
    })
}

pub fn run(args: &BenchArgs, json: bool) -> i32 {
    let formats = match parse_formats(&args.formats) {
        Ok(formats) => formats,
        Err(message) => {
            eprintln!("error: {message}");
            return 2;
        }
    };
    let temp = match TempDir::new("run") {
        Ok(temp) => temp,
        Err(err) => {
            eprintln!("error: could not create benchmark workspace: {err}");
            return 1;
        }
    };
    let sources = if args.paths.is_empty() {
        match build_corpus(&temp.path) {
            Ok(paths) => paths,
            Err(message) => {
                eprintln!("error: {message}");
                return 1;
            }
        }
    } else {
        args.paths.clone()
    };

    let mut rows = Vec::new();
    let mut all_ok = true;
    for (format, default_level) in formats {
        let level = args.level.unwrap_or(default_level);
        let row = match run_one(format, level, &sources, &temp.path) {
            Ok(row) => row,
            Err(message) => {
                all_ok = false;
                BenchRow {
                    format: format.extension().to_string(),
                    level: level.min(9),
                    input_bytes: 0,
                    archive_bytes: 0,
                    ratio: 0.0,
                    compress_ms: 0,
                    decompress_ms: 0,
                    compress_mb_s: 0.0,
                    decompress_mb_s: 0.0,
                    verified: false,
                    error: Some(message),
                }
            }
        };
        if !row.verified {
            all_ok = false;
        }
        rows.push(row);
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&rows).unwrap());
    } else {
        println!(
            "{:<6} {:>5} {:>10} {:>10} {:>8} {:>10} {:>10} {:>9}",
            "Format", "Level", "Input", "Archive", "Ratio", "Compress", "Decompress", "Verified"
        );
        for row in &rows {
            println!(
                "{:<6} {:>5} {:>10} {:>10} {:>7.1}% {:>8}ms {:>8}ms {:>9}",
                row.format,
                row.level,
                krat_core::human_bytes(row.input_bytes),
                krat_core::human_bytes(row.archive_bytes),
                row.ratio * 100.0,
                row.compress_ms,
                row.decompress_ms,
                if row.verified { "ok" } else { "FAILED" }
            );
            if let Some(error) = &row.error {
                println!("       error: {error}");
            }
        }
    }
    if all_ok {
        0
    } else {
        1
    }
}
