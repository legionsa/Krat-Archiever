use std::fmt::Write as _;
use std::io::Read;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use krat_core::{Format, KratError, Preset};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::InstallerError;

pub const PACKAGE_MAGIC: &[u8; 8] = b"KRATINST";
pub const PACKAGE_VERSION: u8 = 1;
pub const PACKAGE_EXTENSION: &str = "kratinst";
pub const MAX_MANIFEST_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_SIGNATURE_BYTES: usize = 16 * 1024;
pub const MAX_SIDE_IMAGE_BYTES: usize = 2 * 1024 * 1024;
pub const SIGNER_NAME: &str = "Krat Archiver";
pub const SIGNATURE_ALGORITHM: &str = "minisign-ed25519";

pub const LIMIT_PRODUCT: usize = 120;
pub const LIMIT_VERSION: usize = 64;
pub const LIMIT_PUBLISHER: usize = 120;
pub const LIMIT_DIR_NAME: usize = 80;
pub const LIMIT_TITLE: usize = 160;
pub const LIMIT_WELCOME_BODY: usize = 4_000;
pub const LIMIT_TERMS_BODY: usize = 30_000;
pub const LIMIT_CHECKBOX: usize = 160;

/// Compression choices offered by the installer builder, ordered from fastest
/// and largest to slowest and smallest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallerTier {
    Fastest,
    Quick,
    Balanced,
    Small,
    Smallest,
}

impl InstallerTier {
    pub const ALL: [InstallerTier; 5] = [
        InstallerTier::Fastest,
        InstallerTier::Quick,
        InstallerTier::Balanced,
        InstallerTier::Small,
        InstallerTier::Smallest,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Fastest => "fastest",
            Self::Quick => "quick",
            Self::Balanced => "balanced",
            Self::Small => "small",
            Self::Smallest => "smallest",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "fastest" => Some(Self::Fastest),
            "quick" => Some(Self::Quick),
            "balanced" => Some(Self::Balanced),
            "small" => Some(Self::Small),
            "smallest" => Some(Self::Smallest),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Fastest => "Fastest · largest",
            Self::Quick => "Quick · smaller ZIP",
            Self::Balanced => "Balanced · 7z",
            Self::Small => "Small · 7z maximum",
            Self::Smallest => "Smallest · slowest",
        }
    }

    pub fn tagline(self) -> &'static str {
        match self {
            Self::Fastest => "ZIP · Deflate level 1. Packs in seconds and installs instantly.",
            Self::Quick => {
                "ZIP · Deflate level 9. A little slower to pack, smaller download, instant install."
            }
            Self::Balanced => "7z · LZMA2 level 3. Good download size with fast, solid installs.",
            Self::Small => "7z · LZMA2 level 9. Smaller still; packing takes noticeably longer.",
            Self::Smallest => {
                "ZPAQ · context mixing. Smallest download, slowest to pack and install."
            }
        }
    }

    pub fn pack_speed(self) -> &'static str {
        match self {
            Self::Fastest => "Very fast",
            Self::Quick => "Fast",
            Self::Balanced => "Moderate",
            Self::Small => "Slow",
            Self::Smallest => "Slowest",
        }
    }

    pub fn install_speed(self) -> &'static str {
        match self {
            Self::Fastest | Self::Quick => "Instant",
            Self::Balanced | Self::Small => "Fast",
            Self::Smallest => "Slow (solid decode)",
        }
    }

    /// Rough multiplier applied to the analyzer estimate for level variants.
    pub fn estimate_factor(self) -> f64 {
        match self {
            Self::Fastest => 1.12,
            Self::Quick => 0.96,
            Self::Balanced => 1.06,
            Self::Small => 0.93,
            Self::Smallest => 1.0,
        }
    }

    pub fn format(self) -> Format {
        match self {
            Self::Fastest | Self::Quick => Format::Zip,
            Self::Balanced | Self::Small => Format::SevenZip,
            Self::Smallest => Format::Zpaq,
        }
    }

    pub fn preset(self) -> Preset {
        match self.format() {
            Format::Zip => Preset::Compatible,
            Format::SevenZip => Preset::Balanced,
            Format::Zpaq => Preset::Extreme,
            _ => Preset::Balanced,
        }
    }

    pub fn level(self) -> u8 {
        match self {
            Self::Fastest => 1,
            Self::Quick => 9,
            Self::Balanced => 3,
            Self::Small => 9,
            Self::Smallest => 3,
        }
    }

    pub fn extension(self) -> &'static str {
        match self.format() {
            Format::Zip => "zip",
            Format::SevenZip => "7z",
            Format::Zpaq => "zpaq",
            _ => "zip",
        }
    }

    pub fn available(self) -> bool {
        self.format() != Format::Zpaq || krat_formats::zpaq_supported()
    }

    pub fn ensure_available(self) -> Result<(), InstallerError> {
        if self.available() {
            Ok(())
        } else {
            Err(InstallerError::input(
                "the Smallest tier needs the optional ZPAQ (libzpaq) feature, which is not available in this build",
            ))
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WelcomePage {
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TermsPage {
    pub title: String,
    pub body: String,
    pub checkbox_label: String,
    #[serde(default = "default_true")]
    pub require_accept: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SideImageMeta {
    pub mime: String,
    pub base64: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SigningInfo {
    pub signer: String,
    pub key_id: String,
    pub public_key: String,
    pub algorithm: String,
    pub signed_at_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScanSummary {
    pub provider: String,
    pub files_scanned: u32,
    pub clean: u32,
    pub unknown: u32,
    pub malicious: u32,
    pub suspicious: u32,
    pub uploaded: u32,
    pub warnings: Vec<String>,
    pub scanned_at_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InstallerManifest {
    pub schema: u32,
    pub product_name: String,
    pub product_version: String,
    pub publisher: String,
    pub install_dir_name: String,
    pub tier: InstallerTier,
    pub payload_format: String,
    pub payload_sha256: String,
    pub payload_size: u64,
    pub payload_file_count: u32,
    pub payload_total_bytes: u64,
    pub welcome: WelcomePage,
    pub terms: TermsPage,
    pub side_image: Option<SideImageMeta>,
    pub signing: SigningInfo,
    pub scan: Option<ScanSummary>,
    pub created_at_unix: u64,
}

impl InstallerManifest {
    /// Validate all manifest fields and embedded assets. This is applied to
    /// both freshly built and untrusted parsed manifests.
    pub fn validate(&self) -> Result<(), InstallerError> {
        if self.schema != 1 {
            return Err(InstallerError::invalid(format!(
                "unsupported installer schema {}",
                self.schema
            )));
        }
        validate_text("product name", &self.product_name, LIMIT_PRODUCT, true)?;
        validate_text(
            "product version",
            &self.product_version,
            LIMIT_VERSION,
            true,
        )?;
        validate_text("publisher", &self.publisher, LIMIT_PUBLISHER, false)?;
        validate_text(
            "default install folder",
            &self.install_dir_name,
            LIMIT_DIR_NAME,
            true,
        )?;
        validate_plain_component(&self.install_dir_name)?;
        validate_text("welcome title", &self.welcome.title, LIMIT_TITLE, true)?;
        validate_text(
            "welcome body",
            &self.welcome.body,
            LIMIT_WELCOME_BODY,
            false,
        )?;
        validate_text("terms title", &self.terms.title, LIMIT_TITLE, true)?;
        validate_text("terms body", &self.terms.body, LIMIT_TERMS_BODY, false)?;
        validate_text(
            "terms checkbox label",
            &self.terms.checkbox_label,
            LIMIT_CHECKBOX,
            self.terms.require_accept,
        )?;
        if self.terms.require_accept && self.terms.body.trim().is_empty() {
            return Err(InstallerError::input(
                "terms body is required when the terms checkbox is required",
            ));
        }
        if self.payload_format != self.tier.extension() {
            return Err(InstallerError::input(format!(
                "payload format '{}' does not match the '{}' tier",
                self.payload_format,
                self.tier.id()
            )));
        }
        if !is_hex_sha256(&self.payload_sha256) {
            return Err(InstallerError::invalid(
                "payload SHA-256 is not a 64-character lowercase hex digest",
            ));
        }
        if self.payload_size == 0 {
            return Err(InstallerError::invalid("payload is empty"));
        }
        if self.signing.signer != SIGNER_NAME {
            return Err(InstallerError::invalid(format!(
                "unsupported signer '{}'",
                self.signing.signer
            )));
        }
        if self.signing.algorithm != SIGNATURE_ALGORITHM {
            return Err(InstallerError::invalid(format!(
                "unsupported signature algorithm '{}'",
                self.signing.algorithm
            )));
        }
        validate_text("signing key id", &self.signing.key_id, 32, true)?;
        if self.signing.public_key.trim().is_empty() || self.signing.public_key.len() > 256 {
            return Err(InstallerError::invalid("invalid signing public key"));
        }
        if let Some(image) = &self.side_image {
            let bytes = decode_side_image(image)?;
            if bytes.is_empty() {
                return Err(InstallerError::input("side image is empty"));
            }
        }
        Ok(())
    }
}

fn validate_text(
    label: &str,
    value: &str,
    max_chars: usize,
    required: bool,
) -> Result<(), InstallerError> {
    if value.chars().any(|c| c == '\0') {
        return Err(InstallerError::input(format!(
            "{label} contains a NUL character"
        )));
    }
    if required && value.trim().is_empty() {
        return Err(InstallerError::input(format!("{label} is required")));
    }
    if value.chars().count() > max_chars {
        return Err(InstallerError::input(format!(
            "{label} must be at most {max_chars} characters"
        )));
    }
    Ok(())
}

pub fn validate_plain_component(value: &str) -> Result<(), InstallerError> {
    if value.contains('/') || value.contains('\\') {
        return Err(InstallerError::input(
            "default install folder must be a single plain folder name",
        ));
    }
    let clean = krat_core::sanitize_entry_path(value)
        .map_err(|err: KratError| InstallerError::input(err.to_string()))?;
    if clean.components().count() != 1 || clean.as_os_str() != value {
        return Err(InstallerError::input(
            "default install folder must be a single plain folder name",
        ));
    }
    Ok(())
}

pub fn is_hex_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && bytes[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        Some("image/png")
    } else if bytes.len() >= 3 && bytes[..3] == [0xFF, 0xD8, 0xFF] {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

pub fn validate_side_image_bytes(
    declared_mime: Option<&str>,
    bytes: &[u8],
) -> Result<&'static str, InstallerError> {
    if bytes.is_empty() {
        return Err(InstallerError::input("side image is empty"));
    }
    if bytes.len() > MAX_SIDE_IMAGE_BYTES {
        return Err(InstallerError::input(format!(
            "side image is {} bytes; the maximum is {} bytes",
            bytes.len(),
            MAX_SIDE_IMAGE_BYTES
        )));
    }
    let detected = detect_image_mime(bytes)
        .ok_or_else(|| InstallerError::input("side image must be a PNG, JPEG or WebP image"))?;
    if let Some(mime) = declared_mime.filter(|m| !m.trim().is_empty()) {
        if mime.trim().to_ascii_lowercase() != detected {
            return Err(InstallerError::input(format!(
                "side image type '{mime}' does not match its {detected} content"
            )));
        }
    }
    Ok(detected)
}

pub fn make_side_image_meta(
    declared_mime: Option<&str>,
    bytes: &[u8],
) -> Result<SideImageMeta, InstallerError> {
    let mime = validate_side_image_bytes(declared_mime, bytes)?;
    let base64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(SideImageMeta {
        mime: mime.to_string(),
        base64,
        sha256: sha256_hex(bytes),
        size: bytes.len() as u64,
    })
}

pub fn decode_side_image(image: &SideImageMeta) -> Result<Vec<u8>, InstallerError> {
    if !matches!(
        image.mime.as_str(),
        "image/png" | "image/jpeg" | "image/webp"
    ) {
        return Err(InstallerError::input(format!(
            "unsupported side image type '{}'",
            image.mime
        )));
    }
    if image.base64.len() > (MAX_SIDE_IMAGE_BYTES / 3 + 1) * 4 + 8 {
        return Err(InstallerError::input("side image is too large"));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(image.base64.as_bytes())
        .map_err(|_| InstallerError::invalid("side image is not valid base64"))?;
    validate_side_image_bytes(Some(&image.mime), &bytes)?;
    if bytes.len() as u64 != image.size {
        return Err(InstallerError::invalid(
            "side image size does not match its metadata",
        ));
    }
    if sha256_hex(&bytes) != image.sha256 {
        return Err(InstallerError::invalid(
            "side image checksum does not match its metadata",
        ));
    }
    Ok(bytes)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex(&digest)
}

pub fn sha256_reader<R: Read>(mut reader: R) -> Result<(String, u64), InstallerError> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((hex(&hasher.finalize()), total))
}

pub fn sha256_file(path: &Path) -> Result<(String, u64), InstallerError> {
    let file = std::fs::File::open(path)?;
    sha256_reader(file)
}

pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}
