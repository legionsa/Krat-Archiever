#![forbid(unsafe_code)]

pub mod analyze;
pub mod error;
pub mod model;
pub mod security;
pub mod sniff;
pub mod traits;

pub use analyze::{
    analyze_path, analyze_paths, lzma2_dict_bytes, ram_for, AnalysisReport, AnalyzeOptions,
    CompressibilityTier, PresetEstimate, LZMA2_DICT_MB, PAQ6_MEMORY_MB,
};
pub use error::{KratError, Result};
pub use model::{
    collect_sources, human_bytes, now_unix_secs, system_time_to_unix, ArchiveInfo, CancelToken,
    ConflictPolicy, CreateOptions, CreateReport, EntryMeta, ExtractOptions, ExtractReport, Format,
    OpenOptions, Preset, Progress, ProgressReporter, ProgressSink, SecurityLimits,
    SourceCollection, SourceEntry, TestReport,
};
pub use security::{
    create_symlink, prepare_output_path, resolve_conflict_target, sanitize_entry_path,
    validate_symlink_target, BombGuard, StagedFile,
};
pub use sniff::{detect_magic, looks_like_zpaq_name, read_magic, sniff, Detection, KgbFlavor};
pub use traits::{ArchiveReader, ArchiveWriter};
