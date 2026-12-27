use std::fs::File;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{KratError, Result};
use crate::model::Format;

const KRAT_KGB_MAGIC: &[u8] = b"KRATKGB\x01";
const KRAT_KGB_MAGIC_V2: &[u8] = b"KRATKGB\x02";
const KRAT_KGB_MAGIC_V3: &[u8] = b"KRATKGB\x03";
const ZPAQ_JIDAC_TAG: [u8; 13] = [
    0x37, 0x6b, 0x53, 0x74, 0xa0, 0x31, 0x83, 0xd3, 0x8c, 0xb2, 0x28, 0xb0, 0xd3,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KgbFlavor {
    Krat,
    LegacyV1,
    LegacyV2,
}

impl KgbFlavor {
    pub fn label(self) -> &'static str {
        match self {
            KgbFlavor::Krat => "Krat KGB v1",
            KgbFlavor::LegacyV1 => "legacy KGB 1.x (PAQ6)",
            KgbFlavor::LegacyV2 => "legacy KGB 2 beta (PAQ6)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Detection {
    pub format: Format,
    pub description: String,
    pub kgb_flavor: Option<KgbFlavor>,
}

impl Detection {
    fn new(format: Format, description: impl Into<String>) -> Self {
        Self {
            format,
            description: description.into(),
            kgb_flavor: None,
        }
    }

    fn kgb(flavor: KgbFlavor) -> Self {
        Self {
            format: Format::Kgb,
            description: flavor.label().to_string(),
            kgb_flavor: Some(flavor),
        }
    }
}

pub fn read_magic(path: &Path) -> Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let mut head = vec![0u8; 64];
    let mut filled = 0usize;
    while filled < head.len() {
        let n = file.read(&mut head[filled..])?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    head.truncate(filled);
    Ok(head)
}

pub fn detect_magic(head: &[u8]) -> Result<Detection> {
    if head.starts_with(&[0x50, 0x4b, 0x03, 0x04])
        || head.starts_with(&[0x50, 0x4b, 0x05, 0x06])
        || head.starts_with(&[0x50, 0x4b, 0x07, 0x08])
    {
        return Ok(Detection::new(Format::Zip, "ZIP archive"));
    }
    if head.starts_with(&[0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c]) {
        return Ok(Detection::new(Format::SevenZip, "7-Zip archive"));
    }
    if head.starts_with(b"Rar!\x1a\x07\x01\x00") {
        return Ok(Detection::new(Format::Rar, "RAR 5 archive"));
    }
    if head.starts_with(b"Rar!\x1a\x07\x00") {
        return Ok(Detection::new(Format::Rar, "RAR 1.5-4.x archive"));
    }
    if head.starts_with(b"MSCF") {
        return Ok(Detection::new(Format::Cab, "Microsoft Cabinet archive"));
    }
    if head.len() >= 7 {
        let method = &head[2..7];
        if method.starts_with(b"-lh") || method.starts_with(b"-lz") {
            return Ok(Detection::new(Format::Lha, "LHA/LZH archive"));
        }
    }
    if head.len() >= 2 && head[0] == 0x60 && head[1] == 0xEA {
        return Ok(Detection::new(Format::Arj, "ARJ archive"));
    }
    if head.starts_with(&[0xDC, 0xA7, 0xC4, 0xFD]) {
        return Ok(Detection::new(Format::Zoo, "ZOO archive"));
    }
    if head.len() >= 2 && head[0] == 0x1A && (1..=11).contains(&head[1]) {
        // ARC methods 1-9 plus PAK's Crushed(10)/Distilled(11).
        return Ok(Detection::new(Format::Arc, "ARC/PAK archive"));
    }
    if head.starts_with(b"ZOO ") || head.starts_with(&[0xDC, 0xA7, 0xC4, 0xFD]) {
        // ZOO 2.10 uses a "ZOO " text header; 0xDC A7 C4 FD is the directory
        // signature carried inside it and is also used by older ZOO versions.
        return Ok(Detection::new(Format::Zoo, "ZOO archive"));
    }
    if head.starts_with(KRAT_KGB_MAGIC)
        || head.starts_with(KRAT_KGB_MAGIC_V2)
        || head.starts_with(KRAT_KGB_MAGIC_V3)
    {
        return Ok(Detection::kgb(KgbFlavor::Krat));
    }
    if head.starts_with(b"KGB_arch -") {
        return Ok(Detection::kgb(KgbFlavor::LegacyV1));
    }
    if head.starts_with(b"KGB2") {
        return Ok(Detection::kgb(KgbFlavor::LegacyV2));
    }
    if head.starts_with(b"zPQ") || head.starts_with(&ZPAQ_JIDAC_TAG) {
        return Ok(Detection::new(Format::Zpaq, "ZPAQ archive"));
    }
    if head.is_empty() {
        return Err(KratError::UnsupportedFormat(
            "file is empty; no archive signature found".into(),
        ));
    }
    let hex: String = head
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ");
    Err(KratError::UnsupportedFormat(format!(
        "unrecognized archive signature (first bytes: {hex})"
    )))
}

/// True when the path or its base name (after stripping a numeric `.001` split
/// suffix) ends with `.zpaq`. ZPAQ JIDAC streams encrypt the signature and
/// header when a key is used, so the extension is the only available hint for
/// those archives; libzpaq still validates the stream after opening.
pub fn looks_like_zpaq_name(path: &Path) -> bool {
    let mut candidate = path.to_path_buf();
    if let Some(ext) = candidate.extension().and_then(|e| e.to_str()) {
        if ext.len() >= 3 && ext.chars().all(|c| c.is_ascii_digit()) {
            candidate.set_extension("");
        }
    }
    candidate
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zpaq"))
}

pub fn sniff(path: &Path) -> Result<Detection> {
    let head = read_magic(path)?;
    match detect_magic(&head) {
        Ok(detection) => {
            // PAK shares the ARC container but uses a .pak extension. The magic
            // alone cannot distinguish them, so the extension is a hint here.
            if detection.format == Format::Arc
                && path
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|x| x.eq_ignore_ascii_case("pak"))
            {
                return Ok(Detection::new(
                    Format::Pak,
                    "PAK archive (ARC-compatible header, .pak extension)",
                ));
            }
            Ok(detection)
        }
        Err(KratError::UnsupportedFormat(msg)) => {
            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("kge"))
            {
                return Ok(Detection::kgb(KgbFlavor::LegacyV1));
            }
            if looks_like_zpaq_name(path) {
                return Ok(Detection::new(
                    Format::Zpaq,
                    "ZPAQ archive (encrypted header or extension-detected)",
                ));
            }
            let hint = path
                .extension()
                .and_then(|x| x.to_str())
                .map(|x| format!(" (file extension .{x} is not trusted on its own)"))
                .unwrap_or_default();
            Err(KratError::UnsupportedFormat(format!("{msg}{hint}")))
        }
        Err(other) => Err(other),
    }
}
