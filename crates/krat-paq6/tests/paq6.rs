use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use krat_core::{CancelToken, CreateOptions, ExtractOptions, Format, KratError, ProgressSink};
use krat_paq6::{
    codec, create_kgb, encode_header_with_profile, CmDecoder, CmEncoder, KgbEntry, KgbEntryKind,
    KgbReader,
};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("krat-paq6-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_text() -> Vec<u8> {
    let mut data = Vec::new();
    for i in 0..600u32 {
        data.extend_from_slice(
            format!(
                "Line {i}: the quick brown fox jumps over the lazy dog; compression is a context-mixing game.\n"
            )
            .as_bytes(),
        );
    }
    data
}

#[test]
fn codec_roundtrip_level_0() {
    let mut data = b"aaaa bbbb cccc dddd eeee aaaa bbbb cccc\n".repeat(40);
    for i in 0..2000u32 {
        data.push((i.wrapping_mul(2654435761) >> 24) as u8);
    }
    for level in [0u8, 1, 3] {
        let mut encoder = CmEncoder::new(Vec::new(), level).unwrap();
        encoder.compress(&data).unwrap();
        let compressed = encoder.finish().unwrap();
        let mut decoder = CmDecoder::new(&compressed[..], level).unwrap();
        let mut out = vec![0u8; data.len()];
        decoder.decompress(&mut out).unwrap();
        assert_eq!(out, data, "roundtrip mismatch at level {level}");
        assert!(
            compressed.len() < data.len(),
            "expected compression at level {level}: {} vs {}",
            compressed.len(),
            data.len()
        );
    }
}

#[test]
fn codec_roundtrip_empty_and_single_byte() {
    for data in [
        Vec::new(),
        vec![0u8],
        vec![255u8; 1],
        vec![0u8; 3],
        vec![1, 2, 3, 4, 5],
    ] {
        let mut encoder = CmEncoder::new(Vec::new(), 0).unwrap();
        encoder.compress(&data).unwrap();
        let compressed = encoder.finish().unwrap();
        let mut decoder = CmDecoder::new(&compressed[..], 0).unwrap();
        let mut out = vec![0u8; data.len()];
        decoder.decompress(&mut out).unwrap();
        assert_eq!(out, data);
    }
}

#[test]
fn text_compression_is_strong() {
    let data = sample_text();
    let mut encoder = CmEncoder::new(Vec::new(), 3).unwrap();
    encoder.compress(&data).unwrap();
    let compressed = encoder.finish().unwrap();
    let ratio = compressed.len() as f64 / data.len() as f64;
    eprintln!(
        "text: {} -> {} bytes ({:.3}), memory -m3 = {} MB",
        data.len(),
        compressed.len(),
        ratio,
        codec::memory_bytes(3) / (1024 * 1024)
    );
    assert!(
        ratio < 0.20,
        "expected strong compression, got ratio {ratio:.3}"
    );
}

fn make_tree(root: &Path) {
    fs::create_dir_all(root.join("docs/nested")).unwrap();
    fs::write(root.join("readme.txt"), sample_text()).unwrap();
    fs::write(root.join("docs/notes.txt"), b"hello krat\n".repeat(500)).unwrap();
    fs::write(root.join("docs/nested/empty.bin"), b"").unwrap();
    fs::write(
        root.join("docs/nested/data.bin"),
        (0..40_000u32).map(|i| (i % 251) as u8).collect::<Vec<u8>>(),
    )
    .unwrap();
    fs::create_dir_all(root.join("emptydir")).unwrap();
}

const BENCH_DIR: &str = "/tmp/krat-paq6-bench";
fn fixed_input() -> Vec<u8> {
    b"krat paq6 fixed-input determinism probe: the quick brown fox jumps over the lazy dog, 0123456789, repeated\n".repeat(512)
}

fn sha256(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn bench_codec(data: &[u8], level: u8) -> (usize, usize, std::time::Duration) {
    let mut t = std::time::Instant::now();
    let mut encoder = CmEncoder::new(Vec::new(), level).unwrap();
    encoder.compress(data).unwrap();
    let compressed = encoder.finish().unwrap();
    let enc_elapsed = t.elapsed();
    let mut decoder = CmDecoder::new(&compressed[..], level).unwrap();
    let mut out = vec![0u8; data.len()];
    t = std::time::Instant::now();
    decoder.decompress(&mut out).unwrap();
    let dec_elapsed = t.elapsed();
    assert_eq!(out, data, "roundtrip mismatch at level {level}");
    let ratio = compressed.len() as f64 / data.len() as f64;
    println!(
        "level {level}: in={} compressed={} ratio={:.4} | encode {:.2} MB/s ({:?}) | decode {:.2} MB/s ({:?})",
        data.len(),
        compressed.len(),
        ratio,
        data.len() as f64 / enc_elapsed.as_secs_f64() / (1024.0 * 1024.0),
        enc_elapsed,
        data.len() as f64 / dec_elapsed.as_secs_f64() / (1024.0 * 1024.0),
        dec_elapsed,
    );
    (compressed.len(), out.len(), enc_elapsed + dec_elapsed)
}

#[test]
#[ignore]
fn bench_codec_speed() {
    for level in [1u8, 3, 6] {
        for name in ["text.txt", "binary.bin"] {
            let path = format!("{BENCH_DIR}/{name}");
            if let Ok(data) = fs::read(&path) {
                println!(
                    "=== {name} ({} MB) level {level} ===",
                    data.len() / (1024 * 1024)
                );
                bench_codec(&data, level);
            }
        }
    }
}

#[test]
fn fixed_input_determinism() {
    let data = fixed_input();
    let mut observed = Vec::new();
    for level in [1u8, 3, 6] {
        let mut encoder = CmEncoder::new(Vec::new(), level).unwrap();
        encoder.compress(&data).unwrap();
        let compressed = encoder.finish().unwrap();
        let mut decoder = CmDecoder::new(&compressed[..], level).unwrap();
        let mut out = vec![0u8; data.len()];
        decoder.decompress(&mut out).unwrap();
        assert_eq!(out, data);
        observed.push((level, compressed.len(), sha256(&compressed)));
    }
    assert_eq!(
        observed,
        vec![
            (
                1u8,
                317,
                "e974a283b4445105d236a7ff35c7f38db8a9373d8bc2a840dd4b2a17c539e250".to_string()
            ),
            (
                3u8,
                149,
                "aaeaaee682f9ac9746cdbe0d686cd62e7713b5c8854089e52e586c854e19698a".to_string()
            ),
            (
                6u8,
                147,
                "1ea66ed1dd93895d4d142db4ad37041f3ffdd718669dac176f366f2277a1a4c3".to_string()
            )
        ],
        "KGB PAQ6 bitstream changed; old archives would not decode identically"
    );
}

#[test]
fn container_roundtrip_plain() {
    let tmp = temp_dir("plain");
    let src = tmp.join("input-folder");
    make_tree(&src);
    let archive_path = tmp.join("bundle.kgb");

    let mut options = CreateOptions::new(vec![src.clone()], &archive_path, Format::Kgb);
    options.level = Some(1);
    let report = create_kgb(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();
    assert_eq!(report.files, 4);
    assert!(report.dirs >= 3);
    assert!(report.bytes_out > 0);
    assert!(archive_path.exists());

    let mut reader = KgbReader::open(&archive_path, None).unwrap();
    let info = reader.info();
    assert_eq!(info.format, Format::Kgb);
    assert!(!info.encrypted);
    assert_eq!(info.file_count(), 4);
    let names: Vec<&str> = info.entries.iter().map(|e| e.path.as_str()).collect();
    assert!(names.contains(&"input-folder/readme.txt"));
    assert!(names.contains(&"input-folder/docs/nested/data.bin"));

    let test = reader
        .test(&ProgressSink::none(), &CancelToken::new())
        .unwrap();
    assert!(test.ok);
    assert_eq!(test.files_checked, 4);

    let out = tmp.join("out");
    let extract = reader
        .extract(
            &ExtractOptions::new(&out),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(extract.files_extracted, 4);
    assert_eq!(
        fs::read(out.join("input-folder/readme.txt")).unwrap(),
        fs::read(src.join("readme.txt")).unwrap()
    );
    assert_eq!(
        fs::read(out.join("input-folder/docs/nested/data.bin")).unwrap(),
        fs::read(src.join("docs/nested/data.bin")).unwrap()
    );
    assert!(out.join("input-folder/emptydir").is_dir());
    assert_eq!(
        fs::metadata(out.join("input-folder/docs/nested/empty.bin"))
            .unwrap()
            .len(),
        0
    );

    let mut selected = ExtractOptions::new(tmp.join("partial"));
    selected.selection = Some(vec!["input-folder/docs/notes.txt".into()]);
    let extract2 = reader
        .extract(&selected, &ProgressSink::none(), &CancelToken::new())
        .unwrap();
    assert_eq!(extract2.files_extracted, 1);
    assert!(tmp.join("partial/input-folder/docs/notes.txt").exists());
    assert!(!tmp.join("partial/input-folder/readme.txt").exists());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn container_roundtrip_encrypted_wrong_password() {
    let tmp = temp_dir("enc");
    let src = tmp.join("secret");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.txt"), b"top secret payload ".repeat(400)).unwrap();
    fs::write(src.join("b.txt"), b"another secret".repeat(100)).unwrap();
    let archive_path = tmp.join("secret.kgb");

    let mut options = CreateOptions::new(vec![src.clone()], &archive_path, Format::Kgb);
    options.level = Some(0);
    options.password = Some("correct horse battery staple".into());
    create_kgb(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();

    let mut reader = KgbReader::open(&archive_path, Some("wrong password".into())).unwrap();
    assert!(reader.info().encrypted);
    let err = reader
        .extract(
            &ExtractOptions::new(tmp.join("bad-out")),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(matches!(err, KratError::WrongPassword), "got {err:?}");
    assert!(
        !tmp.join("bad-out/secret/a.txt").exists(),
        "no corrupt output should be written on a wrong password"
    );

    let mut reader =
        KgbReader::open(&archive_path, Some("correct horse battery staple".into())).unwrap();
    assert!(
        reader
            .test(&ProgressSink::none(), &CancelToken::new())
            .unwrap()
            .ok
    );
    let out = tmp.join("good-out");
    let report = reader
        .extract(
            &ExtractOptions::new(&out),
            &ProgressSink::none(),
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(report.files_extracted, 2);
    assert_eq!(
        fs::read(out.join("secret/a.txt")).unwrap(),
        b"top secret payload ".repeat(400)
    );

    let mut no_pw = KgbReader::open(&archive_path, None).unwrap();
    let err = no_pw
        .test(&ProgressSink::none(), &CancelToken::new())
        .unwrap_err();
    assert!(matches!(err, KratError::PasswordRequired), "got {err:?}");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cancelled_create_leaves_no_archive() {
    let tmp = temp_dir("cancel");
    let src = tmp.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("file.txt"), b"data".repeat(1000)).unwrap();
    let archive_path = tmp.join("cancelled.kgb");
    let options = CreateOptions::new(vec![src], &archive_path, Format::Kgb);
    let cancel = CancelToken::new();
    cancel.cancel();
    let err = create_kgb(&options, &ProgressSink::none(), &cancel).unwrap_err();
    assert!(matches!(err, KratError::Cancelled));
    assert!(!archive_path.exists());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn tampered_archive_is_detected() {
    let tmp = temp_dir("tamper");
    let src = tmp.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("file.txt"), sample_text()).unwrap();
    let archive_path = tmp.join("t.kgb");
    let mut options = CreateOptions::new(vec![src], &archive_path, Format::Kgb);
    options.level = Some(0);
    create_kgb(&options, &ProgressSink::none(), &CancelToken::new()).unwrap();
    let mut bytes = fs::read(&archive_path).unwrap();
    let last = bytes.len() - 10;
    bytes[last] ^= 0x55;
    fs::write(&archive_path, &bytes).unwrap();
    let mut reader = KgbReader::open(&archive_path, None).unwrap();
    let report = reader
        .test(&ProgressSink::none(), &CancelToken::new())
        .unwrap();
    assert!(!report.ok);
    assert!(!report.failures.is_empty());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn kgb_v2_profile_improves_ratio_and_decodes_v1_archives() {
    let data = sample_text();
    let mut sizes = Vec::new();
    for profile in [0u8, 1] {
        let mut encoder = CmEncoder::new_profile(Vec::new(), 3, profile).unwrap();
        encoder.compress(&data).unwrap();
        let compressed = encoder.finish().unwrap();
        let mut decoder = CmDecoder::new_profile(&compressed[..], 3, profile).unwrap();
        let mut out = vec![0u8; data.len()];
        decoder.decompress(&mut out).unwrap();
        assert_eq!(out, data);
        sizes.push(compressed.len());
    }
    assert!(
        sizes[1] <= sizes[0],
        "KGB v2 profile should not be larger: v1={} v2={}",
        sizes[0],
        sizes[1]
    );

    // A legacy KGB v1-magic archive (profile 0) remains decodable.
    let dir = temp_dir("kgb-v1-compat");
    let archive = dir.join("v1.kgb");
    let payload = b"legacy v1 magic compatibility test payload\n".repeat(120);
    let entries = [KgbEntry {
        path: "legacy.txt".into(),
        kind: KgbEntryKind::File,
        size: payload.len() as u64,
        crc32: crc32fast::hash(&payload),
        mtime: 0,
        target: None,
    }];
    let header = encode_header_with_profile(3, false, None, None, &entries, 0).unwrap();
    assert_eq!(&header[..8], krat_paq6::KGB_MAGIC);
    let mut encoder = CmEncoder::new(Vec::new(), 3).unwrap();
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
    assert_eq!(fs::read(out.join("legacy.txt")).unwrap(), payload);
    let _ = fs::remove_dir_all(&dir);
}
