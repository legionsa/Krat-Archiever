use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("krat-cli-it-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn krat() -> Command {
    Command::new(env!("CARGO_BIN_EXE_krat"))
}

fn run_json(args: &[&str]) -> serde_json::Value {
    let output = krat().args(args).output().unwrap();
    assert!(
        output.status.success(),
        "krat {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn analyze_create_list_test_extract_roundtrip() {
    let tmp = temp_dir("round");
    let src = tmp.join("notes");
    fs::create_dir_all(src.join("deep")).unwrap();
    let text = "Krat keeps the KGB legacy alive in safe Rust.\n";
    fs::write(src.join("a.txt"), text.repeat(400)).unwrap();
    fs::write(src.join("deep/b.txt"), "nested line\n".repeat(120)).unwrap();

    let analysis = run_json(&["--json", "analyze", src.to_str().unwrap()]);
    assert_eq!(analysis["files"].as_u64().unwrap(), 2);
    assert!(analysis["order0_entropy"].as_f64().unwrap() < 6.0);
    assert_eq!(analysis["estimates"].as_array().unwrap().len(), 4);

    for (preset, ext, level) in [
        ("compatible", "zip", "1"),
        ("balanced", "7z", "1"),
        ("legacy-kgb", "kgb", "0"),
    ] {
        let archive = tmp.join(format!("bundle.{ext}"));
        let report = run_json(&[
            "--json",
            "c",
            src.to_str().unwrap(),
            "--preset",
            preset,
            "-o",
            archive.to_str().unwrap(),
            "-m",
            level,
        ]);
        assert_eq!(report["files"].as_u64().unwrap(), 2);
        assert!(report["bytes_out"].as_u64().unwrap() > 0);

        let list = run_json(&["--json", "l", archive.to_str().unwrap()]);
        assert_eq!(list["entries"].as_array().unwrap().len(), 4);

        let test = run_json(&["--json", "t", archive.to_str().unwrap()]);
        assert!(test["ok"].as_bool().unwrap(), "{}", test);

        let out = tmp.join(format!("out-{ext}"));
        let extract = run_json(&[
            "--json",
            "x",
            archive.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
        ]);
        assert_eq!(extract["files_extracted"].as_u64().unwrap(), 2);
        assert_eq!(
            fs::read(out.join("notes/a.txt")).unwrap(),
            text.repeat(400).as_bytes()
        );
        assert_eq!(
            fs::read(out.join("notes/deep/b.txt")).unwrap(),
            "nested line\n".repeat(120).as_bytes()
        );
    }
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn update_add_and_replace_zip() {
    let tmp = temp_dir("update");
    let src = tmp.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("keep.txt"), b"keep\n").unwrap();
    let archive = tmp.join("a.zip");
    run_json(&[
        "--json",
        "c",
        src.to_str().unwrap(),
        "-o",
        archive.to_str().unwrap(),
        "-m",
        "1",
    ]);
    // Replace keep.txt content and add new.txt via update command.
    let add = tmp.join("add");
    fs::create_dir_all(&add).unwrap();
    fs::write(add.join("keep.txt"), b"updated\n").unwrap();
    fs::write(add.join("new.txt"), b"new\n").unwrap();
    let report = run_json(&[
        "--json",
        "a",
        archive.to_str().unwrap(),
        add.join("keep.txt").to_str().unwrap(),
        add.join("new.txt").to_str().unwrap(),
    ]);
    assert_eq!(report["files"].as_u64().unwrap(), 2);
    assert_eq!(report["format"].as_str().unwrap(), "zip");

    let out = tmp.join("out");
    run_json(&[
        "--json",
        "x",
        archive.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ]);
    assert_eq!(
        fs::read_to_string(out.join("keep.txt")).unwrap(),
        "updated\n"
    );
    assert_eq!(fs::read_to_string(out.join("new.txt")).unwrap(), "new\n");
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn extract_conflict_skip_rename_cli() {
    let tmp = temp_dir("conflict-cli");
    let dup = tmp.join("dup.txt");
    fs::write(&dup, b"first").unwrap();
    let archive = tmp.join("a.zip");
    run_json(&[
        "--json",
        "c",
        dup.to_str().unwrap(),
        "-o",
        archive.to_str().unwrap(),
        "-m",
        "1",
    ]);
    let dest = tmp.join("dest");
    fs::create_dir_all(&dest).unwrap();
    fs::write(dest.join("dup.txt"), b"existing").unwrap();

    // skip
    let out = krat()
        .args([
            "x",
            archive.to_str().unwrap(),
            "-o",
            dest.to_str().unwrap(),
            "--conflict",
            "skip",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        fs::read_to_string(dest.join("dup.txt")).unwrap(),
        "existing"
    );

    // rename
    let out = krat()
        .args([
            "x",
            archive.to_str().unwrap(),
            "-o",
            dest.to_str().unwrap(),
            "--conflict",
            "rename",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(dest.join("dup (1).txt").exists());
    let _ = fs::remove_dir_all(&tmp);
}
#[test]
fn encrypted_kgb_wrong_password_fails_cleanly() {
    let tmp = temp_dir("enc");
    let src = tmp.join("secret.txt");
    fs::write(&src, b"classified ".repeat(200)).unwrap();
    let archive = tmp.join("secret.kgb");
    let status = krat()
        .env("KRAT_PASSWORD", "swordfish")
        .args([
            "-q",
            "c",
            src.to_str().unwrap(),
            "--preset",
            "legacy-kgb",
            "-m",
            "0",
            "-o",
            archive.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success());
    let out = tmp.join("out");
    let output = krat()
        .env("KRAT_PASSWORD", "wrong")
        .args(["x", archive.to_str().unwrap(), "-o", out.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("wrong password"));
    assert!(!out.join("secret.txt").exists());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn list_rejects_unknown_format() {
    let tmp = temp_dir("bogus");
    let file = tmp.join("not-an-archive.zip");
    fs::write(&file, b"definitely not a zip").unwrap();
    let output = krat().args(["l", file.to_str().unwrap()]).output().unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unrecognized archive signature"),
        "stderr: {stderr}"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn split_archive_parts_open_and_extract() {
    let tmp = temp_dir("split");
    let src = tmp.join("payload.txt");
    let content = "split archive payload line\n".repeat(600);
    fs::write(&src, &content).unwrap();
    let archive = tmp.join("payload.zip");
    run_json(&[
        "--json",
        "c",
        src.to_str().unwrap(),
        "-o",
        archive.to_str().unwrap(),
        "-m",
        "1",
    ]);
    let original = fs::read(&archive).unwrap();

    let parts = run_json(&["--json", "split", archive.to_str().unwrap(), "--parts", "3"]);
    let part_list = parts.as_array().unwrap();
    assert!(part_list.len() >= 2 && part_list.len() <= 3);
    let mut joined = Vec::new();
    for (index, part) in part_list.iter().enumerate() {
        let path = PathBuf::from(part["path"].as_str().unwrap());
        assert!(path.exists());
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.ends_with(&format!(".{:03}", index + 1)), "{name}");
        joined.extend_from_slice(&fs::read(&path).unwrap());
    }
    assert_eq!(joined, original);

    let first = PathBuf::from(part_list[0]["path"].as_str().unwrap());
    let list = run_json(&["--json", "l", first.to_str().unwrap()]);
    assert!(list["format_label"].as_str().unwrap().contains("split"));
    let test = run_json(&["--json", "t", first.to_str().unwrap()]);
    assert!(test["ok"].as_bool().unwrap());
    let out = tmp.join("out");
    run_json(&[
        "--json",
        "x",
        first.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ]);
    assert_eq!(
        fs::read_to_string(out.join("payload.txt")).unwrap(),
        content
    );

    if let Some(second) = part_list.get(1) {
        let second = second["path"].as_str().unwrap();
        let second_list = run_json(&["--json", "l", second]);
        assert!(second_list["format_label"]
            .as_str()
            .unwrap()
            .contains("split"));
        let second_out = tmp.join("out-from-second");
        run_json(&["--json", "x", second, "-o", second_out.to_str().unwrap()]);
        assert_eq!(
            fs::read_to_string(second_out.join("payload.txt")).unwrap(),
            content
        );
        let lone_dir = tmp.join("lone");
        fs::create_dir_all(&lone_dir).unwrap();
        let lone = lone_dir.join("payload.zip.002");
        fs::copy(second, &lone).unwrap();
        let output = krat().args(["l", lone.to_str().unwrap()]).output().unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(".001"));
    }
    if part_list.len() > 2 {
        fs::remove_file(part_list[2]["path"].as_str().unwrap()).unwrap();
        let output = krat()
            .args(["t", first.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(!output.status.success());
    } else {
        fs::remove_file(&first).unwrap();
        let output = krat()
            .args(["t", first.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(!output.status.success());
    }
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn split_size_accepts_human_units_and_remove_flag() {
    let tmp = temp_dir("split-remove");
    let source = tmp.join("blob.bin");
    fs::write(&source, vec![b'x'; 5000]).unwrap();
    let base = tmp.join("chunk");
    let parts = run_json(&[
        "--json",
        "split",
        source.to_str().unwrap(),
        "--size",
        "1KiB",
        "--output-base",
        base.to_str().unwrap(),
        "--remove",
    ]);
    let list = parts.as_array().unwrap();
    assert_eq!(list.len(), 5);
    assert!(!source.exists());
    assert!(tmp.join("chunk.001").exists());
    assert_eq!(fs::metadata(tmp.join("chunk.001")).unwrap().len(), 1024);
    assert_eq!(fs::metadata(tmp.join("chunk.005")).unwrap().len(), 904);
    let out = krat()
        .args(["split", source.to_str().unwrap(), "--parts", "3"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn bench_builtin_corpus_verifies_roundtrips() {
    let rows = run_json(&["--json", "bench", "--formats", "zip,kgb", "--level", "1"]);
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert!(row["verified"].as_bool().unwrap(), "{row}");
        assert!(row["input_bytes"].as_u64().unwrap() > 50_000);
        assert!(row["archive_bytes"].as_u64().unwrap() > 0);
        assert!(row["archive_bytes"].as_u64().unwrap() < row["input_bytes"].as_u64().unwrap());
        assert!(row.get("error").is_none(), "{row}");
    }
    let formats: Vec<&str> = rows
        .iter()
        .map(|row| row["format"].as_str().unwrap())
        .collect();
    assert_eq!(formats, vec!["zip", "kgb"]);
}

#[test]
fn delete_rename_convert_and_volume_create_cli() {
    let tmp = temp_dir("edit");
    let src = tmp.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("keep.txt"), b"keep\n").unwrap();
    fs::write(src.join("other.txt"), b"other\n").unwrap();
    let archive = tmp.join("a.zip");
    run_json(&[
        "--json",
        "c",
        src.to_str().unwrap(),
        "-o",
        archive.to_str().unwrap(),
        "-m",
        "1",
    ]);

    let report = run_json(&["--json", "d", archive.to_str().unwrap(), "src/keep.txt"]);
    assert_eq!(report["format"].as_str().unwrap(), "zip");
    let list = run_json(&["--json", "l", archive.to_str().unwrap()]);
    let names: Vec<&str> = list["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap())
        .collect();
    assert!(!names.contains(&"src/keep.txt"), "{names:?}");
    assert!(names.contains(&"src/other.txt"), "{names:?}");

    run_json(&[
        "--json",
        "rename",
        archive.to_str().unwrap(),
        "src/other.txt",
        "src/renamed.txt",
    ]);
    let list = run_json(&["--json", "l", archive.to_str().unwrap()]);
    let names: Vec<&str> = list["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"src/renamed.txt"), "{names:?}");

    let converted = tmp.join("converted.kgb");
    let report = run_json(&[
        "--json",
        "convert",
        archive.to_str().unwrap(),
        converted.to_str().unwrap(),
        "-m",
        "1",
    ]);
    assert_eq!(report["format"].as_str().unwrap(), "kgb");
    let out = tmp.join("converted-out");
    run_json(&[
        "--json",
        "x",
        converted.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ]);
    assert_eq!(fs::read(out.join("src/renamed.txt")).unwrap(), b"other\n");

    let vol_archive = tmp.join("vol.zip");
    let parts = run_json(&[
        "--json",
        "c",
        src.to_str().unwrap(),
        "-o",
        vol_archive.to_str().unwrap(),
        "-m",
        "0",
        "--volume-size",
        "64",
    ]);
    let parts = parts.as_array().unwrap();
    assert!(parts.len() >= 2, "{parts:?}");
    let first = parts[0]["path"].as_str().unwrap();
    assert!(first.ends_with(".zip.001"), "{first}");
    let vol_out = tmp.join("vol-out");
    run_json(&["--json", "x", first, "-o", vol_out.to_str().unwrap()]);
    assert_eq!(fs::read(vol_out.join("src/keep.txt")).unwrap(), b"keep\n");
    let _ = fs::remove_dir_all(&tmp);
}
