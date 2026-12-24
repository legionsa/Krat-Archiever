use std::fs;
use std::path::{Path, PathBuf};

use krat_core::{
    CancelToken, CreateOptions, ExtractOptions, Format, KratError, OpenOptions, Preset,
    ProgressSink,
};
use krat_formats::{
    create_archive, extract_archive, list_archive, open_archive, open_with_password, test_archive,
};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("krat-formats-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_tree(root: &Path) {
    fs::create_dir_all(root.join("docs/nested")).unwrap();
    fs::write(
        root.join("readme.txt"),
        "Krat is a modern archiver.\n".repeat(300),
    )
    .unwrap();
    fs::write(
        root.join("docs/notes.txt"),
        "notes notes notes\n".repeat(200),
    )
    .unwrap();
    fs::write(root.join("docs/nested/empty.bin"), b"").unwrap();
    fs::write(
        root.join("docs/nested/data.bin"),
        (0..30_000u32).map(|i| (i % 251) as u8).collect::<Vec<u8>>(),
    )
    .unwrap();
    fs::create_dir_all(root.join("emptydir")).unwrap();
}

fn options_for(src: &Path, dest: &Path, format: Format, level: u8) -> CreateOptions {
    let mut options = CreateOptions::new(vec![src.to_path_buf()], dest, format);
    options.preset = Preset::from_format(format);
    options.level = Some(level);
    options
}

#[test]
fn zip_roundtrip_list_test_extract_selection() {
    let tmp = temp_dir("zip");
    let src = tmp.join("input");
    make_tree(&src);
    let archive = tmp.join("out.zip");
    let report = create_archive(
        &options_for(&src, &archive, Format::Zip, 1),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(report.format, Format::Zip);
    assert_eq!(report.files, 4);
    assert!(report.bytes_out > 0);

    let info = list_archive(&archive, None).unwrap();
    assert_eq!(info.format, Format::Zip);
    assert!(!info.solid);
    assert_eq!(info.file_count(), 4);
    let names: Vec<&str> = info
        .entries
        .iter()
        .map(|e| e.path.trim_end_matches('/'))
        .collect();
    assert!(names.contains(&"input/readme.txt"));
    assert!(names.contains(&"input/docs/nested/data.bin"));

    let test = test_archive(&archive, None, &ProgressSink::none(), &CancelToken::new()).unwrap();
    assert!(test.ok, "{:?}", test.failures);
    assert_eq!(test.files_checked, 4);

    let out = tmp.join("out");
    let extracted = extract_archive(
        &archive,
        None,
        &ExtractOptions::new(&out),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(extracted.files_extracted, 4);
    assert_eq!(
        fs::read(out.join("input/readme.txt")).unwrap(),
        fs::read(src.join("readme.txt")).unwrap()
    );
    assert!(out.join("input/emptydir").is_dir());

    let mut partial = ExtractOptions::new(tmp.join("partial"));
    partial.selection = Some(vec!["input/docs/notes.txt".into()]);
    let extracted = extract_archive(
        &archive,
        None,
        &partial,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(extracted.files_extracted, 1);
    assert!(tmp.join("partial/input/docs/notes.txt").exists());
    assert!(!tmp.join("partial/input/readme.txt").exists());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn zip_encrypted_roundtrip_and_wrong_password() {
    let tmp = temp_dir("zipenc");
    let src = tmp.join("secret");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.txt"), b"classified payload ".repeat(500)).unwrap();
    let archive = tmp.join("enc.zip");
    let mut options = options_for(&src, &archive, Format::Zip, 1);
    options.password = Some("s3cret-pass".into());
    create_archive(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();

    let info = list_archive(&archive, None).unwrap();
    assert!(info.encrypted);

    let mut reader = open_archive(&archive, OpenOptions::with_password(None)).unwrap();
    let err = reader
        .extract(
            &ExtractOptions::new(tmp.join("nopw")),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(matches!(err, KratError::PasswordRequired), "got {err:?}");

    let mut reader =
        open_archive(&archive, OpenOptions::with_password(Some("wrong".into()))).unwrap();
    let err = reader
        .extract(
            &ExtractOptions::new(tmp.join("bad")),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(
        matches!(err, KratError::WrongPassword | KratError::InvalidArchive(_)),
        "got {err:?}"
    );
    assert!(!tmp.join("bad/secret/a.txt").exists());

    let test = test_archive(
        &archive,
        Some("s3cret-pass".into()),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert!(test.ok);
    let out = tmp.join("good");
    extract_archive(
        &archive,
        Some("s3cret-pass".into()),
        &ExtractOptions::new(&out),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(
        fs::read(out.join("secret/a.txt")).unwrap(),
        b"classified payload ".repeat(500)
    );
    let _ = fs::remove_dir_all(&tmp);
}

fn replace_all(haystack: &mut [u8], needle: &[u8], replacement: &[u8]) {
    assert_eq!(needle.len(), replacement.len());
    let mut i = 0;
    while i + needle.len() <= haystack.len() {
        if &haystack[i..i + needle.len()] == needle {
            haystack[i..i + needle.len()].copy_from_slice(replacement);
            i += needle.len();
        } else {
            i += 1;
        }
    }
}

#[test]
fn zip_slip_is_blocked_before_writing() {
    let tmp = temp_dir("zipslip");
    let archive_path = tmp.join("evil.zip");
    {
        let file = fs::File::create(&archive_path).unwrap();
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zip.start_file("aa/x.txt", options).unwrap();
        use std::io::Write;
        zip.write_all(b"gotcha").unwrap();
        zip.start_file("safe.txt", options).unwrap();
        zip.write_all(b"safe").unwrap();
        zip.finish().unwrap();
    }
    let mut bytes = fs::read(&archive_path).unwrap();
    replace_all(&mut bytes, b"aa/x.txt", b"../x.txt");
    fs::write(&archive_path, &bytes).unwrap();

    ZipArchive::new(fs::File::open(&archive_path).unwrap()).unwrap();
    let info = list_archive(&archive_path, None).unwrap();
    assert!(info.entries.iter().any(|e| e.path == "../x.txt"));

    let out = tmp.join("out");
    let err = extract_archive(
        &archive_path,
        None,
        &ExtractOptions::new(&out),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(matches!(err, KratError::UnsafePath(_)), "got {err:?}");
    assert!(!tmp.join("x.txt").exists());
    assert!(!out.join("x.txt").exists());
    assert!(!out.join("safe.txt").exists());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn sevenz_roundtrip_solid_and_selection() {
    let tmp = temp_dir("7z");
    let src = tmp.join("bundle");
    make_tree(&src);
    let archive = tmp.join("out.7z");
    let report = create_archive(
        &options_for(&src, &archive, Format::SevenZip, 1),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(report.files, 4);

    let info = list_archive(&archive, None).unwrap();
    assert_eq!(info.format, Format::SevenZip);
    assert!(info.solid);
    assert_eq!(info.file_count(), 4);
    assert!(info.entries.iter().any(|e| e.path == "bundle/readme.txt"));

    let test = test_archive(&archive, None, &ProgressSink::none(), &CancelToken::new()).unwrap();
    assert!(test.ok, "{:?}", test.failures);
    assert_eq!(test.files_checked, 4);

    let out = tmp.join("out");
    let extracted = extract_archive(
        &archive,
        None,
        &ExtractOptions::new(&out),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(extracted.files_extracted, 4);
    assert_eq!(
        fs::read(out.join("bundle/readme.txt")).unwrap(),
        fs::read(src.join("readme.txt")).unwrap()
    );
    assert_eq!(
        fs::read(out.join("bundle/docs/nested/data.bin")).unwrap(),
        fs::read(src.join("docs/nested/data.bin")).unwrap()
    );
    assert_eq!(
        fs::metadata(out.join("bundle/docs/nested/empty.bin"))
            .unwrap()
            .len(),
        0
    );
    assert!(out.join("bundle/emptydir").is_dir());

    let mut partial = ExtractOptions::new(tmp.join("partial"));
    partial.selection = Some(vec!["bundle/docs/notes.txt".into()]);
    let extracted = extract_archive(
        &archive,
        None,
        &partial,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(extracted.files_extracted, 1);
    assert_eq!(
        fs::read(tmp.join("partial/bundle/docs/notes.txt")).unwrap(),
        fs::read(src.join("docs/notes.txt")).unwrap()
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn sevenz_encrypted_wrong_password() {
    let tmp = temp_dir("7zenc");
    let src = tmp.join("vault");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("secret.txt"), b"needle in haystack ".repeat(300)).unwrap();
    let archive = tmp.join("vault.7z");
    let mut options = options_for(&src, &archive, Format::SevenZip, 1);
    options.password = Some("open sesame".into());
    create_archive(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();

    let err = list_archive(&archive, None).unwrap_err();
    assert!(matches!(err, KratError::PasswordRequired), "got {err:?}");
    let err = list_archive(&archive, Some("nope".into())).unwrap_err();
    assert!(
        matches!(err, KratError::WrongPassword | KratError::InvalidArchive(_)),
        "got {err:?}"
    );

    let info = list_archive(&archive, Some("open sesame".into())).unwrap();
    assert!(info.encrypted);
    assert!(info.entries.iter().any(|e| e.path == "vault/secret.txt"));

    let mut reader = open_archive(&archive, OpenOptions::with_password(Some("nope".into())));
    if let Ok(ref mut reader) = reader {
        let outcome = reader.extract(
            &ExtractOptions::new(tmp.join("bad")),
            &ProgressSink::none(),
            &CancelToken::new(),
        );
        assert!(outcome.is_err());
        assert!(!tmp.join("bad/vault/secret.txt").exists());
    }

    let test = test_archive(
        &archive,
        Some("open sesame".into()),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert!(test.ok, "{:?}", test.failures);
    let out = tmp.join("good");
    extract_archive(
        &archive,
        Some("open sesame".into()),
        &ExtractOptions::new(&out),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(
        fs::read(out.join("vault/secret.txt")).unwrap(),
        b"needle in haystack ".repeat(300)
    );
    let _ = fs::remove_dir_all(&tmp);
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

fn rar4_stored_archive(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = b"Rar!\x1a\x07\x00".to_vec();
    out.extend_from_slice(&rar4_block(0x73, 0, &[0u8; 6]));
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
        out.extend_from_slice(&rar4_block(0x74, 0x8000, &body));
        out.extend_from_slice(data);
    }
    out.extend_from_slice(&rar4_block(0x7b, 0, &[]));
    out
}

#[test]
fn rar4_stored_fixture_list_test_extract() {
    let tmp = temp_dir("rar4");
    let archive = tmp.join("fixture.rar");
    let nested = b"nested rar content ".repeat(50);
    let bytes = rar4_stored_archive(&[
        ("hello.txt", b"hello from rar4\n".as_slice()),
        ("dir/inner.txt", nested.as_slice()),
    ]);
    fs::write(&archive, &bytes).unwrap();

    let info = list_archive(&archive, None).unwrap();
    assert_eq!(info.format, Format::Rar);
    assert_eq!(info.file_count(), 2);
    let names: Vec<&str> = info.entries.iter().map(|e| e.path.as_str()).collect();
    assert!(names.contains(&"hello.txt"));
    assert!(names.contains(&"dir/inner.txt"));

    let test = test_archive(&archive, None, &ProgressSink::none(), &CancelToken::new()).unwrap();
    assert!(test.ok, "{:?}", test.failures);
    assert_eq!(test.files_checked, 2);

    let out = tmp.join("out");
    let extracted = extract_archive(
        &archive,
        None,
        &ExtractOptions::new(&out),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(extracted.files_extracted, 2);
    assert_eq!(
        fs::read(out.join("hello.txt")).unwrap(),
        b"hello from rar4\n"
    );
    assert_eq!(
        fs::read(out.join("dir/inner.txt")).unwrap(),
        b"nested rar content ".repeat(50)
    );

    let mut partial = ExtractOptions::new(tmp.join("partial"));
    partial.selection = Some(vec!["dir/inner.txt".into()]);
    let extracted = extract_archive(
        &archive,
        None,
        &partial,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(extracted.files_extracted, 1);
    assert!(!tmp.join("partial/hello.txt").exists());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn rar_creation_is_refused_with_clear_error() {
    let tmp = temp_dir("rarcreate");
    let src = tmp.join("a.txt");
    fs::write(&src, b"hello").unwrap();
    let options = CreateOptions::new(vec![src], tmp.join("out.rar"), Format::Rar);
    let err = create_archive(&options, &ProgressSink::none(), &CancelToken::new()).unwrap_err();
    assert!(
        matches!(err, KratError::UnsupportedFeature(_)),
        "got {err:?}"
    );
    assert!(!tmp.join("out.rar").exists());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn kgb_roundtrip_through_unified_api() {
    let tmp = temp_dir("kgb");
    let src = tmp.join("logs");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("app.log"), "INFO ok\n".repeat(1000)).unwrap();
    let archive = tmp.join("logs.kgb");
    let report = create_archive(
        &options_for(&src, &archive, Format::Kgb, 0),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(report.format, Format::Kgb);
    let info = list_archive(&archive, None).unwrap();
    assert_eq!(info.format, Format::Kgb);
    assert!(info.solid);
    let test = test_archive(&archive, None, &ProgressSink::none(), &CancelToken::new()).unwrap();
    assert!(test.ok);
    let out = tmp.join("out");
    let extracted = extract_archive(
        &archive,
        None,
        &ExtractOptions::new(&out),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(extracted.files_extracted, 1);
    assert_eq!(
        fs::read(out.join("logs/app.log")).unwrap(),
        b"INFO ok\n".repeat(1000)
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cancelled_extract_writes_nothing() {
    let tmp = temp_dir("cancelx");
    let src = tmp.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.txt"), b"cancelled data ".repeat(1000)).unwrap();
    let archive = tmp.join("x.zip");
    create_archive(
        &options_for(&src, &archive, Format::Zip, 1),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    let cancel = CancelToken::new();
    cancel.cancel();
    let err = extract_archive(
        &archive,
        None,
        &ExtractOptions::new(tmp.join("out")),
        &ProgressSink::none(),
        &cancel,
    )
    .unwrap_err();
    assert!(matches!(err, KratError::Cancelled));
    assert!(!tmp.join("out/src/a.txt").exists());
    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(feature = "zpaq")]
#[test]
fn zpaq_roundtrip() {
    let tmp = temp_dir("zpaq");
    let src = tmp.join("extreme");
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::write(
        src.join("a.txt"),
        "zpaq context mixing test line\n".repeat(400),
    )
    .unwrap();
    fs::write(
        src.join("sub/b.txt"),
        "another file for the archive\n".repeat(200),
    )
    .unwrap();
    let archive = tmp.join("out.zpaq");
    let report = create_archive(
        &options_for(&src, &archive, Format::Zpaq, 1),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(report.format, Format::Zpaq);
    assert!(report.bytes_out > 0);

    let info = list_archive(&archive, None).unwrap();
    assert_eq!(info.format, Format::Zpaq);
    let names: Vec<&str> = info.entries.iter().map(|e| e.path.as_str()).collect();
    assert!(
        names.iter().any(|n| n.ends_with("a.txt")),
        "names: {names:?}"
    );
    assert!(
        names.iter().any(|n| n.ends_with("sub/b.txt")),
        "names: {names:?}"
    );

    let test = test_archive(&archive, None, &ProgressSink::none(), &CancelToken::new()).unwrap();
    assert!(test.ok, "{:?}", test.failures);

    let out = tmp.join("out");
    let extracted = extract_archive(
        &archive,
        None,
        &ExtractOptions::new(&out),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(extracted.files_extracted, 2);
    assert_eq!(
        fs::read(out.join("extreme/a.txt")).unwrap(),
        "zpaq context mixing test line\n".repeat(400).as_bytes()
    );
    assert_eq!(
        fs::read(out.join("extreme/sub/b.txt")).unwrap(),
        "another file for the archive\n".repeat(200).as_bytes()
    );

    let target_name = "extreme/a.txt";
    let mut partial = ExtractOptions::new(tmp.join("partial"));
    partial.selection = Some(vec![target_name.into()]);
    let extracted = extract_archive(
        &archive,
        None,
        &partial,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(extracted.files_extracted, 1);
    assert!(tmp.join("partial/extreme/a.txt").exists());
    assert!(!tmp.join("partial/extreme/sub/b.txt").exists());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn open_with_password_convenience() {
    let tmp = temp_dir("open");
    let src = tmp.join("f.txt");
    fs::write(&src, b"hi").unwrap();
    let archive = tmp.join("f.zip");
    create_archive(
        &options_for(&src, &archive, Format::Zip, 1),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    let reader = open_with_password(&archive, None).unwrap();
    assert_eq!(reader.info().format, Format::Zip);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn create_dispatches_all_formats_via_sniff() {
    let tmp = temp_dir("sniff");
    let src = tmp.join("x.txt");
    fs::write(&src, b"sniff me").unwrap();
    for (format, ext) in [
        (Format::Zip, "zip"),
        (Format::SevenZip, "7z"),
        (Format::Kgb, "kgb"),
    ] {
        let archive = tmp.join(format!("a.{ext}"));
        create_archive(
            &options_for(&src, &archive, format, 0),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
        let detection = krat_core::sniff(&archive).unwrap();
        assert_eq!(detection.format, format);
        let reader = open_archive(&archive, OpenOptions::default()).unwrap();
        assert_eq!(reader.info().format, format);
    }
    let _ = fs::remove_dir_all(&tmp);
}
