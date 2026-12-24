#![no_main]
use libfuzzer_sys::fuzz_target;
use krat_core::{CancelToken, ExtractOptions, ProgressSink, SecurityLimits};
use krat_formats::{extract_archive, test_archive};

fuzz_target!(|data: &[u8]| {
    if data.is_empty() || data.len() > 512 * 1024 {
        return;
    }
    let Ok(dir) = tempfile::tempdir() else {
        return;
    };
    let archive_path = dir.path().join("input.bin");
    if std::fs::write(&archive_path, data).is_err() {
        return;
    }
    let _ = test_archive(&archive_path, None, &ProgressSink::none(), &CancelToken::new());
    let out = dir.path().join("out");
    let mut options = ExtractOptions::new(&out);
    options.limits = SecurityLimits {
        max_total_bytes: 1024 * 1024,
        max_entry_bytes: 1024 * 1024,
        max_entries: 2_000,
        max_compression_ratio: 100,
        ratio_grace_bytes: 64 * 1024,
        allow_symlinks: false,
    };
    let _ = extract_archive(&archive_path, None, &options, &ProgressSink::none(), &CancelToken::new());
});
