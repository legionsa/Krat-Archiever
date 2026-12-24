use std::fs;
use std::path::PathBuf;

use krat_core::{CancelToken, ExtractOptions, Format, KratError, ProgressSink};
use krat_formats::{extract_archive, list_archive, test_archive};

const ONE: &[u8] = include_bytes!("../../krat-paq6/tests/fixtures/legacy/legacy_one.txt");
const TWO: &[u8] = include_bytes!("../../krat-paq6/tests/fixtures/legacy/legacy_two.txt");
const PAQ_M3: &[u8] = include_bytes!("../../krat-paq6/tests/fixtures/legacy/legacy_multi_m3.paq");

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("krat-legacy-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn kgb1_archive(mem: u8, files: &[(&str, u64)], payload: &[u8]) -> Vec<u8> {
    let mut out = format!("KGB_arch -{mem}\r\n").into_bytes();
    for (name, size) in files {
        out.extend_from_slice(format!("{size}\t{name}\r\n").as_bytes());
    }
    out.extend_from_slice(&[26, 12, 0]);
    out.extend_from_slice(payload);
    out
}

fn kgb2_header(entries: &[(&str, u64, u32)], algo: u8, mode: u8, encrypted: bool) -> Vec<u8> {
    let mut out = b"KGB2".to_vec();
    out.push(u8::from(encrypted));
    out.push(algo);
    out.push(mode);
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for (name, size, attrib) in entries {
        let mut fh = vec![0u8; 560];
        fh[0..4].copy_from_slice(&attrib.to_le_bytes());
        fh[24..32].copy_from_slice(&1_798_000_000i64.to_le_bytes());
        fh[32..40].copy_from_slice(&(*size as i64).to_le_bytes());
        for (i, unit) in name.encode_utf16().enumerate() {
            if i < 259 {
                let bytes = unit.to_le_bytes();
                fh[40 + i * 2] = bytes[0];
                fh[41 + i * 2] = bytes[1];
            }
        }
        out.extend_from_slice(&560u32.to_le_bytes());
        out.extend_from_slice(&fh);
        out.extend_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes());
    }
    if encrypted {
        out.extend_from_slice(&0xfeed_face_cafe_beefu64.to_le_bytes());
    }
    out
}

#[test]
fn kgb1_legacy_list_test_extract_and_select() {
    let tmp = temp_dir("v1");
    let archive = tmp.join("legacy.kgb");
    let files = [
        ("one.txt", ONE.len() as u64),
        ("dir/two.txt", TWO.len() as u64),
    ];
    fs::write(&archive, kgb1_archive(3, &files, PAQ_M3)).unwrap();

    let info = list_archive(&archive, None).unwrap();
    assert_eq!(info.format, Format::Kgb);
    assert!(info.format_label.contains("legacy 1.x"));
    assert_eq!(info.file_count(), 2);
    let names: Vec<&str> = info.entries.iter().map(|e| e.path.as_str()).collect();
    assert!(names.contains(&"one.txt"));
    assert!(names.contains(&"dir/two.txt"));

    let test = test_archive(&archive, None, &ProgressSink::none(), &CancelToken::new()).unwrap();
    assert!(test.ok);
    assert_eq!(test.files_checked, 2);
    assert_eq!(test.bytes_verified, (ONE.len() + TWO.len()) as u64);

    let out = tmp.join("out");
    let extract = extract_archive(
        &archive,
        None,
        &ExtractOptions::new(&out),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(extract.files_extracted, 2);
    assert_eq!(fs::read(out.join("one.txt")).unwrap(), ONE);
    assert_eq!(fs::read(out.join("dir/two.txt")).unwrap(), TWO);

    let mut partial = ExtractOptions::new(tmp.join("partial"));
    partial.selection = Some(vec!["dir/two.txt".into()]);
    let extract = extract_archive(
        &archive,
        None,
        &partial,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(extract.files_extracted, 1);
    assert!(!tmp.join("partial/one.txt").exists());
    assert_eq!(fs::read(tmp.join("partial/dir/two.txt")).unwrap(), TWO);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn kgb2_paq6_legacy_list_test_extract() {
    let tmp = temp_dir("v2");
    let archive = tmp.join("legacy2.kgb");
    let entries = [
        ("one.txt", ONE.len() as u64, 0x20u32),
        ("dir/two.txt", TWO.len() as u64, 0x20u32),
    ];
    let mut bytes = kgb2_header(&entries, 6, 3, false);
    bytes.extend_from_slice(PAQ_M3);
    fs::write(&archive, &bytes).unwrap();

    let info = list_archive(&archive, None).unwrap();
    assert!(info.format_label.contains("legacy 2 beta"));
    assert_eq!(info.file_count(), 2);
    assert!(info.entries.iter().all(|e| e.supported));
    assert_eq!(
        info.entries
            .iter()
            .find(|e| e.path == "one.txt")
            .unwrap()
            .method
            .as_deref(),
        Some("PAQ6 -m3")
    );

    let test = test_archive(&archive, None, &ProgressSink::none(), &CancelToken::new()).unwrap();
    assert!(test.ok);
    assert_eq!(test.files_checked, 2);

    let out = tmp.join("out");
    extract_archive(
        &archive,
        None,
        &ExtractOptions::new(&out),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(fs::read(out.join("one.txt")).unwrap(), ONE);
    assert_eq!(fs::read(out.join("dir/two.txt")).unwrap(), TWO);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn kgb2_stored_algorithm_zero_extracts() {
    let tmp = temp_dir("stored");
    let archive = tmp.join("stored.kgb");
    let entries = [
        ("one.txt", ONE.len() as u64, 0x20u32),
        ("dir/two.txt", TWO.len() as u64, 0x20u32),
    ];
    let mut bytes = kgb2_header(&entries, 0, 0, false);
    bytes.extend_from_slice(ONE);
    bytes.extend_from_slice(TWO);
    fs::write(&archive, &bytes).unwrap();

    let info = list_archive(&archive, None).unwrap();
    assert_eq!(info.file_count(), 2);
    assert_eq!(info.entries[0].method.as_deref(), Some("Stored"));
    let out = tmp.join("out");
    extract_archive(
        &archive,
        None,
        &ExtractOptions::new(&out),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(fs::read(out.join("one.txt")).unwrap(), ONE);
    assert_eq!(fs::read(out.join("dir/two.txt")).unwrap(), TWO);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn kgb2_unsupported_algorithm_lists_but_refuses_extract() {
    let tmp = temp_dir("unsupported");
    let archive = tmp.join("paq5.kgb");
    let entries = [("a.txt", 3u64, 0x20u32)];
    let mut bytes = kgb2_header(&entries, 5, 3, false);
    bytes.extend_from_slice(b"xyz");
    fs::write(&archive, &bytes).unwrap();

    let info = list_archive(&archive, None).unwrap();
    assert_eq!(info.file_count(), 1);
    assert!(!info.entries[0].supported);
    assert!(!info.warnings.is_empty());
    let err = extract_archive(
        &archive,
        None,
        &ExtractOptions::new(tmp.join("out")),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(
        matches!(err, KratError::UnsupportedFeature(_)),
        "got {err:?}"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn kgb2_encrypted_legacy_asks_for_password() {
    let tmp = temp_dir("encrypted");
    let archive = tmp.join("locked.kgb");
    let entries = [("a.txt", 3u64, 0x20u32)];
    let mut bytes = kgb2_header(&entries, 6, 3, true);
    bytes.extend_from_slice(&[0u8; 16]);
    fs::write(&archive, &bytes).unwrap();
    let info = list_archive(&archive, None).unwrap();
    assert!(info.encrypted);
    assert!(info.entries[0].supported);
    let err = test_archive(&archive, None, &ProgressSink::none(), &CancelToken::new()).unwrap_err();
    assert!(
        matches!(err, KratError::PasswordRequired),
        "got {err:?}"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn kgb2_encrypted_aes_stored_extracts_with_password() {
    const STORED_ARCHIVE: &[u8] =
        include_bytes!("../../krat-paq6/tests/fixtures/legacy/kgb2_aes_store.kgb");
    let tmp = temp_dir("aes-store");
    let archive = tmp.join("aes.kgb");
    fs::write(&archive, STORED_ARCHIVE).unwrap();
    let info = list_archive(&archive, None).unwrap();
    assert!(info.encrypted);
    assert!(info.entries.iter().all(|entry| entry.supported));
    let err = extract_archive(
        &archive,
        None,
        &ExtractOptions::new(tmp.join("out")),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(matches!(err, KratError::PasswordRequired), "got {err:?}");
    let err = extract_archive(
        &archive,
        Some("wrong".into()),
        &ExtractOptions::new(tmp.join("wrong")),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(matches!(err, KratError::WrongPassword), "got {err:?}");
    let extract = extract_archive(
        &archive,
        Some("kgb2-aes-test-password".into()),
        &ExtractOptions::new(tmp.join("out")),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(extract.files_extracted, 2);
    let first = fs::read(tmp.join("out/secret.txt")).unwrap();
    let second = fs::read(tmp.join("out/nested/second.txt")).unwrap();
    assert_eq!(first, b"first encrypted stored payload\n".repeat(6));
    assert_eq!(second, b"second encrypted stored payload\n".repeat(3));
    let _ = fs::remove_dir_all(&tmp);
}
