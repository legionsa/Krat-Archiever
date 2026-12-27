use std::fs;
use std::path::{Path, PathBuf};

use krat_core::{CancelToken, CreateOptions, ExtractOptions, Format, KratError, ProgressSink};
use krat_paq6::v3::{create_kgb_v3, KgbV3Options, KGB_MAGIC_V3};
use krat_paq6::{
    create_kgb, encode_header_with_profile, CmEncoder, KgbEntry, KgbEntryKind, KgbReader,
};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("krat-paq6-v3-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_tree(root: &Path) {
    fs::create_dir_all(root.join("docs/nested")).unwrap();
    fs::write(root.join("readme.txt"), b"a small file\n").unwrap();
    fs::write(
        root.join("docs/notes.txt"),
        b"krat-krat-krat-krat-krat-krat-krat-krat-krat-krat-\n".repeat(500),
    )
    .unwrap();
    fs::write(root.join("docs/nested/empty.bin"), b"").unwrap();
    fs::write(
        root.join("docs/nested/data.bin"),
        (0..40_000u32).map(|i| (i % 251) as u8).collect::<Vec<u8>>(),
    )
    .unwrap();
    fs::write(root.join("docs/nested/blockspan.bin"), b"X".repeat(10_000)).unwrap();
    fs::create_dir_all(root.join("emptydir")).unwrap();
}

fn read_tree(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, Vec<u8>)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let name = format!("{}{}", prefix, entry.file_name().to_string_lossy());
            if path.is_dir() {
                walk(&path, &format!("{name}/"), out);
            } else {
                out.push((name, fs::read(&path).unwrap()));
            }
        }
    }
    walk(root, "", &mut out);
    out
}

fn expected_tree(src: &Path) -> Vec<(String, Vec<u8>)> {
    read_tree(src)
        .into_iter()
        .map(|(name, data)| (format!("input-folder/{name}"), data))
        .collect()
}

fn options_for(dest: &Path, src: &Path) -> CreateOptions {
    let mut options = CreateOptions::new(vec![src.to_path_buf()], dest, Format::Kgb);
    options.level = Some(1);
    options
}

#[test]
fn v3_magic_is_written_by_default() {
    let tmp = temp_dir("magic");
    let src = tmp.join("input-folder");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("file.txt"), b"hello v3\n").unwrap();
    let archive_path = tmp.join("bundle.kgb");
    let report = create_kgb(
        &options_for(&archive_path, &src),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert!(report.bytes_out > 0);
    let head = fs::read(&archive_path).unwrap();
    assert_eq!(&head[..8], KGB_MAGIC_V3);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn v3_multi_block_roundtrip() {
    let tmp = temp_dir("v3-multiblock");
    let src = tmp.join("input-folder");
    make_tree(&src);
    let archive_path = tmp.join("bundle.kgb");

    let options = KgbV3Options {
        block_size_log: 12,
        recovery_blocks: 2,
        level: 1,
        ..KgbV3Options::default()
    };
    let report = create_kgb_v3(
        &options_for(&archive_path, &src),
        &options,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    let expected: Vec<(String, Vec<u8>)> = expected_tree(&src);
    assert!(report.bytes_out > 0);

    let head = fs::read(&archive_path).unwrap();
    eprintln!("DBG archive head: {:02x?}", &head[..600]);
    assert_eq!(&head[..8], KGB_MAGIC_V3);

    let mut reader = KgbReader::open(&archive_path, None).unwrap();
    assert!(!reader.header().encrypted);
    let info = reader.info();
    assert_eq!(info.format, Format::Kgb);
    assert_eq!(info.file_count(), 5);
    assert!(!info.encrypted);

    let test = reader
        .test(&ProgressSink::none(), &CancelToken::new())
        .unwrap();
    assert!(test.ok);
    assert_eq!(test.files_checked, 5);

    let out = tmp.join("out");
    let extract = reader
        .extract(
            &ExtractOptions::new(&out),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(extract.files_extracted, 5);
    assert_eq!(
        extract.bytes_written,
        expected.iter().map(|(_, d)| d.len() as u64).sum::<u64>()
    );

    let got: Vec<(String, Vec<u8>)> = read_tree(&out);
    assert_eq!(got.len(), expected.len());
    for (name, data) in &expected {
        let found = got.iter().find(|(n, _)| n == name).unwrap();
        assert_eq!(&found.1, data, "content mismatch for '{name}'");
    }
    assert!(out.join("input-folder/emptydir").is_dir());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn v3_deterministic_output() {
    let tmp = temp_dir("v3-determinism");
    let src = tmp.join("input-folder");
    make_tree(&src);

    let make_archive = |tag: &str| {
        let archive_path = tmp.join(format!("{tag}.kgb"));
        let options = KgbV3Options {
            block_size_log: 12,
            level: 3,
            ..KgbV3Options::default()
        };
        create_kgb_v3(
            &options_for(&archive_path, &src),
            &options,
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
        fs::read(&archive_path).unwrap()
    };

    let a = make_archive("a");
    let b = make_archive("b");
    assert_eq!(
        a, b,
        "parallel block compression must be byte-deterministic"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn v3_corruption_recovery_via_parity() {
    let tmp = temp_dir("v3-recovery");
    let src = tmp.join("input-folder");
    make_tree(&src);
    let archive_path = tmp.join("bundle.kgb");

    let options = KgbV3Options {
        block_size_log: 12,
        recovery_blocks: 2,
        ..KgbV3Options::default()
    };
    create_kgb_v3(
        &options_for(&archive_path, &src),
        &options,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    let expected = expected_tree(&src);

    // Flip bytes inside block 0's stored data (header + index are well below offset 1000
    // for this small entry set, so offset 1000 lands in block 0's payload).
    let mut bytes = fs::read(&archive_path).unwrap();
    bytes[1000] ^= 0x55;
    bytes[1001] ^= 0xAA;
    fs::write(&archive_path, &bytes).unwrap();

    // With recovery blocks, extraction must reconstruct and verify.
    let mut reader = KgbReader::open(&archive_path, None).unwrap();
    let test = reader
        .test(&ProgressSink::none(), &CancelToken::new())
        .unwrap();
    assert!(
        test.ok,
        "recovered archive should still verify: {:?}",
        test.failures
    );

    let out = tmp.join("out");
    let extract = reader
        .extract(
            &ExtractOptions::new(&out),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(extract.files_extracted, 5);
    let got: Vec<(String, Vec<u8>)> = read_tree(&out);
    assert_eq!(got.len(), expected.len());
    for (name, data) in &expected {
        let found = got.iter().find(|(n, _)| n == name).unwrap();
        assert_eq!(&found.1, data, "recovered content mismatch for '{name}'");
    }

    // Without any recovery blocks the same corruption must be reported as an error.
    let archive_path2 = tmp.join("bundle2.kgb");
    let options2 = KgbV3Options {
        block_size_log: 12,
        recovery_blocks: 0,
        ..KgbV3Options::default()
    };
    create_kgb_v3(
        &options_for(&archive_path2, &src),
        &options2,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    let mut bytes2 = fs::read(&archive_path2).unwrap();
    bytes2[1000] ^= 0x55;
    fs::write(&archive_path2, &bytes2).unwrap();
    let mut reader2 = KgbReader::open(&archive_path2, None).unwrap();
    let err = reader2
        .extract(
            &ExtractOptions::new(tmp.join("out2")),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(
        matches!(err, KratError::InvalidArchive(_)),
        "expected InvalidArchive, got {err:?}"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn v3_encrypted_roundtrip_and_wrong_password() {
    let tmp = temp_dir("v3-encrypted");
    let src = tmp.join("input-folder");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("secret.txt"), b"top secret payload ".repeat(500)).unwrap();
    let archive_path = tmp.join("secret.kgb");

    let mut options = options_for(&archive_path, &src);
    options.password = Some("correct horse battery staple".into());
    let v3 = KgbV3Options {
        block_size_log: 12,
        recovery_blocks: 1,
        ..KgbV3Options::default()
    };
    create_kgb_v3(&options, &v3, &ProgressSink::none(), &CancelToken::new()).unwrap();

    let head = fs::read(&archive_path).unwrap();
    assert_eq!(&head[..8], KGB_MAGIC_V3);

    let mut no_pw = KgbReader::open(&archive_path, None).unwrap();
    assert!(no_pw.header().encrypted);
    let err = no_pw
        .extract(
            &ExtractOptions::new(tmp.join("bad-out")),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(matches!(err, KratError::PasswordRequired), "got {err:?}");

    let mut wrong = KgbReader::open(&archive_path, Some("wrong password".into())).unwrap();
    let err = wrong
        .extract(
            &ExtractOptions::new(tmp.join("wrong-out")),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(matches!(err, KratError::WrongPassword), "got {err:?}");

    let mut reader =
        KgbReader::open(&archive_path, Some("correct horse battery staple".into())).unwrap();
    assert!(
        reader
            .test(&ProgressSink::none(), &CancelToken::new())
            .unwrap()
            .ok
    );
    let out = tmp.join("out");
    let report = reader
        .extract(
            &ExtractOptions::new(&out),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(report.files_extracted, 1);
    assert_eq!(
        fs::read(out.join("input-folder/secret.txt")).unwrap(),
        b"top secret payload ".repeat(500)
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn v3_encrypted_corruption_recovery() {
    let tmp = temp_dir("v3-encrypted-recovery");
    let src = tmp.join("input-folder");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        src.join("data.bin"),
        (0..20_000u32).map(|i| i as u8).collect::<Vec<_>>(),
    )
    .unwrap();
    let archive_path = tmp.join("secret.kgb");

    let mut options = options_for(&archive_path, &src);
    options.password = Some("correct horse battery staple".into());
    let v3 = KgbV3Options {
        block_size_log: 12,
        recovery_blocks: 2,
        ..KgbV3Options::default()
    };
    create_kgb_v3(&options, &v3, &ProgressSink::none(), &CancelToken::new()).unwrap();

    let mut bytes = fs::read(&archive_path).unwrap();
    bytes[1000] ^= 0x55;
    fs::write(&archive_path, &bytes).unwrap();

    let mut reader =
        KgbReader::open(&archive_path, Some("correct horse battery staple".into())).unwrap();
    let test = reader
        .test(&ProgressSink::none(), &CancelToken::new())
        .unwrap();
    assert!(test.ok);
    let out = tmp.join("out");
    let report = reader
        .extract(
            &ExtractOptions::new(&out),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(report.files_extracted, 1);
    assert_eq!(
        fs::read(out.join("input-folder/data.bin")).unwrap(),
        (0..20_000u32).map(|i| i as u8).collect::<Vec<_>>()
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn v2_archive_still_readable() {
    let dir = temp_dir("v2-compat");
    let archive = dir.join("v2.kgb");
    let payload = b"v2 compatibility payload\n".repeat(1200);
    let entries = [KgbEntry {
        path: "compat.txt".into(),
        kind: KgbEntryKind::File,
        size: payload.len() as u64,
        crc32: crc32fast::hash(&payload),
        mtime: 0,
        target: None,
    }];
    let header = encode_header_with_profile(3, false, None, None, &entries, 1).unwrap();
    assert_eq!(&header[..8], krat_paq6::KGB_MAGIC_V2);
    let mut encoder = CmEncoder::new_profile(Vec::new(), 3, 1).unwrap();
    encoder.compress(&payload).unwrap();
    let body = encoder.finish().unwrap();
    fs::write(&archive, [header.as_slice(), body.as_slice()].concat()).unwrap();
    let mut reader = KgbReader::open(&archive, None).unwrap();
    let out = dir.join("out");
    reader
        .extract(
            &ExtractOptions::new(&out),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(fs::read(out.join("compat.txt")).unwrap(), payload);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn v3_vs_v2_roundtrip_and_size() {
    let tmp = temp_dir("v3-vs-v2");
    let src = tmp.join("input-folder");
    fs::create_dir_all(&src).unwrap();
    let data =
        b"the quick brown fox jumps over the lazy dog. deterministic compressible content.\n"
            .repeat(2000);
    fs::write(src.join("sample.txt"), &data).unwrap();

    let v3_path = tmp.join("a.kgb");
    let options = options_for(&v3_path, &src);
    create_kgb(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();

    // Manually written v2 archive over the same solid stream.
    let v2_path = tmp.join("b.kgb");
    let entries = [KgbEntry {
        path: "input-folder/sample.txt".into(),
        kind: KgbEntryKind::File,
        size: data.len() as u64,
        crc32: crc32fast::hash(&data),
        mtime: 0,
        target: None,
    }];
    let header = encode_header_with_profile(1, false, None, None, &entries, 1).unwrap();
    let mut encoder = CmEncoder::new_profile(Vec::new(), 1, 1).unwrap();
    encoder.compress(&data).unwrap();
    let body = encoder.finish().unwrap();
    fs::write(&v2_path, [header.as_slice(), body.as_slice()].concat()).unwrap();

    let v3_size = fs::metadata(&v3_path).unwrap().len();
    let v2_size = fs::metadata(&v2_path).unwrap().len();

    // v3 roundtrip
    let mut reader = KgbReader::open(&v3_path, None).unwrap();
    let out = tmp.join("out3");
    reader
        .extract(
            &ExtractOptions::new(&out),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(fs::read(out.join("input-folder/sample.txt")).unwrap(), data);

    // v2 roundtrip
    let mut reader2 = KgbReader::open(&v2_path, None).unwrap();
    let out2 = tmp.join("out2");
    reader2
        .extract(
            &ExtractOptions::new(&out2),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(
        fs::read(out2.join("input-folder/sample.txt")).unwrap(),
        data
    );

    eprintln!(
        "v3 vs v2 size: v3={} v2={} (input={})",
        v3_size,
        v2_size,
        data.len()
    );
    let _ = fs::remove_dir_all(&tmp);
}
