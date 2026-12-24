use std::fs;
use std::path::PathBuf;

use krat_core::{CancelToken, CreateOptions, Format, KratError, ProgressSink};
use krat_formats::{create_archive, preview_entry};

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

#[test]
fn solid_and_legacy_archives_report_preview_limit() {
    let tmp = temp_dir("solid");
    let src = tmp.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.txt"), b"solid content".repeat(50)).unwrap();
    fs::write(
        src.join("b.txt"),
        b"another file for the solid block\n".repeat(30),
    )
    .unwrap();
    let kgb = tmp.join("a.kgb");
    let options = CreateOptions::new(vec![src.clone()], &kgb, Format::Kgb);
    create_archive(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();
    let err = preview_entry(&kgb, None, "src/a.txt", 4096).unwrap_err();
    assert!(
        matches!(err, KratError::UnsupportedFeature(_)),
        "got {err:?}"
    );

    let seven = tmp.join("a.7z");
    let mut options = CreateOptions::new(vec![src], &seven, Format::SevenZip);
    options.level = Some(0);
    create_archive(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();
    let err = preview_entry(&seven, None, "src/a.txt", 4096).unwrap_err();
    assert!(
        matches!(err, KratError::UnsupportedFeature(_)),
        "got {err:?}"
    );
    let _ = fs::remove_dir_all(&tmp);
}
