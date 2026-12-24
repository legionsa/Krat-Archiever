#![no_main]
use libfuzzer_sys::fuzz_target;
use std::io::Write;
use tempfile::NamedTempFile;

fuzz_target!(|data: &[u8]| {
    if let Ok(mut tf) = NamedTempFile::new() {
        let _ = tf.write_all(data);
        let path = tf.path().to_path_buf();
        drop(tf);
        let _ = krat_core::sniff(&path);
        let _ = std::fs::remove_file(&path);
    }
});
