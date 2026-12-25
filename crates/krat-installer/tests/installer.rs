use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use krat_core::{CancelToken, ProgressSink};
use krat_installer::av::{scan_files, ScanFile, ScanOptions};
use krat_installer::{
    build_installer, inspect_package, install_package, BuildRequest, InstallerError, InstallerTier,
    SideImageInput, SigningIdentity,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "krat-installer-test-{}-{}-{name}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDRfake-side-image";

fn base_request(dir: &std::path::Path) -> BuildRequest {
    let src = dir.join("app");
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::write(src.join("hello.txt"), b"installer payload hello\n").unwrap();
    fs::write(src.join("sub/data.bin"), vec![7u8; 2048]).unwrap();
    BuildRequest {
        sources: vec![src],
        output: dir.join("Product.kratinst"),
        product_name: "Demo Product".into(),
        product_version: "1.2.3".into(),
        publisher: "Krat QA".into(),
        install_dir_name: "DemoProduct".into(),
        tier: InstallerTier::Fastest,
        welcome_title: "Welcome to Demo Product".into(),
        welcome_body: "This will install Demo Product.".into(),
        terms_title: "License terms".into(),
        terms_body: "You must accept these terms to continue.".into(),
        terms_checkbox_label: "I accept the terms".into(),
        require_accept: true,
        side_image: Some(SideImageInput {
            mime: Some("image/png".into()),
            bytes: PNG.to_vec(),
        }),
        scan: ScanOptions::default(),
    }
}

#[test]
fn build_inspect_install_roundtrip_and_signature_trust() {
    let dir = temp("roundtrip");
    let signer = SigningIdentity::generate().unwrap();
    let request = base_request(&dir);
    let report = build_installer(
        &request,
        &signer,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(report.payload_file_count, 2);
    assert!(report.verification.verified && report.verification.trusted);
    assert!(report.package_size > report.payload_size);

    let info = inspect_package(&request.output, Some(signer.public_key_base64())).unwrap();
    assert!(info.verification.verified && info.verification.trusted);
    assert_eq!(info.manifest.product_name, "Demo Product");
    assert!(info
        .side_image_data_url
        .as_deref()
        .unwrap_or("")
        .starts_with("data:image/png;base64,"));
    let info_other = inspect_package(&request.output, Some("some-other-key")).unwrap();
    assert!(info_other.verification.verified);
    assert!(!info_other.verification.trusted);

    let dest = dir.join("installed");
    let err = install_package(
        &request.output,
        &dest,
        false,
        Some(signer.public_key_base64()),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(matches!(err, InstallerError::TermsNotAccepted));
    assert!(!dest.exists());

    let installed = install_package(
        &request.output,
        &dest,
        true,
        Some(signer.public_key_base64()),
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(installed.files_extracted, 2);
    assert_eq!(
        fs::read(dest.join("app/hello.txt")).unwrap(),
        b"installer payload hello\n"
    );
    assert_eq!(fs::read(dest.join("app/sub/data.bin")).unwrap().len(), 2048);
    assert!(dest.join(".krat-installer-receipt.json").is_file());
    assert_eq!(installed.payload_sha256, report.payload_sha256);

    let bytes = fs::read(&request.output).unwrap();
    let mut tampered = bytes;
    let last = tampered.len() - 1;
    tampered[last] ^= 0xff;
    let bad_path = dir.join("tampered.kratinst");
    fs::write(&bad_path, &tampered).unwrap();
    let err = inspect_package(&bad_path, None).unwrap_err();
    assert!(
        matches!(err, InstallerError::BadSignature(_)),
        "got {err:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn build_rejects_unsafe_or_invalid_inputs() {
    let dir = temp("invalid");
    let signer = SigningIdentity::generate().unwrap();
    let mut request = base_request(&dir);
    request.output = request.sources[0].join("inside.kratinst");
    let err = build_installer(
        &request,
        &signer,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(matches!(err, InstallerError::InvalidInput(_)));

    let mut request = base_request(&dir);
    request.install_dir_name = "../escape".into();
    let err = build_installer(
        &request,
        &signer,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(matches!(err, InstallerError::InvalidInput(_)));

    let mut request = base_request(&dir);
    request.side_image = Some(SideImageInput {
        mime: Some("image/png".into()),
        bytes: b"<svg onload=alert(1)>".to_vec(),
    });
    let err = build_installer(
        &request,
        &signer,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(matches!(err, InstallerError::InvalidInput(_)));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn virus_total_scan_clean_and_malicious_block() {
    let dir = temp("av");
    let clean_file = dir.join("clean.txt");
    fs::write(&clean_file, b"clean content").unwrap();
    let bad_file = dir.join("bad.txt");
    fs::write(&bad_file, b"malicious content").unwrap();
    let clean_hash = krat_installer::sha256_file(&clean_file).unwrap().0;
    let bad_hash = krat_installer::sha256_file(&bad_file).unwrap().0;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut req = [0u8; 4096];
            let n = stream.read(&mut req).unwrap_or(0);
            let req = String::from_utf8_lossy(&req[..n]).to_string();
            let body = if req.contains(&clean_hash) {
                r#"{"data":{"attributes":{"last_analysis_stats":{"malicious":0,"suspicious":0,"undetected":60,"harmless":4}}}}"#.to_string()
            } else {
                assert!(req.contains(&bad_hash), "{req}");
                r#"{"data":{"attributes":{"last_analysis_stats":{"malicious":4,"suspicious":1,"undetected":55,"harmless":4}}}}"#.to_string()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    let base = format!("http://{addr}");
    let opts = ScanOptions {
        enabled: true,
        api_key: Some("test-key".into()),
        upload_unknown: false,
        base_url: Some(base.clone()),
        poll_interval_ms: 0,
    };
    let clean_summary = scan_files(
        &[ScanFile {
            source_path: clean_file.clone(),
            archive_path: "clean.txt".into(),
        }],
        &opts,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(clean_summary.files_scanned, 1);
    assert_eq!(clean_summary.clean, 1);
    assert_eq!(clean_summary.malicious, 0);

    let err = scan_files(
        &[ScanFile {
            source_path: bad_file,
            archive_path: "bad.txt".into(),
        }],
        &opts,
        &ProgressSink::none(),
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(matches!(err, InstallerError::ScanBlocked(_)), "got {err:?}");
    server.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}
