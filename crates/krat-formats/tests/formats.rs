use std::fs;
use std::path::{Path, PathBuf};

use krat_core::{
    CancelToken, ConflictPolicy, CreateOptions, ExtractOptions, Format, KratError, OpenOptions,
    Preset, ProgressSink,
};
use krat_formats::{
    create_archive, extract_archive, list_archive, open_archive, open_with_password, preview_entry,
    split_archive, test_archive, update_archive, SplitOptions, UpdateOptions,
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

#[cfg(unix)]
fn rar4_typed_archive(entries: &[(&str, &[u8], u8, u32)]) -> Vec<u8> {
    let mut out = b"Rar!\x1a\x07\x00".to_vec();
    out.extend_from_slice(&rar4_block(0x73, 0, &[0u8; 6]));
    for (name, data, host_os, attr) in entries {
        let name_bytes = name.as_bytes();
        let mut body = Vec::new();
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.push(*host_os);
        body.extend_from_slice(&crc32fast::hash(data).to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.push(20);
        body.push(0x30);
        body.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        body.extend_from_slice(&attr.to_le_bytes());
        body.extend_from_slice(name_bytes);
        out.extend_from_slice(&rar4_block(0x74, 0x8000, &body));
        out.extend_from_slice(data);
    }
    out.extend_from_slice(&rar4_block(0x7b, 0, &[]));
    out
}

#[cfg(unix)]
#[test]
fn rar_link_members_require_allow_symlinks_and_stay_relative() {
    let tmp = temp_dir("rar-link");
    let archive = tmp.join("links.rar");
    let bytes = rar4_typed_archive(&[
        ("inside.txt", b"regular file\n", 3, 0o100644),
        ("safe-link", b"inside.txt", 3, 0o120777),
    ]);
    fs::write(&archive, &bytes).unwrap();

    let info = list_archive(&archive, None).unwrap();
    let link = info.entries.iter().find(|e| e.path == "safe-link").unwrap();
    assert!(link.is_symlink);

    let err = extract_archive(
        &archive,
        None,
        &ExtractOptions::new(tmp.join("denied")),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(matches!(err, KratError::UnsafePath(_)), "got {err:?}");
    assert!(!tmp.join("denied/safe-link").exists());

    let mut options = ExtractOptions::new(tmp.join("allowed"));
    options.limits.allow_symlinks = true;
    let report = extract_archive(
        &archive,
        None,
        &options,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(report.files_extracted, 2);
    let link_path = tmp.join("allowed/safe-link");
    let meta = fs::symlink_metadata(&link_path).unwrap();
    assert!(meta.file_type().is_symlink());
    assert_eq!(fs::read_link(&link_path).unwrap(), Path::new("inside.txt"));
    assert_eq!(fs::read(link_path).unwrap(), b"regular file\n");

    let escape = rar4_typed_archive(&[("escape", b"../../outside.txt", 3, 0o120777)]);
    let escape_archive = tmp.join("escape.rar");
    fs::write(&escape_archive, escape).unwrap();
    let mut escape_options = ExtractOptions::new(tmp.join("escape-out"));
    escape_options.limits.allow_symlinks = true;
    let err = extract_archive(
        &escape_archive,
        None,
        &escape_options,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(matches!(err, KratError::UnsafePath(_)), "got {err:?}");
    assert!(fs::symlink_metadata(tmp.join("escape-out/escape")).is_err());
    let _ = fs::remove_dir_all(&tmp);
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

    let preview = preview_entry(&archive, None, "hello.txt", 4096).unwrap();
    assert_eq!(preview.kind, "text");
    assert_eq!(preview.text, "hello from rar4\n");
    assert_eq!(preview.total_size, 16);
    let err = preview_entry(&archive, None, "missing.txt", 4096).unwrap_err();
    assert!(matches!(err, KratError::InvalidArchive(_)), "got {err:?}");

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

#[cfg(feature = "zpaq")]
#[test]
fn zpaq_encrypted_roundtrip_and_split_extract() {
    let tmp = temp_dir("zpaq-enc");
    let src = tmp.join("vault");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        src.join("secret.txt"),
        b"zpaq classified payload\n".repeat(80),
    )
    .unwrap();
    let archive = tmp.join("vault.zpaq");
    let mut options = options_for(&src, &archive, Format::Zpaq, 1);
    options.password = Some("zpaq-pass".into());
    create_archive(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();

    // The signature is encrypted too; `.zpaq` name detection routes to libzpaq
    // and missing/wrong passwords map to clean errors.
    let err = list_archive(&archive, None).unwrap_err();
    assert!(matches!(err, KratError::PasswordRequired), "got {err:?}");
    let err = list_archive(&archive, Some("bad".into())).unwrap_err();
    assert!(
        matches!(err, KratError::WrongPassword | KratError::InvalidArchive(_)),
        "got {err:?}"
    );
    let info = list_archive(&archive, Some("zpaq-pass".into())).unwrap();
    assert!(info.encrypted);
    assert!(info.entries.iter().any(|e| e.path == "vault/secret.txt"));

    let out = tmp.join("out");
    extract_archive(
        &archive,
        Some("zpaq-pass".into()),
        &ExtractOptions::new(&out),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(
        fs::read(out.join("vault/secret.txt")).unwrap(),
        b"zpaq classified payload\n".repeat(80)
    );

    // Split parts of an encrypted ZPAQ archive open through `.001` with the key.
    let parts = split_archive(
        &archive,
        &SplitOptions {
            parts: Some(2),
            ..SplitOptions::default()
        },
    )
    .unwrap();
    assert_eq!(parts.len(), 2);
    let first = &parts[0];
    let split_info = list_archive(first, Some("zpaq-pass".into())).unwrap();
    assert!(split_info.format_label.contains("split"));
    let split_out = tmp.join("split-out");
    extract_archive(
        first,
        Some("zpaq-pass".into()),
        &ExtractOptions::new(&split_out),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(
        fs::read(split_out.join("vault/secret.txt")).unwrap(),
        b"zpaq classified payload\n".repeat(80)
    );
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

fn write_files(root: &Path, names: &[&str]) {
    for name in names {
        let p = root.join(name);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&p, format!("content of {name}\n").repeat(50)).unwrap();
    }
}

#[test]
fn zip_parallel_roundtrip_multi_file() {
    let tmp = temp_dir("zip-parallel");
    let src = tmp.join("input");
    fs::create_dir_all(&src).unwrap();
    write_files(&src, &["a.txt", "sub/b.txt", "sub/c/d.txt", "e.bin"]);
    let archive = tmp.join("out.zip");
    let mut options = options_for(&src, &archive, Format::Zip, 6);
    options.password = None;
    let report = create_archive(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();
    assert!(report.bytes_out > 0);
    assert!(report.files > 0);

    let dest = tmp.join("out");
    let mut ex = ExtractOptions::new(&dest);
    ex.conflict = ConflictPolicy::Overwrite;
    let rep = extract_archive(
        &archive,
        None,
        &ex,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(rep.files_extracted, 4);
    for name in ["a.txt", "sub/b.txt", "sub/c/d.txt", "e.bin"] {
        assert!(dest.join(format!("input/{name}")).exists());
    }
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn extract_conflict_skip_rename_overwrite_zip() {
    let tmp = temp_dir("conflict-zip");
    let dup = tmp.join("dup.txt");
    fs::write(&dup, b"first").unwrap();
    let archive = tmp.join("a.zip");
    create_archive(
        &options_for(&dup, &archive, Format::Zip, 1),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();

    // Pre-create an existing file with different content.
    let dest = tmp.join("dest");
    fs::create_dir_all(&dest).unwrap();
    fs::write(dest.join("dup.txt"), b"existing").unwrap();

    // Skip: existing file is not overwritten.
    let mut ex = ExtractOptions::new(&dest);
    ex.conflict = ConflictPolicy::Skip;
    let rep = extract_archive(
        &archive,
        None,
        &ex,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(dest.join("dup.txt")).unwrap(),
        "existing"
    );
    assert!(rep.entries_skipped > 0);

    // Rename: existing file kept, new one written as dup (1).txt.
    let mut ex = ExtractOptions::new(&dest);
    ex.conflict = ConflictPolicy::Rename;
    extract_archive(
        &archive,
        None,
        &ex,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert!(dest.join("dup.txt").exists());
    assert!(dest.join("dup (1).txt").exists());

    // Overwrite: existing file replaced.
    let mut ex = ExtractOptions::new(&dest);
    ex.conflict = ConflictPolicy::Overwrite;
    extract_archive(
        &archive,
        None,
        &ex,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(fs::read_to_string(dest.join("dup.txt")).unwrap(), "first");
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn update_zip_add_replace_and_preserves_old() {
    let tmp = temp_dir("update-zip");
    let keep = tmp.join("keep.txt");
    let replace = tmp.join("replace.txt");
    fs::write(&keep, b"keep me\n").unwrap();
    fs::write(&replace, b"v1\n").unwrap();
    let archive = tmp.join("a.zip");
    create_archive(
        &options_for(&keep, &archive, Format::Zip, 1),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    // append replace.txt into the same archive (rewrite path for second create is not append;
    // instead build a single archive with both entries)
    let _ = fs::remove_file(&archive);
    create_archive(
        &CreateOptions::new(vec![keep.clone(), replace.clone()], &archive, Format::Zip),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();

    // Add a new file and replace replace.txt (same archive path, different content).
    let add = tmp.join("add");
    fs::create_dir_all(&add).unwrap();
    fs::write(add.join("new.txt"), b"new\n").unwrap();
    fs::write(add.join("replace.txt"), b"v2\n").unwrap();

    let opts = UpdateOptions {
        level: Some(1),
        ..UpdateOptions::default()
    };
    let report = update_archive(
        &archive,
        &[add.join("new.txt"), add.join("replace.txt")],
        &opts,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(report.files, 2);
    assert_eq!(report.format, Format::Zip);

    // Old keep.txt preserved, replace.txt replaced with v2, new.txt added.
    let dest = tmp.join("dest");
    let ex = ExtractOptions::new(&dest);
    let rep = extract_archive(
        &archive,
        None,
        &ex,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(rep.files_extracted, 3);
    assert_eq!(
        fs::read_to_string(dest.join("keep.txt")).unwrap(),
        "keep me\n"
    );
    assert_eq!(
        fs::read_to_string(dest.join("replace.txt")).unwrap(),
        "v2\n"
    );
    assert_eq!(fs::read_to_string(dest.join("new.txt")).unwrap(), "new\n");
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn update_7z_rewrite_add_replace() {
    let tmp = temp_dir("update-7z");
    let keep = tmp.join("keep.txt");
    fs::write(&keep, b"keep me\n").unwrap();
    let archive = tmp.join("a.7z");
    create_archive(
        &options_for(&keep, &archive, Format::SevenZip, 1),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();

    let add = tmp.join("add");
    fs::create_dir_all(&add).unwrap();
    fs::write(add.join("new.txt"), b"new\n").unwrap();
    fs::write(add.join("keep.txt"), b"updated\n").unwrap();

    let opts = UpdateOptions {
        level: Some(1),
        ..UpdateOptions::default()
    };
    let report = update_archive(
        &archive,
        &[add.join("new.txt"), add.join("keep.txt")],
        &opts,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(report.files, 2);
    assert_eq!(report.format, Format::SevenZip);

    let dest = tmp.join("dest");
    let ex = ExtractOptions::new(&dest);
    let rep = extract_archive(
        &archive,
        None,
        &ex,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(rep.files_extracted, 2);
    assert_eq!(
        fs::read_to_string(dest.join("keep.txt")).unwrap(),
        "updated\n"
    );
    assert_eq!(fs::read_to_string(dest.join("new.txt")).unwrap(), "new\n");
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn update_preserves_original_on_error() {
    let tmp = temp_dir("update-atomic");
    let archive = tmp.join("a.zip");
    fs::write(&archive, b"PK\x03\x04 existing zip placeholder").unwrap();

    let opts = UpdateOptions::default();
    // nonexistent source -> error, original untouched.
    let err = update_archive(
        &archive,
        &[tmp.join("does-not-exist.txt")],
        &opts,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(archive.exists());
    assert!(!matches!(err, KratError::Cancelled));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn update_rejects_rar_and_legacy_kgb() {
    let tmp = temp_dir("update-reject");
    let archive = tmp.join("a.rar");
    fs::write(&archive, b"Rar!\x1a\x07\x00").unwrap();
    let opts = UpdateOptions::default();
    let err = update_archive(
        &archive,
        &[tmp.join("x.txt")],
        &opts,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(
        matches!(err, KratError::UnsupportedFeature(_)),
        "got {err:?}"
    );

    // Legacy KGB2 (encrypted) -> UnsupportedFeature.
    let archive2 = tmp.join("b.kgb");
    let entries = [("a.txt", 3u64, 0x20u32)];
    let mut bytes = crate_legacy_kgb2_header(&entries, 6, 3, true);
    bytes.extend_from_slice(b"xyz");
    fs::write(&archive2, &bytes).unwrap();
    let err = update_archive(
        &archive2,
        &[tmp.join("x.txt")],
        &opts,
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

fn crate_legacy_kgb2_header(
    entries: &[(&str, u64, u32)],
    algo: u8,
    mode: u8,
    encrypted: bool,
) -> Vec<u8> {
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
