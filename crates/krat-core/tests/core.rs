use std::fs;
use std::path::PathBuf;

use krat_core::{
    analyze_path, analyze_paths, collect_sources, detect_magic, sanitize_entry_path, sniff,
    AnalyzeOptions, BombGuard, CancelToken, CompressibilityTier, EntryMeta, Format, KratError,
    Preset, ProgressSink, SecurityLimits,
};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("krat-core-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn sanitize_rejects_traversal_and_absolute() {
    for bad in [
        "../etc/passwd",
        "a/../../b",
        "/etc/passwd",
        "..\\windows\\system32",
        "C:\\evil.txt",
        "C:evil.txt",
        "",
        ".",
        "a/\0b",
    ] {
        assert!(
            sanitize_entry_path(bad).is_err(),
            "expected '{bad}' to be rejected"
        );
    }
    assert_eq!(
        sanitize_entry_path("logs/./2026/file.txt").unwrap(),
        PathBuf::from("logs/2026/file.txt")
    );
    assert_eq!(
        sanitize_entry_path("a\\b\\c.txt").unwrap(),
        PathBuf::from("a/b/c.txt")
    );
}

#[test]
fn sanitize_rejects_windows_devices_ads_trailing_dots_and_controls() {
    for bad in [
        "CON",
        "con.txt",
        "nul.log",
        "PRN",
        "AUX",
        "COM1",
        "com9.txt",
        "LPT1",
        "lpt9.dat",
        "trailing.",
        "trailing ",
        "dir/bad. /file.txt",
        "file:stream",
        "dir/name:ads",
        "ctrl\u{1}name.txt",
        "line\nbreak.txt",
        "del\u{7f}.txt",
    ] {
        assert!(
            sanitize_entry_path(bad).is_err(),
            "expected unsafe name '{bad}' to be rejected"
        );
    }
    assert_eq!(
        sanitize_entry_path("console/COM10.txt/COM1x.txt").unwrap(),
        PathBuf::from("console/COM10.txt/COM1x.txt")
    );
}

#[test]
fn bomb_guard_checks_ratio_and_total() {
    let limits = SecurityLimits {
        max_compression_ratio: 100,
        ratio_grace_bytes: 1024,
        ..SecurityLimits::default()
    };
    let mut guard = BombGuard::new(limits.clone());
    let mut ok_entry = EntryMeta::file("ok.bin", 10_000);
    ok_entry.compressed_size = Some(500);
    guard.check_entry(&ok_entry).unwrap();
    let mut bomb = EntryMeta::file("bomb.bin", 10_000);
    bomb.compressed_size = Some(10);
    assert!(matches!(
        guard.check_entry(&bomb),
        Err(KratError::BombGuard(_))
    ));
    assert!(guard.record_written(5_000).is_ok());
    assert!(guard.record_written(100_000_000).is_err());
}

#[test]
fn magic_detection_covers_all_formats() {
    let mut lha = vec![0x00, 0x00];
    lha.extend_from_slice(b"-lh0-");
    lha.extend_from_slice(&[0u8; 16]);
    let mut lzh = vec![0x00, 0x00];
    lzh.extend_from_slice(b"-lz5-");
    lzh.extend_from_slice(&[0u8; 16]);
    let cases: [(&[u8], &str); 16] = [
        (b"PK\x03\x04rest", "zip"),
        (b"PK\x05\x06rest", "zip"),
        (b"7z\xbc\xaf\x27\x1c", "7z"),
        (b"Rar!\x1a\x07\x00", "rar"),
        (b"Rar!\x1a\x07\x01\x00", "rar"),
        (b"KRATKGB\x01", "kgb"),
        (b"KGB_arch -5", "kgb"),
        (b"KGB2something", "kgb"),
        (b"zPQ\x01", "zpaq"),
        (b"MSCF\x00\x00\x00\x00", "cab"),
        (b"\x00\x00-lh0-rest", "lha/lzh"),
        (b"\x00\x00-lz5-rest", "lha/lzh"),
        (b"\x60\xea\x00\x00rest", "arj"),
        (b"\x1a\x0brest", "arc"),
        (b"ZOO 2.10 Archive\x1a\x00\x00\xdc\xa7\xc4\xfd", "zoo"),
        (b"\xdc\xa7\xc4\xfdrest", "zoo"),
    ];
    for (bytes, expected) in cases {
        let detection = detect_magic(bytes).unwrap();
        assert_eq!(detection.format.label().to_ascii_lowercase(), expected);
    }
    assert!(detect_magic(b"not an archive").is_err());
    assert!(detect_magic(b"").is_err());
    assert!(detect_magic(&[
        0x37, 0x6b, 0x53, 0x74, 0xa0, 0x31, 0x83, 0xd3, 0x8c, 0xb2, 0x28, 0xb0, 0xd3
    ])
    .is_ok());
}

#[test]
fn sniff_relabels_arc_pak_by_extension() {
    let tmp = temp_dir("sniff-pak");
    let mut arc = vec![0x1a, 0x05];
    arc.extend_from_slice(&[0u8; 64]);
    let arc_path = tmp.join("legacy.arc");
    let pak_path = tmp.join("legacy.pak");
    fs::write(&arc_path, &arc).unwrap();
    fs::write(&pak_path, &arc).unwrap();

    assert_eq!(sniff(&arc_path).unwrap().format, Format::Arc);
    assert_eq!(sniff(&pak_path).unwrap().format, Format::Pak);
    assert_eq!(
        sniff(&pak_path).unwrap().description,
        "PAK archive (ARC-compatible header, .pak extension)"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn analyze_text_and_duplicates() {
    let tmp = temp_dir("analyze");
    let dir = tmp.join("logs");
    fs::create_dir_all(dir.join("sub")).unwrap();
    let line = "2026-12-24 INFO request handled path=/api/v1/items status=200 duration_ms=12\n";
    fs::write(dir.join("app.log"), line.repeat(3000)).unwrap();
    fs::write(dir.join("sub/copy.log"), line.repeat(3000)).unwrap();
    let report = analyze_path(&dir, &AnalyzeOptions::default()).unwrap();
    assert_eq!(report.files, 2);
    assert!(report.total_bytes > 0);
    assert!(
        report.order0_entropy < 5.5,
        "h0 = {}",
        report.order0_entropy
    );
    assert!(report.order1_entropy <= report.order0_entropy + 0.01);
    assert!(report.dedup_ratio > 0.3, "dedup = {}", report.dedup_ratio);
    assert_eq!(report.compressibility, CompressibilityTier::High);
    assert_eq!(report.recommended, Preset::Extreme);
    assert_eq!(report.estimates.len(), 4);
    let kgb = report
        .estimates
        .iter()
        .find(|e| e.preset == Preset::LegacyKgb)
        .unwrap();
    assert!(kgb.compress_ram_mb >= 18.0 && kgb.extract_ram_mb == kgb.compress_ram_mb);
    assert!(
        report
            .estimates
            .iter()
            .find(|e| e.recommended)
            .unwrap()
            .preset
            == Preset::Extreme
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn analyze_detects_high_entropy() {
    let tmp = temp_dir("random");
    let file = tmp.join("blob.bin");
    let mut state = 0x1234_5678_9abc_def0u64;
    let mut data = Vec::with_capacity(200_000);
    for _ in 0..200_000 {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        data.push((state >> 33) as u8);
    }
    fs::write(&file, &data).unwrap();
    let report = analyze_path(&file, &AnalyzeOptions::default()).unwrap();
    assert!(
        report.order0_entropy > 7.5,
        "h0 = {}",
        report.order0_entropy
    );
    assert_eq!(report.compressibility, CompressibilityTier::Low);
    assert_eq!(report.recommended, Preset::Compatible);
    let zip = report
        .estimates
        .iter()
        .find(|e| e.preset == Preset::Compatible)
        .unwrap();
    assert!(zip.estimated_ratio > 0.9, "ratio = {}", zip.estimated_ratio);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn analyze_can_be_cancelled() {
    let tmp = temp_dir("cancel");
    let file = tmp.join("a.txt");
    fs::write(&file, b"hello ".repeat(100_000)).unwrap();
    let cancel = CancelToken::new();
    cancel.cancel();
    let options = AnalyzeOptions {
        cancel,
        ..AnalyzeOptions::default()
    };
    let err = analyze_paths(&[file], &options).unwrap_err();
    assert!(matches!(err, KratError::Cancelled));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn collect_sources_builds_deterministic_paths() {
    let tmp = temp_dir("collect");
    let src = tmp.join("folder");
    fs::create_dir_all(src.join("b")).unwrap();
    fs::write(src.join("z.txt"), b"z").unwrap();
    fs::write(src.join("b/a.txt"), b"aa").unwrap();
    let dest = tmp.join("out.zip");
    let collection = collect_sources(&[src], &dest).unwrap();
    let paths: Vec<&str> = collection
        .entries
        .iter()
        .map(|e| e.archive_path.as_str())
        .collect();
    assert!(paths.contains(&"folder/"));
    assert!(paths.contains(&"folder/b/"));
    assert!(paths.contains(&"folder/b/a.txt"));
    assert!(paths.contains(&"folder/z.txt"));
    assert!(paths.windows(2).all(|w| w[0] <= w[1]));
    assert_eq!(collection.file_count, 2);
    assert_eq!(collection.total_bytes, 3);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn analyze_progress_is_reported() {
    let tmp = temp_dir("progress");
    let file = tmp.join("data.txt");
    fs::write(&file, "abc def ghi\n".repeat(5000)).unwrap();
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let events_clone = events.clone();
    let options = AnalyzeOptions {
        progress: ProgressSink::new(move |p| events_clone.lock().unwrap().push(p.stage.clone())),
        ..AnalyzeOptions::default()
    };
    let _ = analyze_path(&file, &options).unwrap();
    let stages = events.lock().unwrap().clone();
    assert!(stages.iter().any(|s| s.contains("Sampling")));
    assert!(stages.iter().any(|s| s.contains("complete")));
    let _ = fs::remove_dir_all(&tmp);
}
