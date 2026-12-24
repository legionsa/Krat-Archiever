use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use krat_core::{CancelToken, ExtractOptions, KratError, ProgressSink};
use krat_paq6::{parse_legacy_header, LegacyKgbReader};

const CHECKSUM_MOD: u128 = 9_223_372_036_854_780_000;
const STORED_PASSWORD: &str = "kgb2-aes-test-password";
const PAQ6_PASSWORD: &str = "paq6-aes-password";
const STORED_ARCHIVE: &[u8] = include_bytes!("fixtures/legacy/kgb2_aes_store.kgb");
const PAQ6_ARCHIVE: &[u8] = include_bytes!("fixtures/legacy/kgb2_aes_paq6.kgb");
const PAQ6_PAYLOAD: &[u8] = include_bytes!("fixtures/legacy/sample6.paq");
const SAMPLE: &[u8] = include_bytes!("fixtures/legacy/sample.txt");

const FIRST: &[u8] = b"first encrypted stored payload\n";
const SECOND: &[u8] = b"second encrypted stored payload\n";

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "krat-kgb-aes-{}-{}-{}-{}",
            std::process::id(),
            label,
            stamp,
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn checksum(data: &[u8]) -> u64 {
    (data.iter().map(|&byte| byte as u128).sum::<u128>() % CHECKSUM_MOD) as u64
}

fn padded(data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    out.resize(out.len() + (16 - out.len() % 16) % 16, 0);
    out
}

fn write_archive(dir: &TempDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.0.join(name);
    fs::write(&path, bytes).unwrap();
    path
}

fn extract(reader: &mut LegacyKgbReader, dest: &Path) -> krat_core::ExtractReport {
    let options = ExtractOptions::new(dest);
    reader
        .extract(&options, &ProgressSink::none(), &CancelToken::new())
        .unwrap()
}

#[test]
fn encrypted_stored_header_is_supported_and_listing_needs_no_password() {
    let dir = TempDir::new("meta");
    let archive = write_archive(&dir, "store.kgb", STORED_ARCHIVE);
    let header = parse_legacy_header(&archive).unwrap();
    assert!(header.encrypted);
    assert_eq!(header.algorithm, 0);
    let mut expected_plain = FIRST.repeat(6);
    expected_plain.extend_from_slice(&SECOND.repeat(3));
    assert_eq!(
        header.encryption_checksum,
        Some(checksum(&padded(&expected_plain)))
    );
    assert!(header.supported());
    assert_eq!(header.entries.len(), 2);
    assert_eq!(header.entries[0].path, "secret.txt");
    assert_eq!(header.entries[0].size, FIRST.repeat(6).len() as u64);
    assert_eq!(header.entries[1].path, "nested/second.txt");
    assert_eq!(header.entries[1].size, SECOND.repeat(3).len() as u64);

    let reader = LegacyKgbReader::open(&archive, None).unwrap();
    let info = reader.info();
    assert!(info.encrypted);
    assert!(info.entries.iter().all(|entry| entry.supported));
    assert_eq!(info.entries[0].method.as_deref(), Some("Stored"));
    assert!(info.entries[0].encrypted);
}

#[test]
fn encrypted_stored_requires_password_then_extracts_exactly() {
    let dir = TempDir::new("stored");
    let archive = write_archive(&dir, "store.kgb", STORED_ARCHIVE);

    let mut missing = LegacyKgbReader::open(&archive, None).unwrap();
    let error = missing
        .extract(
            &ExtractOptions::new(dir.0.join("missing")),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(
        matches!(error, KratError::PasswordRequired),
        "got {error:?}"
    );

    let mut wrong = LegacyKgbReader::open(&archive, Some("wrong-password".into())).unwrap();
    let error = wrong
        .test(&ProgressSink::none(), &CancelToken::new())
        .unwrap_err();
    assert!(matches!(error, KratError::WrongPassword), "got {error:?}");

    let mut reader = LegacyKgbReader::open(&archive, Some(STORED_PASSWORD.into())).unwrap();
    let report = extract(&mut reader, &dir.0.join("out"));
    assert_eq!(report.files_extracted, 2);
    assert_eq!(
        report.bytes_written,
        (FIRST.repeat(6).len() + SECOND.repeat(3).len()) as u64
    );
    assert_eq!(
        fs::read(dir.0.join("out/secret.txt")).unwrap(),
        FIRST.repeat(6)
    );
    assert_eq!(
        fs::read(dir.0.join("out/nested/second.txt")).unwrap(),
        SECOND.repeat(3)
    );

    let test = reader
        .test(&ProgressSink::none(), &CancelToken::new())
        .unwrap();
    assert!(test.ok);
    assert_eq!(test.files_checked, 2);
    assert_eq!(
        test.bytes_verified,
        (FIRST.repeat(6).len() + SECOND.repeat(3).len()) as u64
    );
}

#[test]
fn encrypted_paq6_requires_password_then_extracts_exact_payload() {
    let dir = TempDir::new("paq6");
    let archive = write_archive(&dir, "paq6.kgb", PAQ6_ARCHIVE);

    let header = parse_legacy_header(&archive).unwrap();
    assert!(header.encrypted);
    assert_eq!(header.algorithm, 6);
    assert_eq!(header.mem, 6);
    assert_eq!(
        header.encryption_checksum,
        Some(checksum(&padded(PAQ6_PAYLOAD)))
    );
    assert!(header.supported());
    assert_eq!(header.entries[0].path, "sample.txt");
    assert_eq!(header.entries[0].size, SAMPLE.len() as u64);

    let mut missing = LegacyKgbReader::open(&archive, None).unwrap();
    let error = missing
        .extract(
            &ExtractOptions::new(dir.0.join("missing")),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(
        matches!(error, KratError::PasswordRequired),
        "got {error:?}"
    );

    let mut wrong = LegacyKgbReader::open(&archive, Some("wrong-password".into())).unwrap();
    let error = wrong
        .test(&ProgressSink::none(), &CancelToken::new())
        .unwrap_err();
    assert!(matches!(error, KratError::WrongPassword), "got {error:?}");

    let mut reader = LegacyKgbReader::open(&archive, Some(PAQ6_PASSWORD.into())).unwrap();
    let info = reader.info();
    assert_eq!(info.entries[0].method.as_deref(), Some("PAQ6 -m6"));
    assert!(info.entries[0].supported);

    let report = extract(&mut reader, &dir.0.join("out"));
    assert_eq!(report.files_extracted, 1);
    assert_eq!(fs::read(dir.0.join("out/sample.txt")).unwrap(), SAMPLE);

    let test = reader
        .test(&ProgressSink::none(), &CancelToken::new())
        .unwrap();
    assert!(test.ok);
    assert_eq!(test.files_checked, 1);
    assert_eq!(test.bytes_verified, SAMPLE.len() as u64);
}

fn unencrypted_archive(entries: &[(&str, u64)], algorithm: u8, mem: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"KGB2");
    out.push(0);
    out.push(algorithm);
    out.push(mem);
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for (name, size) in entries {
        out.extend_from_slice(&520u32.to_le_bytes());
        let mut raw = vec![0u8; 520];
        raw[0..4].copy_from_slice(&0x20u32.to_le_bytes());
        raw[24..32].copy_from_slice(&1_700_000_000i64.to_le_bytes());
        raw[32..40].copy_from_slice(&(*size as i64).to_le_bytes());
        for (index, unit) in name.encode_utf16().enumerate() {
            raw[40 + index * 2..42 + index * 2].copy_from_slice(&unit.to_le_bytes());
        }
        out.extend_from_slice(&raw);
        out.extend_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

#[test]
fn unencrypted_stored_and_paq6_still_extract() {
    let dir = TempDir::new("plain");
    let first = FIRST.repeat(4);
    let second = SECOND.repeat(2);

    let stored = write_archive(
        &dir,
        "stored.kgb",
        &unencrypted_archive(
            &[
                ("first.txt", first.len() as u64),
                ("second.txt", second.len() as u64),
            ],
            0,
            0,
            &{
                let mut body = Vec::new();
                body.extend_from_slice(&first);
                body.extend_from_slice(&second);
                body
            },
        ),
    );
    let mut reader = LegacyKgbReader::open(&stored, None).unwrap();
    assert!(!reader.header().encrypted);
    assert!(reader.header().supported());
    assert_eq!(
        extract(&mut reader, &dir.0.join("stored-out")).files_extracted,
        2
    );
    assert_eq!(fs::read(dir.0.join("stored-out/first.txt")).unwrap(), first);
    assert_eq!(
        fs::read(dir.0.join("stored-out/second.txt")).unwrap(),
        second
    );

    let paq6 = write_archive(
        &dir,
        "paq6.kgb",
        &unencrypted_archive(&[("sample.txt", SAMPLE.len() as u64)], 6, 6, PAQ6_PAYLOAD),
    );
    let mut reader = LegacyKgbReader::open(&paq6, None).unwrap();
    assert_eq!(
        extract(&mut reader, &dir.0.join("paq6-out")).files_extracted,
        1
    );
    assert_eq!(fs::read(dir.0.join("paq6-out/sample.txt")).unwrap(), SAMPLE);
}
