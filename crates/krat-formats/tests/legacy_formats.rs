//! Integration tests for the read-only legacy readers (LHA/LZH, ARJ, ZOO,
//! ARC/PAK, CAB). Fixtures come from the `unarc-rs` 0.8.1 test suite and are
//! stored under `fixtures/legacy/`; see `fixtures/legacy/README.md`.

use std::fs;
use std::path::{Path, PathBuf};

use krat_core::{
    sniff, CancelToken, ConflictPolicy, CreateOptions, ExtractOptions, Format, KratError, Preset,
    ProgressSink,
};
use krat_formats::{
    create_archive, extract_archive, list_archive, test_archive, update_archive, UpdateOptions,
};

const FIXTURES: &str = "tests/fixtures/legacy";

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("krat-legacy-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(FIXTURES)
        .join(name)
}

fn assert_license(data: &[u8]) {
    let text = String::from_utf8_lossy(data).to_lowercase();
    assert!(
        text.contains("apache license"),
        "fixture is not the Apache LICENSE"
    );
    assert!(!data.is_empty());
}

fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in data {
        crc ^= byte as u16;
        for _ in 0..8 {
            let mask = 0u16.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xA001 & mask);
        }
    }
    crc
}

/// Build a minimal stored ARC/PAK entry using the 29-byte local header layout
/// used by the fixtures (13-byte name field at offset 2, fixed fields at 15).
fn make_arc_stored(name: &str, data: &[u8]) -> Vec<u8> {
    let name_bytes = name.as_bytes();
    let mut header = vec![0u8; 29];
    header[0] = 0x1A;
    header[1] = 0x02; // Unpacked(2), stored
    header[2..2 + name_bytes.len()].copy_from_slice(name_bytes);
    header[15..19].copy_from_slice(&(data.len() as u32).to_le_bytes());
    header[19..21].copy_from_slice(&0u16.to_le_bytes());
    header[21..23].copy_from_slice(&0u16.to_le_bytes());
    header[23..25].copy_from_slice(&crc16(data).to_le_bytes());
    header[25..29].copy_from_slice(&(data.len() as u32).to_le_bytes());
    let mut out = header;
    out.extend_from_slice(data);
    out.extend_from_slice(&[0x1A, 0x00]);
    out
}

#[test]
fn legacy_format_metadata_and_sniff() {
    for format in [
        Format::Lha,
        Format::Arj,
        Format::Zoo,
        Format::Arc,
        Format::Pak,
        Format::Cab,
    ] {
        assert!(!format.can_create(), "{format} must be read-only");
        assert_eq!(Preset::from_format(format), Preset::Compatible);
    }
    assert_eq!(Format::from_extension("lzh"), Some(Format::Lha));
    assert_eq!(Format::from_extension("PAK"), Some(Format::Pak));
    assert_eq!(Format::from_extension("cab"), Some(Format::Cab));
    assert!(Format::ALL.contains(&Format::Cab));
    assert!(Format::Zip.can_create());

    let cases: [(&str, Format); 9] = [
        ("stored.arj", Format::Arj),
        ("method1.arj", Format::Arj),
        ("store.zoo", Format::Zoo),
        ("store.arc", Format::Arc),
        ("crunch.arc", Format::Arc),
        ("license.pak", Format::Pak),
        ("license_none.cab", Format::Cab),
        ("license_mszip.cab", Format::Cab),
        ("lh0_stored.lzh", Format::Lha),
    ];
    for (name, expected) in cases {
        assert_eq!(sniff(&fixture(name)).unwrap().format, expected, "{name}");
    }

    let tmp = temp_dir("sniff-pak-arc");
    let arc_copy = tmp.join("license.arc");
    fs::copy(fixture("license.pak"), &arc_copy).unwrap();
    assert_eq!(sniff(&arc_copy).unwrap().format, Format::Arc);
    assert_eq!(sniff(&fixture("license.pak")).unwrap().format, Format::Pak);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn arj_stored_and_method1_list_extract_test() {
    let tmp = temp_dir("arj");
    for (name, expected_method) in [("stored.arj", "Stored"), ("method1.arj", "CompressedMost")] {
        let archive = fixture(name);
        let info = list_archive(&archive, None).unwrap();
        assert_eq!(info.format, Format::Arj, "{name}");
        assert_eq!(info.file_count(), 1, "{name}");
        let entry = &info.entries[0];
        assert_eq!(entry.path, "LICENSE", "{name}");
        assert_eq!(entry.method.as_deref(), Some(expected_method), "{name}");
        assert_eq!(entry.size, info.total_size);

        let report = extract_archive(
            &archive,
            None,
            &ExtractOptions::new(tmp.join(name.trim_end_matches(".arj"))),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(report.files_extracted, 1, "{name}");
        let extracted = fs::read(tmp.join(name.trim_end_matches(".arj")).join("LICENSE")).unwrap();
        assert_eq!(extracted.len() as u64, entry.size);
        assert_license(&extracted);

        let test =
            test_archive(&archive, None, &ProgressSink::none(), &CancelToken::new()).unwrap();
        assert!(test.ok, "{name}: {:?}", test.failures);
        assert_eq!(test.files_checked, 1, "{name}");
        assert_eq!(test.bytes_verified, entry.size);
    }
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn zoo_store_list_extract_test() {
    let tmp = temp_dir("zoo");
    let archive = fixture("store.zoo");
    let info = list_archive(&archive, None).unwrap();
    assert_eq!(info.format, Format::Zoo);
    assert_eq!(info.file_count(), 1);
    let entry = &info.entries[0];
    assert_eq!(entry.path, "license");
    assert_eq!(entry.method.as_deref(), Some("Stored"));

    let out = tmp.join("out");
    let report = extract_archive(
        &archive,
        None,
        &ExtractOptions::new(&out),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(report.files_extracted, 1);
    let extracted = fs::read(out.join("license")).unwrap();
    assert_eq!(extracted.len() as u64, entry.size);
    assert_license(&extracted);

    let test = test_archive(&archive, None, &ProgressSink::none(), &CancelToken::new()).unwrap();
    assert!(test.ok, "{:?}", test.failures);
    assert_eq!(test.files_checked, 1);
    assert_eq!(test.bytes_verified, entry.size);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn arc_store_and_crunch_list_extract_test() {
    let tmp = temp_dir("arc");
    for (name, expected_method) in [("store.arc", "Unpacked(2)"), ("crunch.arc", "Crunched(8)")] {
        let archive = fixture(name);
        let info = list_archive(&archive, None).unwrap();
        assert_eq!(info.format, Format::Arc, "{name}");
        assert_eq!(info.file_count(), 1, "{name}");
        let entry = &info.entries[0];
        assert_eq!(entry.path, "LICENSE", "{name}");
        assert_eq!(entry.method.as_deref(), Some(expected_method), "{name}");

        let out = tmp.join(name.trim_end_matches(".arc"));
        let report = extract_archive(
            &archive,
            None,
            &ExtractOptions::new(&out),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(report.files_extracted, 1, "{name}");
        let extracted = fs::read(out.join("LICENSE")).unwrap();
        assert_eq!(extracted.len() as u64, entry.size);
        assert_license(&extracted);

        let test =
            test_archive(&archive, None, &ProgressSink::none(), &CancelToken::new()).unwrap();
        assert!(test.ok, "{name}: {:?}", test.failures);
        assert_eq!(test.files_checked, 1, "{name}");
        assert_eq!(test.bytes_verified, entry.size);
    }
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn pak_license_is_read_as_arc() {
    let tmp = temp_dir("pak");
    let archive = fixture("license.pak");
    let info = list_archive(&archive, None).unwrap();
    assert_eq!(info.format, Format::Pak);
    assert_eq!(info.file_count(), 1);
    let entry = &info.entries[0];
    assert_eq!(entry.path, "LICENSE");
    assert_eq!(entry.method.as_deref(), Some("Distilled"));

    let out = tmp.join("out");
    let report = extract_archive(
        &archive,
        None,
        &ExtractOptions::new(&out),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(report.files_extracted, 1);
    assert_license(&fs::read(out.join("LICENSE")).unwrap());

    let test = test_archive(&archive, None, &ProgressSink::none(), &CancelToken::new()).unwrap();
    assert!(test.ok, "{:?}", test.failures);
    assert_eq!(test.bytes_verified, entry.size);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cab_stored_and_mszip_list_extract_test() {
    let tmp = temp_dir("cab");
    for (name, expected_method) in [
        ("license_none.cab", "Stored"),
        ("license_mszip.cab", "MSZIP"),
    ] {
        let archive = fixture(name);
        let info = list_archive(&archive, None).unwrap();
        assert_eq!(info.format, Format::Cab, "{name}");
        assert_eq!(info.file_count(), 1, "{name}");
        let entry = &info.entries[0];
        assert_eq!(entry.path, "LICENSE", "{name}");
        assert_eq!(entry.method.as_deref(), Some(expected_method), "{name}");

        let out = tmp.join(name.trim_end_matches(".cab"));
        let report = extract_archive(
            &archive,
            None,
            &ExtractOptions::new(&out),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(report.files_extracted, 1, "{name}");
        let extracted = fs::read(out.join("LICENSE")).unwrap();
        assert_eq!(extracted.len() as u64, entry.size);
        assert_license(&extracted);

        let test =
            test_archive(&archive, None, &ProgressSink::none(), &CancelToken::new()).unwrap();
        assert!(test.ok, "{name}: {:?}", test.failures);
        assert_eq!(test.files_checked, 1, "{name}");
        assert_eq!(test.bytes_verified, entry.size);
    }
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn lha_stored_list_extract_test() {
    let tmp = temp_dir("lha");
    let archive = fixture("lh0_stored.lzh");
    let info = list_archive(&archive, None).unwrap();
    assert_eq!(info.format, Format::Lha);
    assert_eq!(info.file_count(), 2);
    let by_name: std::collections::BTreeMap<&str, &krat_core::EntryMeta> =
        info.entries.iter().map(|e| (e.path.as_str(), e)).collect();
    let hello = by_name.get("hello.txt").expect("hello.txt entry");
    assert_eq!(hello.size, b"Hello from LHA/LZH!\n".len() as u64);
    assert_eq!(hello.method.as_deref(), Some("-lh0-"));
    assert!(
        hello.modified.is_some(),
        "LHA entry should expose a timestamp"
    );
    let notes = by_name.get("docs/notes.txt").expect("docs/notes.txt entry");
    assert_eq!(notes.size, b"notes from LHA\n".len() as u64);
    assert_eq!(notes.method.as_deref(), Some("-lh0-"));

    let out = tmp.join("out");
    let report = extract_archive(
        &archive,
        None,
        &ExtractOptions::new(&out),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(report.files_extracted, 2);
    assert_eq!(
        fs::read(out.join("hello.txt")).unwrap(),
        b"Hello from LHA/LZH!\n"
    );
    assert_eq!(
        fs::read(out.join("docs/notes.txt")).unwrap(),
        b"notes from LHA\n"
    );

    let test = test_archive(&archive, None, &ProgressSink::none(), &CancelToken::new()).unwrap();
    assert!(test.ok, "{:?}", test.failures);
    assert_eq!(test.files_checked, 2);
    assert_eq!(test.bytes_verified, info.total_size);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn legacy_extract_rejects_path_traversal() {
    let tmp = temp_dir("traversal");
    let archive = tmp.join("traversal.arc");
    fs::write(&archive, make_arc_stored("../esc.txt", b"pwned")).unwrap();

    let info = list_archive(&archive, None).unwrap();
    assert_eq!(info.format, Format::Arc);
    assert_eq!(info.entries[0].path, "../esc.txt");

    let out = tmp.join("out");
    let err = extract_archive(
        &archive,
        None,
        &ExtractOptions::new(&out),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(matches!(err, KratError::UnsafePath(_)), "{err:?}");
    assert!(!out.join("esc.txt").exists());
    assert!(!out.join("../esc.txt").exists());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn legacy_extract_conflict_skip_and_rename() {
    let tmp = temp_dir("conflict");
    let archive = fixture("store.arc");
    let out = tmp.join("out");
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("LICENSE"), b"original").unwrap();

    let mut skip = ExtractOptions::new(&out);
    skip.conflict = ConflictPolicy::Skip;
    let report = extract_archive(
        &archive,
        None,
        &skip,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(report.entries_skipped, 1);
    assert_eq!(fs::read(out.join("LICENSE")).unwrap(), b"original");

    let mut rename = ExtractOptions::new(&out);
    rename.conflict = ConflictPolicy::Rename;
    let report = extract_archive(
        &archive,
        None,
        &rename,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(report.files_extracted, 1);
    assert!(out.join("LICENSE (1)").is_file());
    assert_eq!(fs::read(out.join("LICENSE")).unwrap(), b"original");
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn legacy_formats_are_read_only() {
    let tmp = temp_dir("readonly");
    let source = tmp.join("source.txt");
    fs::write(&source, b"source").unwrap();

    for format in [
        Format::Lha,
        Format::Arj,
        Format::Zoo,
        Format::Arc,
        Format::Pak,
        Format::Cab,
    ] {
        let archive = tmp.join(format!("new.{format}"));
        let options = CreateOptions::new(vec![source.clone()], &archive, format);
        let err = create_archive(&options, &ProgressSink::none(), &CancelToken::new()).unwrap_err();
        assert!(
            matches!(err, KratError::UnsupportedFeature(_)),
            "{format}: {err:?}"
        );
        assert!(!archive.exists(), "{format} should not be created");

        let existing = fixture("store.arc");
        let update = UpdateOptions::default();
        let err = update_archive(
            &existing,
            std::slice::from_ref(&source),
            &update,
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap_err();
        assert!(
            matches!(err, KratError::UnsupportedFeature(_)),
            "{format}: {err:?}"
        );
    }
    let _ = fs::remove_dir_all(&tmp);
}
