use std::fs;
use std::path::{Path, PathBuf};

use krat_core::{CancelToken, CreateOptions, ExtractOptions, Format, Preset, ProgressSink};
use krat_formats::{
    convert_archive, create_archive, create_archive_volumes, delete_entries, extract_archive,
    list_archive, rename_entry, ConvertOptions, EditOptions,
};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("krat-edit-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_tree(root: &Path) {
    fs::create_dir_all(root.join("docs/nested")).unwrap();
    fs::write(root.join("readme.txt"), "hello krat\n".repeat(100)).unwrap();
    fs::write(root.join("docs/notes.txt"), "notes\n".repeat(80)).unwrap();
    fs::write(
        root.join("docs/nested/data.bin"),
        (0..4096u32).map(|i| i as u8).collect::<Vec<u8>>(),
    )
    .unwrap();
}

fn create(src: &Path, dest: &Path, format: Format) {
    let mut options = CreateOptions::new(vec![src.to_path_buf()], dest, format);
    options.preset = Preset::from_format(format);
    options.level = Some(1);
    create_archive(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();
}

fn extract_names(archive: &Path, tag: &str) -> Vec<String> {
    let out = temp_dir(tag);
    let options = ExtractOptions::new(&out);
    extract_archive(
        archive,
        None,
        &options,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    let mut names = Vec::new();
    let mut stack = vec![out.clone()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                names.push(
                    path.strip_prefix(&out)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
        }
    }
    names.sort();
    let _ = fs::remove_dir_all(&out);
    names
}

#[test]
fn delete_and_rename_zip_7z_kgb() {
    for (format, ext) in [
        (Format::Zip, "zip"),
        (Format::SevenZip, "7z"),
        (Format::Kgb, "kgb"),
    ] {
        let tmp = temp_dir(&format!("{ext}-edit"));
        let src = tmp.join("input");
        make_tree(&src);
        let archive = tmp.join(format!("out.{ext}"));
        create(&src, &archive, format);

        let options = EditOptions::default();
        delete_entries(
            &archive,
            &["input/readme.txt".to_string()],
            &options,
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
        let names = extract_names(&archive, &format!("{ext}-del"));
        assert!(
            !names.contains(&"input/readme.txt".to_string()),
            "{names:?}"
        );
        assert!(
            names.contains(&"input/docs/notes.txt".to_string()),
            "{names:?}"
        );

        rename_entry(
            &archive,
            "input/docs/notes.txt",
            "input/docs/renamed.txt",
            &options,
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
        let names = extract_names(&archive, &format!("{ext}-ren"));
        assert!(
            names.contains(&"input/docs/renamed.txt".to_string()),
            "{names:?}"
        );
        assert!(
            !names.contains(&"input/docs/notes.txt".to_string()),
            "{names:?}"
        );

        rename_entry(
            &archive,
            "input/docs",
            "input/documents",
            &options,
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
        let names = extract_names(&archive, &format!("{ext}-dirren"));
        assert!(
            names.contains(&"input/documents/renamed.txt".to_string()),
            "{names:?}"
        );
        assert!(
            names.contains(&"input/documents/nested/data.bin".to_string()),
            "{names:?}"
        );

        // Missing entry and collision errors are clean.
        let err = delete_entries(
            &archive,
            &["input/missing.txt".to_string()],
            &options,
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("not found"), "{err}");
        let err = rename_entry(
            &archive,
            "input/documents/renamed.txt",
            "input/documents/renamed.txt",
            &options,
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
        let _ = fs::remove_dir_all(&tmp);
    }
}

#[test]
fn convert_archive_repacks_and_roundtrips() {
    let tmp = temp_dir("convert");
    let src = tmp.join("input");
    make_tree(&src);
    let zip = tmp.join("source.zip");
    create(&src, &zip, Format::Zip);
    let kgb = tmp.join("converted.kgb");
    let options = ConvertOptions {
        source_password: None,
        dest_password: None,
        format: None,
        preset: None,
        level: Some(1),
        allow_symlinks: false,
        limits: krat_core::SecurityLimits::default(),
    };
    let report = convert_archive(
        &zip,
        &kgb,
        &options,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(report.format, Format::Kgb);
    let info = list_archive(&kgb, None).unwrap();
    assert_eq!(info.format, Format::Kgb);
    assert_eq!(info.file_count(), 3);
    let names = extract_names(&kgb, "convert-out");
    assert_eq!(
        names,
        vec![
            "input/docs/nested/data.bin",
            "input/docs/notes.txt",
            "input/readme.txt"
        ]
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn create_archive_volumes_splits_and_opens_first_part() {
    let tmp = temp_dir("volumes");
    let src = tmp.join("input");
    make_tree(&src);
    let archive = tmp.join("volumes.zip");
    let mut options = CreateOptions::new(vec![src], &archive, Format::Zip);
    options.preset = Preset::Compatible;
    options.level = Some(0);
    let parts =
        create_archive_volumes(&options, 512, &ProgressSink::none(), &CancelToken::new()).unwrap();
    assert!(parts.len() >= 2, "{parts:?}");
    assert!(parts[0].to_string_lossy().ends_with(".zip.001"));
    assert!(parts.iter().all(|p| p.exists()));
    assert!(!archive.exists());
    let info = list_archive(&parts[0], None).unwrap();
    assert_eq!(info.format, Format::Zip);
    assert_eq!(info.file_count(), 3);
    let _ = fs::remove_dir_all(&tmp);
}
