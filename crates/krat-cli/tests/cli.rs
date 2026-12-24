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
