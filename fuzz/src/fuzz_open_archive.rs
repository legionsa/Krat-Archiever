#![no_main]
use libfuzzer_sys::fuzz_target;
use std::io::Write;
use tempfile::NamedTempFile;

fuzz_target!(|data: &[u8]| {
    if data.len() > (1 << 20) {
        return;
    }
    if let Ok(mut tf) = NamedTempFile::new() {
        let _ = tf.write_all(data);
        let path = tf.path().to_path_buf();
        drop(tf);
        if let Ok(info) = krat_formats::list_archive(&path, None) {
            if info.format == krat_core::Format::Zip || info.format == krat_core::Format::SevenZip {
                if let Some(entry) = info.files().next() {
                    let _ = krat_formats::preview_entry(&path, None, &entry.path, 4096);
                }
            }
        }
        let _ = std::fs::remove_file(&path);
    }
});
