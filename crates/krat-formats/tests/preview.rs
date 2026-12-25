use std::fs;
use std::io::Cursor;
use std::path::PathBuf;

use krat_core::{CancelToken, CreateOptions, Format, KratError, ProgressSink};
use krat_formats::{create_archive, list_archive, preview_entry};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("krat-preview-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn zip_preview_returns_text_and_hex() {
    let tmp = temp_dir("zip");
    let src = tmp.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        src.join("notes.txt"),
        b"hello preview\nsecond line\n".repeat(20),
    )
    .unwrap();
    fs::write(
        src.join("blob.bin"),
        (0..600u32)
            .map(|i| ((i * 37) % 256) as u8)
            .collect::<Vec<u8>>(),
    )
    .unwrap();
    let archive = tmp.join("a.zip");
    let options = CreateOptions::new(vec![src], &archive, Format::Zip);
    create_archive(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();

    let text = preview_entry(&archive, None, "src/notes.txt", 4096).unwrap();
    assert_eq!(text.kind, "text");
    assert!(text.text.starts_with("hello preview\nsecond line\n"));
    assert_eq!(text.total_size, 520);
    assert!(!text.truncated);

    let hex = preview_entry(&archive, None, "src/blob.bin", 4096).unwrap();
    assert_eq!(hex.kind, "hex");
    assert!(hex.text.contains("00000000  "));
    assert!(hex.truncated);

    let err = preview_entry(&archive, None, "src/missing.txt", 4096).unwrap_err();
    assert!(matches!(err, KratError::InvalidArchive(_)));
    let _ = fs::remove_dir_all(&tmp);
}

const ONE: &[u8] = include_bytes!("../../krat-paq6/tests/fixtures/legacy/legacy_one.txt");
const TWO: &[u8] = include_bytes!("../../krat-paq6/tests/fixtures/legacy/legacy_two.txt");
const PAQ_M3: &[u8] = include_bytes!("../../krat-paq6/tests/fixtures/legacy/legacy_multi_m3.paq");
const LEGACY_KGB2_AES_STORE: &[u8] =
    include_bytes!("../../krat-paq6/tests/fixtures/legacy/kgb2_aes_store.kgb");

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

fn crc16(data: &[u8]) -> u16 {
    (crc32fast::hash(data) & 0xffff) as u16
}

fn rar4_block(kind: u8, flags: u16, body: &[u8]) -> Vec<u8> {
    let size = (7 + body.len()) as u16;
    let mut block = Vec::with_capacity(size as usize);
    block.extend_from_slice(&[0, 0, kind]);
    block.extend_from_slice(&flags.to_le_bytes());
    block.extend_from_slice(&size.to_le_bytes());
    block.extend_from_slice(body);
    let crc = crc16(&block[2..]);
    block[0..2].copy_from_slice(&crc.to_le_bytes());
    block
}

fn rar4_solid_stored_archive(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = b"Rar!\x1a\x07\x00".to_vec();
    out.extend_from_slice(&rar4_block(0x73, 0x0008, &[0u8; 6]));
    for (name, data) in files {
        let name_bytes = name.as_bytes();
        let mut body = Vec::new();
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.push(3);
        body.extend_from_slice(&crc32fast::hash(data).to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.push(20);
        body.push(0x30);
        body.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        body.extend_from_slice(&0o100644u32.to_le_bytes());
        body.extend_from_slice(name_bytes);
        out.extend_from_slice(&rar4_block(0x74, 0x0010, &body));
        out.extend_from_slice(data);
    }
    out.extend_from_slice(&rar4_block(0x7b, 0, &[]));
    out
}

#[test]
fn solid_7z_preview_late_entry_and_truncation() {
    let tmp = temp_dir("solid-7z");
    let src = tmp.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.txt"), b"first solid member\n".repeat(40)).unwrap();
    fs::write(src.join("b.txt"), b"second solid member\n".repeat(80)).unwrap();
    let archive = tmp.join("a.7z");
    let mut options = CreateOptions::new(vec![src.clone()], &archive, Format::SevenZip);
    options.level = Some(0);
    create_archive(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();
    assert!(list_archive(&archive, None).unwrap().solid);

    let text = preview_entry(&archive, None, "src/b.txt", 4096).unwrap();
    assert_eq!(text.kind, "text");
    assert!(text.text.starts_with("second solid member\n"));
    assert_eq!(
        text.total_size,
        fs::metadata(src.join("b.txt")).unwrap().len()
    );
    assert!(!text.truncated);

    let first = preview_entry(&archive, None, "src/a.txt", 4096).unwrap();
    assert_eq!(first.kind, "text");
    assert!(first.text.starts_with("first solid member\n"));
    assert!(!first.truncated);

    let cut = preview_entry(&archive, None, "src/b.txt", 1024).unwrap();
    assert!(cut.truncated);
    assert!(cut.text.starts_with("second solid member\n"));
    assert_eq!(cut.bytes_shown, 1024);

    let err = preview_entry(&archive, None, "src/missing.txt", 4096).unwrap_err();
    assert!(matches!(err, KratError::InvalidArchive(_)));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn solid_7z_encrypted_preview_wrong_password() {
    let tmp = temp_dir("solid-7z-enc");
    let src = tmp.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.txt"), b"first encrypted member\n".repeat(40)).unwrap();
    fs::write(src.join("b.txt"), b"second encrypted member\n".repeat(80)).unwrap();
    let archive = tmp.join("a.7z");
    let mut options = CreateOptions::new(vec![src.clone()], &archive, Format::SevenZip);
    options.level = Some(0);
    options.password = Some("7z-pass".into());
    create_archive(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();

    let text = preview_entry(&archive, Some("7z-pass"), "src/b.txt", 4096).unwrap();
    assert!(text.text.starts_with("second encrypted member\n"));
    assert!(matches!(
        preview_entry(&archive, Some("wrong"), "src/b.txt", 4096).unwrap_err(),
        KratError::WrongPassword | KratError::InvalidArchive(_)
    ));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn non_solid_7z_preview_still_works() {
    let tmp = temp_dir("non-solid-7z");
    let archive = tmp.join("a.7z");
    let mut writer = sevenz_rust2::ArchiveWriter::create(&archive).unwrap();
    writer
        .push_archive_entry(
            sevenz_rust2::ArchiveEntry::new_file("a.txt"),
            Some(Cursor::new(b"non-solid alpha\n")),
        )
        .unwrap();
    writer
        .push_archive_entry(
            sevenz_rust2::ArchiveEntry::new_file("b.txt"),
            Some(Cursor::new(b"non-solid beta\n")),
        )
        .unwrap();
    writer.finish().unwrap();
    assert!(
        !sevenz_rust2::ArchiveReader::open(&archive, sevenz_rust2::Password::from(""))
            .unwrap()
            .archive()
            .is_solid
    );

    let first = preview_entry(&archive, None, "a.txt", 4096).unwrap();
    assert_eq!(first.kind, "text");
    assert_eq!(first.text, "non-solid alpha\n");
    let second = preview_entry(&archive, None, "b.txt", 4096).unwrap();
    assert_eq!(second.kind, "text");
    assert_eq!(second.text, "non-solid beta\n");
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn solid_rar_preview_late_entry_and_truncation() {
    let tmp = temp_dir("solid-rar");
    let archive = tmp.join("a.rar");
    let first = b"first rar member\n".repeat(40);
    let second = b"second rar member\n".repeat(80);
    fs::write(
        &archive,
        rar4_solid_stored_archive(&[("a.txt", &first), ("b.txt", &second)]),
    )
    .unwrap();
    assert!(rarchive::Archive::open(&archive).unwrap().is_solid());

    let text = preview_entry(&archive, None, "b.txt", 4096).unwrap();
    assert_eq!(text.kind, "text");
    assert!(text.text.starts_with("second rar member\n"));
    assert_eq!(text.total_size, second.len() as u64);
    assert!(!text.truncated);

    let cut = preview_entry(&archive, None, "b.txt", 1024).unwrap();
    assert!(cut.truncated);
    assert!(cut.text.starts_with("second rar member\n"));
    assert_eq!(cut.bytes_shown, 1024);

    let err = preview_entry(&archive, None, "missing.txt", 4096).unwrap_err();
    assert!(matches!(err, KratError::InvalidArchive(_)));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn kgb_native_preview_late_entry_truncation_missing_and_password() {
    let tmp = temp_dir("kgb-native");
    let src = tmp.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.txt"), b"first kgb member\n".repeat(40)).unwrap();
    fs::write(src.join("b.txt"), b"second kgb member\n".repeat(80)).unwrap();
    let archive = tmp.join("a.kgb");
    let options = CreateOptions::new(vec![src.clone()], &archive, Format::Kgb);
    create_archive(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();

    let text = preview_entry(&archive, None, "src/b.txt", 4096).unwrap();
    assert_eq!(text.kind, "text");
    assert!(text.text.starts_with("second kgb member\n"));
    assert_eq!(
        text.total_size,
        fs::metadata(src.join("b.txt")).unwrap().len()
    );
    assert!(!text.truncated);

    let cut = preview_entry(&archive, None, "src/b.txt", 1024).unwrap();
    assert!(cut.truncated);
    assert_eq!(cut.bytes_shown, 1024);

    let err = preview_entry(&archive, None, "src/missing.txt", 4096).unwrap_err();
    assert!(matches!(err, KratError::InvalidArchive(_)));

    let encrypted = tmp.join("enc.kgb");
    let mut options = CreateOptions::new(vec![src.clone()], &encrypted, Format::Kgb);
    options.password = Some("kgb-pass".into());
    create_archive(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();
    assert!(preview_entry(&encrypted, Some("kgb-pass"), "src/b.txt", 4096).is_ok());
    assert!(matches!(
        preview_entry(&encrypted, None, "src/b.txt", 4096).unwrap_err(),
        KratError::PasswordRequired
    ));
    assert!(matches!(
        preview_entry(&encrypted, Some("wrong"), "src/b.txt", 4096).unwrap_err(),
        KratError::WrongPassword | KratError::InvalidArchive(_)
    ));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn legacy_kgb1_preview_late_entry_and_truncation() {
    let tmp = temp_dir("legacy-kgb1");
    let archive = tmp.join("legacy.kgb");
    let files = [
        ("one.txt", ONE.len() as u64),
        ("dir/two.txt", TWO.len() as u64),
    ];
    fs::write(&archive, kgb1_archive(3, &files, PAQ_M3)).unwrap();

    let text = preview_entry(&archive, None, "dir/two.txt", 4096).unwrap();
    assert_eq!(text.kind, "text");
    assert_eq!(text.text, String::from_utf8_lossy(TWO));
    assert_eq!(text.total_size, TWO.len() as u64);
    assert!(!text.truncated);

    let cut = preview_entry(&archive, None, "dir/two.txt", 1024).unwrap();
    assert!(cut.truncated);
    assert_eq!(cut.bytes_shown, 1024);

    let err = preview_entry(&archive, None, "missing.txt", 4096).unwrap_err();
    assert!(matches!(err, KratError::InvalidArchive(_)));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn legacy_kgb2_paq6_preview_late_entry_and_truncation() {
    let tmp = temp_dir("legacy-kgb2");
    let archive = tmp.join("legacy2.kgb");
    let entries = [
        ("one.txt", ONE.len() as u64, 0x20u32),
        ("dir/two.txt", TWO.len() as u64, 0x20u32),
    ];
    let mut bytes = kgb2_header(&entries, 6, 3, false);
    bytes.extend_from_slice(PAQ_M3);
    fs::write(&archive, &bytes).unwrap();

    let text = preview_entry(&archive, None, "dir/two.txt", 4096).unwrap();
    assert_eq!(text.kind, "text");
    assert_eq!(text.text, String::from_utf8_lossy(TWO));
    assert_eq!(text.total_size, TWO.len() as u64);
    assert!(!text.truncated);

    let cut = preview_entry(&archive, None, "dir/two.txt", 1024).unwrap();
    assert!(cut.truncated);
    assert_eq!(cut.bytes_shown, 1024);

    let err = preview_entry(&archive, None, "missing.txt", 4096).unwrap_err();
    assert!(matches!(err, KratError::InvalidArchive(_)));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn legacy_kgb2_encrypted_fixture_preview() {
    let tmp = temp_dir("legacy-kgb2-enc");
    let archive = tmp.join("aes.kgb");
    fs::write(&archive, LEGACY_KGB2_AES_STORE).unwrap();

    let text = preview_entry(
        &archive,
        Some("kgb2-aes-test-password"),
        "nested/second.txt",
        4096,
    )
    .unwrap();
    assert_eq!(text.kind, "text");
    assert!(text.text.contains("second encrypted stored payload"));
    assert_eq!(
        text.total_size,
        b"second encrypted stored payload\n".repeat(3).len() as u64
    );

    assert!(matches!(
        preview_entry(&archive, None, "nested/second.txt", 4096).unwrap_err(),
        KratError::PasswordRequired
    ));
    assert!(matches!(
        preview_entry(&archive, Some("wrong"), "nested/second.txt", 4096).unwrap_err(),
        KratError::WrongPassword | KratError::InvalidArchive(_)
    ));
    let err = preview_entry(
        &archive,
        Some("kgb2-aes-test-password"),
        "missing.txt",
        4096,
    )
    .unwrap_err();
    assert!(matches!(err, KratError::InvalidArchive(_)));
    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(feature = "zpaq")]
#[test]
fn zpaq_preview_solid_late_entry_and_truncation() {
    let tmp = temp_dir("zpaq-preview");
    let src = tmp.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.txt"), b"first zpaq member\n".repeat(40)).unwrap();
    fs::write(src.join("b.txt"), b"second zpaq member\n".repeat(80)).unwrap();
    let archive = tmp.join("a.zpaq");
    let options = CreateOptions::new(vec![src.clone()], &archive, Format::Zpaq);
    create_archive(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();

    let text = preview_entry(&archive, None, "src/b.txt", 4096).unwrap();
    assert_eq!(text.kind, "text");
    assert!(text.text.starts_with("second zpaq member\n"));
    assert_eq!(
        text.total_size,
        fs::metadata(src.join("b.txt")).unwrap().len()
    );
    assert!(!text.truncated);

    let cut = preview_entry(&archive, None, "src/b.txt", 1024).unwrap();
    assert!(cut.truncated);
    assert!(cut.text.starts_with("second zpaq member\n"));
    assert_eq!(cut.bytes_shown, 1024);

    let err = preview_entry(&archive, None, "src/missing.txt", 4096).unwrap_err();
    assert!(matches!(err, KratError::InvalidArchive(_)));
    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(feature = "zpaq")]
#[test]
fn zpaq_encrypted_preview_password_errors() {
    let tmp = temp_dir("zpaq-preview-enc");
    let src = tmp.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.txt"), b"first zpaq member\n".repeat(40)).unwrap();
    fs::write(src.join("b.txt"), b"second zpaq member\n".repeat(80)).unwrap();
    let archive = tmp.join("vault.zpaq");
    let mut options = CreateOptions::new(vec![src.clone()], &archive, Format::Zpaq);
    options.password = Some("zpaq-pass".into());
    create_archive(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();

    let text = preview_entry(&archive, Some("zpaq-pass"), "src/b.txt", 4096).unwrap();
    assert!(text.text.starts_with("second zpaq member\n"));
    assert!(matches!(
        preview_entry(&archive, None, "src/b.txt", 4096).unwrap_err(),
        KratError::PasswordRequired
    ));
    assert!(matches!(
        preview_entry(&archive, Some("wrong"), "src/b.txt", 4096).unwrap_err(),
        KratError::WrongPassword | KratError::InvalidArchive(_)
    ));
    let err = preview_entry(&archive, Some("zpaq-pass"), "src/missing.txt", 4096).unwrap_err();
    assert!(matches!(err, KratError::InvalidArchive(_)));
    let _ = fs::remove_dir_all(&tmp);
}
