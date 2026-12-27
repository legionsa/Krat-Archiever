use std::path::PathBuf;
use std::time::Instant;

use krat_core::{sniff, CancelToken, ExtractOptions, Format, ProgressSink};
use krat_formats::{extract_archive, list_archive, preview_entry, test_archive};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.below(256) as u8).collect()
    }
}

fn u16le(v: u16, out: &mut Vec<u8>) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn u32le(v: u32, out: &mut Vec<u8>) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

/// Build a minimal stored ZIP with the given (name, contents) entries.
fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();

    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let local_offset = out.len() as u32;

        u32le(0x0403_4b50, &mut out); // local header signature
        u16le(20, &mut out); // version needed
        u16le(0, &mut out); // flags
        u16le(0, &mut out); // method: stored
        u16le(0, &mut out); // time
        u16le(0, &mut out); // date
        u32le(crc, &mut out);
        u32le(data.len() as u32, &mut out); // compressed size
        u32le(data.len() as u32, &mut out); // uncompressed size
        u16le(name_bytes.len() as u16, &mut out);
        u16le(0, &mut out); // extra length
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        u32le(0x0201_4b50, &mut central); // central directory signature
        u16le(20, &mut central); // version made by
        u16le(20, &mut central); // version needed
        u16le(0, &mut central); // flags
        u16le(0, &mut central); // method: stored
        u16le(0, &mut central); // time
        u16le(0, &mut central); // date
        u32le(crc, &mut central);
        u32le(data.len() as u32, &mut central);
        u32le(data.len() as u32, &mut central);
        u16le(name_bytes.len() as u16, &mut central);
        u16le(0, &mut central); // extra length
        u16le(0, &mut central); // comment length
        u16le(0, &mut central); // disk number
        u16le(0, &mut central); // internal attributes
        u32le(0, &mut central); // external attributes
        u32le(local_offset, &mut central);
        central.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    out.extend_from_slice(&central);
    u32le(0x0605_4b50, &mut out); // EOCD signature
    u16le(0, &mut out); // disk number
    u16le(0, &mut out); // cd start disk
    u16le(entries.len() as u16, &mut out);
    u16le(entries.len() as u16, &mut out);
    u32le(central.len() as u32, &mut out); // cd size
    u32le(cd_offset, &mut out); // cd offset
    u16le(0, &mut out); // comment length

    out
}

fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in data {
        crc ^= byte as u16;
        for _ in 0..8 {
            let mask = 0u16.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xA001 & mask);
        }
    }
    crc
}

/// Build a valid stored LHA level-0 header (the same layout as the fixture).
fn make_lha0(name: &str, data: &[u8]) -> Vec<u8> {
    let fname = name.as_bytes();
    let mut body = Vec::new();
    body.extend_from_slice(b"-lh0-");
    body.extend_from_slice(&(data.len() as u32).to_le_bytes());
    body.extend_from_slice(&(data.len() as u32).to_le_bytes());
    body.extend_from_slice(&0x58421882u32.to_le_bytes());
    body.extend_from_slice(&[0x20, 0x00]);
    body.push(fname.len() as u8);
    body.extend_from_slice(fname);
    body.extend_from_slice(&crc16(data).to_le_bytes());
    let csum = body.iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte));
    let mut out = Vec::new();
    out.push(body.len() as u8);
    out.push(csum);
    out.extend_from_slice(&body);
    out.extend_from_slice(data);
    out.push(0x00);
    out
}

/// Build a valid stored ARC entry using the fixture's 29-byte header layout.
fn make_arc_stored(name: &str, data: &[u8]) -> Vec<u8> {
    let fname = name.as_bytes();
    let mut header = vec![0u8; 29];
    header[0] = 0x1A;
    header[1] = 0x02;
    header[2..2 + fname.len()].copy_from_slice(fname);
    header[15..19].copy_from_slice(&(data.len() as u32).to_le_bytes());
    header[23..25].copy_from_slice(&crc16(data).to_le_bytes());
    header[25..29].copy_from_slice(&(data.len() as u32).to_le_bytes());
    let mut out = header;
    out.extend_from_slice(data);
    out.extend_from_slice(&[0x1A, 0x00]);
    out
}

fn temp_dir(tag: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("krat_fuzz_smoke_{}_{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("create temp dir");
    path
}

#[test]
fn fuzz_smoke() {
    let dir = temp_dir("fuzz");
    let start = Instant::now();

    let valid_zip = make_zip(&[
        ("hello.txt", b"hello"),
        ("../../etc/passwd", b"traversal"),
        ("dir/file.bin", &[1, 2, 3, 4, 5]),
    ]);

    let mut rng = Rng::new(0x0C1D2E3F_4A5B6C7D);
    let mut iterations = 0usize;

    for i in 0..200usize {
        iterations += 1;
        let kind = i % 14;

        let mut data: Vec<u8> = match kind {
            0 => {
                // Valid ZIP magic with a random tail (usually unparsable).
                let mut d = b"PK\x03\x04".to_vec();
                d.extend({
                    let n = rng.below(256);
                    rng.bytes(n)
                });
                d
            }
            1 => {
                let n = rng.below(400);
                rng.bytes(n)
            } // truncated / garbage
            2 => {
                // Truncated 7z magic.
                let mut d = b"7z\xbc\xaf\x27\x1c".to_vec();
                d.extend({
                    let n = rng.below(128);
                    rng.bytes(n)
                });
                d.truncate(rng.below(d.len() + 1));
                d
            }
            3 => {
                let mut d = b"Rar!\x1a\x07\x00".to_vec();
                d.extend({
                    let n = rng.below(128);
                    rng.bytes(n)
                });
                d
            }
            4 => {
                let mut d = b"KRATKGB\x01".to_vec();
                d.extend({
                    let n = rng.below(128);
                    rng.bytes(n)
                });
                d
            }
            5 => {
                let mut d = b"KGB2".to_vec();
                d.extend({
                    let n = rng.below(128);
                    rng.bytes(n)
                });
                d
            }
            6 => {
                let mut d = b"KGB_arch -1 ".to_vec();
                d.extend({
                    let n = rng.below(128);
                    rng.bytes(n)
                });
                d
            }
            7 => valid_zip.clone(), // real stored ZIP, incl. traversal names
            8 => {
                let n = rng.below(256);
                make_lha0("f.txt", &rng.bytes(n))
            } // valid stored LHA
            9 => {
                let n = rng.below(256);
                make_arc_stored("f.txt", &rng.bytes(n))
            } // valid stored ARC
            10 => {
                let mut d = b"MSCF\x00\x00\x00\x00".to_vec();
                {
                    let n = rng.below(128);
                    d.extend(rng.bytes(n));
                }
                d
            }
            11 => {
                let mut d = b"\x60\xea".to_vec();
                {
                    let n = rng.below(128);
                    d.extend(rng.bytes(n));
                }
                d
            }
            12 => {
                let mut d = b"ZOO 2.10 Archive".to_vec();
                {
                    let n = rng.below(128);
                    d.extend(rng.bytes(n));
                }
                d
            }
            _ => {
                let mut d = vec![0x1a, 0x0b]; // PAK Distilled
                {
                    let n = rng.below(128);
                    d.extend(rng.bytes(n));
                }
                d
            }
        };

        // Occasionally corrupt a legacy archive to exercise truncation and
        // checksum/CRC failure paths.
        if (8..=13).contains(&kind) {
            if rng.below(3) == 0 && !data.is_empty() {
                data.truncate(rng.below(data.len() + 1));
            }
            if rng.below(3) == 0 && !data.is_empty() {
                let index = rng.below(data.len());
                data[index] ^= 1 << rng.below(8);
            }
        }

        // Occasionally use a traversal-style filename inside the temp dir.
        let name = if kind == 7 {
            format!("valid_{}.zip", i)
        } else if kind == 13 {
            format!("mut_{}.pak", i)
        } else {
            format!("mut_{}.bin", i)
        };
        let path = dir.join(name);

        std::fs::write(&path, &data).expect("write input");

        // These must never panic.
        let _ = sniff(&path);
        if let Ok(info) = list_archive(&path, None) {
            if info.format == Format::Zip || info.format == Format::SevenZip {
                if let Some(entry) = info.files().next() {
                    let _ = preview_entry(&path, None, &entry.path, 1024);
                }
            } else if matches!(
                info.format,
                Format::Lha | Format::Arj | Format::Zoo | Format::Arc | Format::Pak | Format::Cab
            ) {
                // Exercise CRC/test and staging paths on whatever parses.
                let _ = test_archive(&path, None, &ProgressSink::none(), &CancelToken::new());
                if matches!(info.format, Format::Lha | Format::Arc | Format::Pak) {
                    let out = dir.join("legacy_out");
                    let _ = extract_archive(
                        &path,
                        None,
                        &ExtractOptions::new(&out),
                        &ProgressSink::none(),
                        &CancelToken::new(),
                    );
                }
            }
        }
    }

    let elapsed = start.elapsed();
    assert_eq!(iterations, 200);
    assert!(
        elapsed.as_secs() < 5,
        "fuzz smoke took too long: {:?}",
        elapsed
    );

    // Prove the smoke test actually exercises a successful ZIP preview.
    let path = dir.join("valid_success.zip");
    std::fs::write(&path, &valid_zip).expect("write valid zip");
    let info = list_archive(&path, None).expect("valid zip should list");
    assert_eq!(info.format, Format::Zip);
    assert!(info.files().next().is_some());
    let preview = preview_entry(&path, None, "hello.txt", 1024);
    assert!(preview.is_ok(), "valid zip preview should succeed");

    let _ = std::fs::remove_dir_all(&dir);
}
