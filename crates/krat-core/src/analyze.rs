use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::error::{KratError, Result};
use crate::model::{human_bytes, CancelToken, Format, Preset, ProgressReporter, ProgressSink};

pub const PAQ6_MEMORY_MB: [f64; 10] = [
    1.5, 3.0, 6.0, 18.0, 64.0, 154.0, 202.0, 404.0, 808.0, 1616.0,
];

pub const LZMA2_DICT_MB: [f64; 10] = [0.25, 0.5, 1.0, 2.0, 3.0, 4.0, 8.0, 16.0, 24.0, 48.0];

const MB: f64 = 1024.0 * 1024.0;

pub fn lzma2_dict_bytes(level: u8) -> u32 {
    let mb = LZMA2_DICT_MB[level.min(9) as usize];
    ((mb * MB) as u32).max(4096)
}

pub fn ram_for(format: Format, level: u8) -> (f64, f64) {
    let level = level.min(9);
    match format {
        Format::Zip => (24.0, 8.0),
        Format::SevenZip => {
            let dict_mb = LZMA2_DICT_MB[level as usize];
            (dict_mb * 11.5 + 16.0, dict_mb + 12.0)
        }
        Format::Kgb => {
            let mem = PAQ6_MEMORY_MB[level as usize];
            (mem, mem)
        }
        Format::Zpaq => (160.0, 144.0),
        Format::Rar => (16.0, 96.0),
        Format::Lha | Format::Arj | Format::Zoo | Format::Arc | Format::Pak | Format::Cab => {
            (8.0, 8.0)
        }
    }
}

fn preset_speed(format: Format) -> &'static str {
    match format {
        Format::Zip => "Fast",
        Format::SevenZip => "Minutes per GB",
        Format::Zpaq => "Slow (context mixing)",
        Format::Kgb => "Very slow (PAQ6 lineage)",
        Format::Rar
        | Format::Lha
        | Format::Arj
        | Format::Zoo
        | Format::Arc
        | Format::Pak
        | Format::Cab => "Read only",
    }
}

fn default_sample_budget() -> u64 {
    64 * 1024 * 1024
}

fn default_per_file_cap() -> u64 {
    8 * 1024 * 1024
}

#[derive(Debug, Clone)]
pub struct AnalyzeOptions {
    pub sample_bytes: u64,
    pub per_file_sample_bytes: u64,
    pub progress: ProgressSink,
    pub cancel: CancelToken,
}

impl Default for AnalyzeOptions {
    fn default() -> Self {
        Self {
            sample_bytes: default_sample_budget(),
            per_file_sample_bytes: default_per_file_cap(),
            progress: ProgressSink::none(),
            cancel: CancelToken::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CompressibilityTier {
    High,
    Moderate,
    Low,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PresetEstimate {
    pub preset: Preset,
    pub format: Format,
    pub label: String,
    pub tagline: String,
    pub estimated_ratio: f64,
    pub estimated_bytes: u64,
    pub compress_ram_mb: f64,
    pub extract_ram_mb: f64,
    pub speed: String,
    pub recommended: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalysisReport {
    pub root: String,
    pub files: u64,
    pub dirs: u64,
    pub total_bytes: u64,
    pub sampled_bytes: u64,
    pub order0_entropy: f64,
    pub order1_entropy: f64,
    pub dedup_ratio: f64,
    pub unique_bytes_estimate: u64,
    pub compressibility: CompressibilityTier,
    pub compressibility_label: String,
    pub compressibility_detail: String,
    pub already_compressed: bool,
    pub estimates: Vec<PresetEstimate>,
    pub recommended: Preset,
    pub recommendation: String,
    pub warnings: Vec<String>,
    pub elapsed_ms: u64,
}

struct DedupSampler {
    gear: [u64; 256],
    hash: u64,
    chunk_hash: u64,
    chunk_len: usize,
    seen: HashSet<u64>,
    unique_bytes: u64,
    duplicate_bytes: u64,
    total_bytes: u64,
    cap_hit: bool,
}

const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;
const MIN_CHUNK: usize = 2048;
const CHUNK_MASK: u64 = 0x1fff;
const DEDUP_SET_CAP: usize = 200_000;

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e3779b97f4a7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

impl DedupSampler {
    fn new() -> Self {
        let mut gear = [0u64; 256];
        for (i, slot) in gear.iter_mut().enumerate() {
            *slot = splitmix64(i as u64 ^ 0x6b7261745f646570);
        }
        Self {
            gear,
            hash: 0,
            chunk_hash: FNV_OFFSET,
            chunk_len: 0,
            seen: HashSet::new(),
            unique_bytes: 0,
            duplicate_bytes: 0,
            total_bytes: 0,
            cap_hit: false,
        }
    }

    fn push(&mut self, byte: u8) {
        self.hash = self
            .hash
            .rotate_left(1)
            .wrapping_add(self.gear[byte as usize]);
        self.chunk_hash = (self.chunk_hash ^ byte as u64).wrapping_mul(FNV_PRIME);
        self.chunk_len += 1;
        self.total_bytes += 1;
        if self.chunk_len >= MIN_CHUNK && (self.hash & CHUNK_MASK) == 0 {
            self.flush_chunk();
        }
    }

    fn flush_chunk(&mut self) {
        if self.chunk_len == 0 {
            return;
        }
        if !self.cap_hit {
            if self.seen.insert(self.chunk_hash) {
                self.unique_bytes += self.chunk_len as u64;
            } else {
                self.duplicate_bytes += self.chunk_len as u64;
            }
            if self.seen.len() >= DEDUP_SET_CAP {
                self.cap_hit = true;
            }
        } else {
            self.unique_bytes += self.chunk_len as u64;
        }
        self.chunk_len = 0;
        self.chunk_hash = FNV_OFFSET;
    }

    fn finish_file(&mut self) {
        self.flush_chunk();
        self.hash = 0;
    }

    fn duplicate_ratio(&self) -> f64 {
        if self.total_bytes == 0 {
            0.0
        } else {
            self.duplicate_bytes as f64 / self.total_bytes as f64
        }
    }
}

struct Accumulator {
    hist: [u64; 256],
    pairs: Vec<u32>,
    total: u64,
    prev: Option<u8>,
    dedup: DedupSampler,
}

impl Accumulator {
    fn new() -> Self {
        Self {
            hist: [0; 256],
            pairs: vec![0; 65536],
            total: 0,
            prev: None,
            dedup: DedupSampler::new(),
        }
    }

    fn start_file(&mut self) {
        self.prev = None;
    }

    fn end_file(&mut self) {
        self.dedup.finish_file();
        self.prev = None;
    }

    fn feed(&mut self, data: &[u8]) {
        let mut prev = self.prev;
        for &byte in data {
            self.hist[byte as usize] += 1;
            if let Some(p) = prev {
                self.pairs[((p as usize) << 8) | byte as usize] += 1;
            }
            prev = Some(byte);
            self.dedup.push(byte);
        }
        self.prev = prev;
        self.total += data.len() as u64;
    }

    fn entropies(&self) -> (f64, f64) {
        if self.total == 0 {
            return (0.0, 0.0);
        }
        let total = self.total as f64;
        let mut h0 = 0.0;
        for &count in &self.hist {
            if count > 0 {
                let p = count as f64 / total;
                h0 -= p * p.log2();
            }
        }
        let mut h1 = 0.0;
        for a in 0..256usize {
            let row = &self.pairs[a * 256..a * 256 + 256];
            let row_sum: u64 = row.iter().map(|&c| c as u64).sum();
            if row_sum == 0 {
                continue;
            }
            for &count in row {
                if count > 0 {
                    let p_joint = count as f64 / total;
                    let p_cond = count as f64 / row_sum as f64;
                    h1 -= p_joint * p_cond.log2();
                }
            }
        }
        (h0.max(0.0), h1.max(0.0).min(h0.max(0.0)))
    }
}

fn clamp_probability(value: f64) -> f64 {
    value.clamp(0.0, 1.0)
}

fn estimate_ratio_from_bits(bits: f64, h0: f64, randomness: f64) -> f64 {
    let model_bits = bits.clamp(0.02, h0.max(0.05) + 0.02);
    let incompressible_bits = h0 * 1.012 + 0.015;
    let blended = model_bits * (1.0 - randomness) + incompressible_bits * randomness;
    clamp_probability(blended / 8.0).min(1.02)
}

fn build_estimates(
    total_bytes: u64,
    files: u64,
    dirs: u64,
    h0: f64,
    h1: f64,
    dedup_ratio: f64,
    recommended: Preset,
) -> Vec<PresetEstimate> {
    let randomness = ((h0 - 7.0) / 1.0).clamp(0.0, 1.0);
    let dedup = dedup_ratio.clamp(0.0, 0.98);
    let zip_bits = 0.50 * h0 + 0.28 * h1 + 0.20;
    let lzma_bits = 0.30 * h0 + 0.36 * h1 - 0.35;
    let kgb_bits = 0.20 * h0 + 0.38 * h1 - 0.32;
    let zpaq_bits = 0.18 * h0 + 0.37 * h1 - 0.35;

    let zip_ratio = estimate_ratio_from_bits(zip_bits, h0, randomness);
    let lzma_ratio = estimate_ratio_from_bits(lzma_bits, h0, randomness);
    let kgb_ratio = estimate_ratio_from_bits(kgb_bits, h0, randomness);
    let zpaq_ratio = estimate_ratio_from_bits(zpaq_bits, h0, randomness);

    let dedup_adjust = |ratio: f64| ratio * (1.0 - dedup) + 0.025 * dedup;
    let overhead = 160.0 + files as f64 * 48.0 + dirs as f64 * 24.0;

    let mut estimates = Vec::new();
    for preset in Preset::ALL {
        let (raw_ratio, format, level) = match preset {
            Preset::Compatible => (zip_ratio, Format::Zip, preset.default_level()),
            Preset::Balanced => (
                dedup_adjust(lzma_ratio),
                Format::SevenZip,
                preset.default_level(),
            ),
            Preset::Extreme => (
                dedup_adjust(zpaq_ratio),
                Format::Zpaq,
                preset.default_level(),
            ),
            Preset::LegacyKgb => (dedup_adjust(kgb_ratio), Format::Kgb, preset.default_level()),
        };
        let scaled = if total_bytes == 0 {
            0.0
        } else {
            total_bytes as f64 * raw_ratio
        };
        let estimated_bytes = (scaled + overhead).round().max(0.0) as u64;
        let ratio = if total_bytes == 0 {
            clamp_probability(raw_ratio)
        } else {
            clamp_probability(estimated_bytes as f64 / total_bytes as f64)
        };
        let (compress_ram_mb, extract_ram_mb) = ram_for(format, level);
        estimates.push(PresetEstimate {
            preset,
            format,
            label: preset.label().to_string(),
            tagline: preset.tagline().to_string(),
            estimated_ratio: ratio,
            estimated_bytes,
            compress_ram_mb,
            extract_ram_mb,
            speed: preset_speed(format).to_string(),
            recommended: preset == recommended,
        });
    }
    estimates
}

fn sample_file(
    path: &Path,
    size: u64,
    take: u64,
    acc: &mut Accumulator,
    reporter: &ProgressReporter,
    cancel: &CancelToken,
) -> Result<u64> {
    let mut file = File::open(path)?;
    let display = path.to_string_lossy().to_string();
    let mut fed = 0u64;
    let mut remaining = take.min(size);
    acc.start_file();
    if size <= take {
        let mut buf = vec![0u8; 256 * 1024];
        while remaining > 0 {
            cancel.check()?;
            let want = remaining.min(buf.len() as u64) as usize;
            let n = file.read(&mut buf[..want])?;
            if n == 0 {
                break;
            }
            acc.feed(&buf[..n]);
            reporter.add_bytes(n as u64, Some(&display));
            fed += n as u64;
            remaining -= n as u64;
        }
    } else {
        let chunk_len = 256 * 1024u64;
        let chunks = take.div_ceil(chunk_len).max(1);
        let mut buf = vec![0u8; chunk_len as usize];
        for i in 0..chunks {
            cancel.check()?;
            let want = (take - fed).min(chunk_len);
            if want == 0 {
                break;
            }
            let offset = if chunks <= 1 {
                0
            } else {
                ((size - want) as u128 * i as u128 / (chunks - 1) as u128) as u64
            };
            file.seek(SeekFrom::Start(offset))?;
            let mut got = 0usize;
            while (got as u64) < want {
                let n = file.read(&mut buf[got..want as usize])?;
                if n == 0 {
                    break;
                }
                got += n;
            }
            acc.feed(&buf[..got]);
            reporter.add_bytes(got as u64, Some(&display));
            fed += got as u64;
        }
    }
    acc.end_file();
    Ok(fed)
}

pub fn analyze_path(path: &Path, options: &AnalyzeOptions) -> Result<AnalysisReport> {
    analyze_paths(std::slice::from_ref(&path.to_path_buf()), options)
}

pub fn analyze_paths(sources: &[PathBuf], options: &AnalyzeOptions) -> Result<AnalysisReport> {
    let started = Instant::now();
    if sources.is_empty() {
        return Err(KratError::Other(
            "choose a file or folder to analyze".into(),
        ));
    }
    options.cancel.check()?;

    let mut files: Vec<(PathBuf, u64)> = Vec::new();
    let mut dirs: u64 = 0;
    let mut total_bytes: u64 = 0;
    for source in sources {
        let meta = std::fs::metadata(source).map_err(|e| {
            KratError::Io(std::io::Error::new(
                e.kind(),
                format!("cannot read {}: {e}", source.display()),
            ))
        })?;
        if meta.is_file() {
            total_bytes = total_bytes.saturating_add(meta.len());
            files.push((source.clone(), meta.len()));
            continue;
        }
        for entry in WalkDir::new(source).follow_links(false) {
            options.cancel.check()?;
            let entry = entry.map_err(|e| {
                KratError::Io(std::io::Error::other(format!(
                    "walking {} failed: {e}",
                    source.display()
                )))
            })?;
            let file_type = entry.file_type();
            if file_type.is_dir() {
                dirs += 1;
            } else if file_type.is_file() {
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                total_bytes = total_bytes.saturating_add(size);
                files.push((entry.path().to_path_buf(), size));
            }
        }
    }
    if files.is_empty() {
        return Err(KratError::Other(
            "no files found to analyze (empty folders cannot be compressed)".into(),
        ));
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut warnings: Vec<String> = Vec::new();
    let planned_sample = total_bytes.min(options.sample_bytes.max(1024 * 1024));
    let reporter = ProgressReporter::new("analyze", planned_sample, 0, options.progress.clone());
    reporter.set_stage("Sampling data for entropy analysis");

    let mut acc = Accumulator::new();
    let mut budget = options.sample_bytes;
    let per_file_cap = options.per_file_sample_bytes.max(1024 * 1024);
    for (path, size) in &files {
        options.cancel.check()?;
        if budget == 0 {
            break;
        }
        if *size == 0 {
            continue;
        }
        let take = (*size).min(per_file_cap).min(budget);
        let read = sample_file(path, *size, take, &mut acc, &reporter, &options.cancel)?;
        budget = budget.saturating_sub(read);
    }

    let (h0, h1) = acc.entropies();
    let dedup_ratio = acc.dedup.duplicate_ratio();
    let sampled_bytes = acc.total;

    let tier = if h0 >= 7.5 || h1 >= 7.1 {
        CompressibilityTier::Low
    } else if h0 <= 5.2 || h1 <= 4.2 || dedup_ratio >= 0.2 {
        CompressibilityTier::High
    } else {
        CompressibilityTier::Moderate
    };

    let (label, detail) = match tier {
        CompressibilityTier::High => (
            "High: logs, code, structured text",
            format!(
                "Order-0 entropy {h0:.2} bits/byte, order-1 {h1:.2} bits/byte. Redundancy is strong; context mixing should pay off."
            ),
        ),
        CompressibilityTier::Moderate => (
            "Moderate: unique prose or mixed data",
            format!(
                "Order-0 entropy {h0:.2} bits/byte, order-1 {h1:.2} bits/byte. Compression helps, but the extreme tiers are a time/ratio trade."
            ),
        ),
        CompressibilityTier::Low => (
            "Low: already compressed or random",
            format!(
                "Order-0 entropy {h0:.2} bits/byte, order-1 {h1:.2} bits/byte. Almost no redundancy remains; extreme tiers will burn CPU for ~1%."
            ),
        ),
    };

    let recommended = match tier {
        CompressibilityTier::High => Preset::Extreme,
        CompressibilityTier::Moderate => Preset::Balanced,
        CompressibilityTier::Low => Preset::Compatible,
    };
    let recommendation = match tier {
        CompressibilityTier::High => {
            "Extreme (ZPAQ) captures the most redundancy. Balanced (7z LZMA2) is the faster compromise; Legacy KGB uses symmetric RAM and much more time.".to_string()
        }
        CompressibilityTier::Moderate => {
            "Balanced (7z LZMA2) usually lands within a few percent of the extreme tiers at a fraction of the time. Pick Extreme for long-term archival.".to_string()
        }
        CompressibilityTier::Low => {
            "Compatible (ZIP) stores this at full speed. The data is already compressed or close to random, so extreme pressers cannot shrink it meaningfully.".to_string()
        }
    };

    let already_compressed = h0 >= 7.5;
    if sampled_bytes < total_bytes && sampled_bytes > 0 {
        warnings.push(format!(
            "Entropy was estimated from a {:.0} MB sample of {} ({} files).",
            sampled_bytes as f64 / MB,
            human_bytes(total_bytes),
            files.len()
        ));
    }
    if already_compressed {
        warnings.push(
            "High entropy detected: the data looks already compressed, encrypted, or random."
                .to_string(),
        );
    }
    if sampled_bytes > 0 && sampled_bytes < 4096 {
        warnings
            .push("The sample is very small; entropy and dedup estimates are noisy.".to_string());
    }
    if dedup_ratio >= 0.25 {
        warnings.push(format!(
            "Content-defined chunking found about {:.0}% duplicate data; solid modes will exploit it.",
            dedup_ratio * 100.0
        ));
    }
    if tier == CompressibilityTier::High && total_bytes > 512 * 1024 * 1024 {
        warnings.push(
            "Extreme tiers can take hours on multi-hundred-megabyte inputs. Consider Balanced if time matters."
                .to_string(),
        );
    }

    let unique_bytes_estimate = ((total_bytes as f64) * (1.0 - dedup_ratio)).round() as u64;
    let estimates = build_estimates(
        total_bytes,
        files.len() as u64,
        dirs,
        h0,
        h1,
        dedup_ratio,
        recommended,
    );

    reporter.finish("Analysis complete");

    let root = sources
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");

    Ok(AnalysisReport {
        root,
        files: files.len() as u64,
        dirs,
        total_bytes,
        sampled_bytes,
        order0_entropy: h0,
        order1_entropy: h1,
        dedup_ratio,
        unique_bytes_estimate,
        compressibility: tier,
        compressibility_label: label.to_string(),
        compressibility_detail: detail,
        already_compressed,
        estimates,
        recommended,
        recommendation,
        warnings,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}
