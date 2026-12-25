use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use krat_core::{CancelToken, ExtractOptions, Progress, ProgressSink};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::InstallerError;
use crate::fs_util::{replace_file, unique_temp_in, write_atomic, TempGuard};
use crate::model::{
    decode_side_image, now_unix, InstallerManifest, MAX_MANIFEST_BYTES, MAX_SIGNATURE_BYTES,
    PACKAGE_MAGIC, PACKAGE_VERSION,
};
use crate::sign::{verify_manifest_signature, SignatureVerification};

const HEADER_LEN: usize = 8 + 1 + 4 + 4;
const PAYLOAD_EXT: &str = "krat-installer-payload";
const RECEIPT_FILE: &str = ".krat-installer-receipt.json";

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_progress(
    sink: &ProgressSink,
    kind: &str,
    stage: &str,
    bytes_done: u64,
    bytes_total: u64,
    current_path: Option<&str>,
    files_done: u32,
    files_total: u32,
    elapsed: Duration,
) {
    let elapsed_secs = elapsed.as_secs_f64();
    let throughput_bps = if elapsed_secs > 0.0 {
        bytes_done as f64 / elapsed_secs
    } else {
        0.0
    };
    let eta_secs = if bytes_total > bytes_done && throughput_bps > 0.0 {
        Some((bytes_total - bytes_done) as f64 / throughput_bps)
    } else {
        None
    };
    sink.emit(Progress {
        kind: kind.to_string(),
        stage: stage.to_string(),
        current_path: current_path.map(str::to_string),
        bytes_done,
        bytes_total,
        files_done,
        files_total,
        throughput_bps,
        eta_secs,
        elapsed_secs,
        message: None,
    });
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageInfo {
    pub package_path: String,
    pub package_size: u64,
    pub manifest: InstallerManifest,
    pub verification: SignatureVerification,
    pub side_image_data_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallReport {
    pub product_name: String,
    pub product_version: String,
    pub publisher: String,
    pub destination: String,
    pub files_extracted: u32,
    pub dirs_created: u32,
    pub bytes_written: u64,
    pub entries_skipped: u32,
    pub payload_sha256: String,
    pub signer: String,
    pub key_id: String,
    pub trusted: bool,
    pub receipt_path: String,
    pub warnings: Vec<String>,
}

struct ParsedPackage {
    manifest: InstallerManifest,
    manifest_bytes: Vec<u8>,
    signature: String,
    payload_offset: u64,
    file_len: u64,
}

fn parse_header(file: &mut File) -> Result<ParsedPackage, InstallerError> {
    let file_len = file.metadata()?.len();
    if file_len < HEADER_LEN as u64 {
        return Err(InstallerError::invalid(
            "generated package is too small to be a Krat installer",
        ));
    }
    let mut magic = [0u8; 8];
    file.read_exact(&mut magic)?;
    if &magic != PACKAGE_MAGIC {
        return Err(InstallerError::invalid("bad installer signature magic"));
    }
    let mut version = [0u8; 1];
    file.read_exact(&mut version)?;
    if version[0] != PACKAGE_VERSION {
        return Err(InstallerError::invalid(format!(
            "unsupported installer package version {}",
            version[0]
        )));
    }
    let mut len_buf = [0u8; 4];
    file.read_exact(&mut len_buf)?;
    let manifest_len = u32::from_le_bytes(len_buf) as usize;
    file.read_exact(&mut len_buf)?;
    let signature_len = u32::from_le_bytes(len_buf) as usize;
    if manifest_len == 0 || manifest_len > MAX_MANIFEST_BYTES {
        return Err(InstallerError::invalid(format!(
            "manifest length {manifest_len} is out of range"
        )));
    }
    if signature_len == 0 || signature_len > MAX_SIGNATURE_BYTES {
        return Err(InstallerError::invalid(format!(
            "signature length {signature_len} is out of range"
        )));
    }
    let payload_offset = HEADER_LEN
        .checked_add(manifest_len)
        .and_then(|n| n.checked_add(signature_len))
        .ok_or_else(|| InstallerError::invalid("package header lengths overflow"))?;
    if file_len < payload_offset as u64 {
        return Err(InstallerError::invalid(
            "package is truncated before its payload",
        ));
    }
    let mut manifest_bytes = vec![0u8; manifest_len];
    file.read_exact(&mut manifest_bytes)?;
    let mut signature_bytes = vec![0u8; signature_len];
    file.read_exact(&mut signature_bytes)?;
    let signature = String::from_utf8(signature_bytes)
        .map_err(|_| InstallerError::invalid("signature block is not UTF-8"))?;
    let manifest: InstallerManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|err| InstallerError::invalid(format!("manifest JSON is invalid: {err}")))?;
    manifest.validate().map_err(|err| match err {
        InstallerError::InvalidInput(message) => InstallerError::invalid(message),
        other => other,
    })?;
    let payload_size = file_len - payload_offset as u64;
    if payload_size != manifest.payload_size {
        return Err(InstallerError::invalid(format!(
            "payload size mismatch: package has {payload_size} bytes, manifest declares {}",
            manifest.payload_size
        )));
    }
    Ok(ParsedPackage {
        manifest,
        manifest_bytes,
        signature,
        payload_offset: payload_offset as u64,
        file_len,
    })
}

fn verify_parsed_signature(
    parsed: &ParsedPackage,
    local_public_key: Option<&str>,
) -> Result<SignatureVerification, InstallerError> {
    verify_manifest_signature(
        &parsed.manifest,
        &parsed.manifest_bytes,
        &parsed.signature,
        local_public_key,
    )
}

fn verify_payload_file(
    file: &mut File,
    parsed: &ParsedPackage,
    progress: &ProgressSink,
    cancel: &CancelToken,
    stage: &str,
) -> Result<(), InstallerError> {
    file.seek(SeekFrom::Start(parsed.payload_offset))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut done = 0u64;
    let started = Instant::now();
    let total = parsed.manifest.payload_size;
    while done < total {
        if cancel.is_cancelled() {
            return Err(InstallerError::Cancelled);
        }
        let want = ((total - done) as usize).min(buf.len());
        let n = file.read(&mut buf[..want])?;
        if n == 0 {
            return Err(InstallerError::invalid("payload ended unexpectedly"));
        }
        hasher.update(&buf[..n]);
        done += n as u64;
        emit_progress(
            progress,
            "installer",
            stage,
            done,
            total,
            None,
            0,
            0,
            started.elapsed(),
        );
    }
    let actual = crate::model::hex(&hasher.finalize());
    if actual != parsed.manifest.payload_sha256 {
        return Err(InstallerError::BadSignature(format!(
            "payload SHA-256 mismatch (expected {}, got {actual}); the installer was modified after signing",
            parsed.manifest.payload_sha256
        )));
    }
    Ok(())
}

/// Open, fully verify and describe an installer package without installing.
pub fn inspect_package(
    package: &Path,
    local_public_key: Option<&str>,
) -> Result<PackageInfo, InstallerError> {
    let mut file = File::open(package)?;
    let parsed = parse_header(&mut file)?;
    let verification = verify_parsed_signature(&parsed, local_public_key)?;
    if let Some(image) = &parsed.manifest.side_image {
        decode_side_image(image)?;
    }
    verify_payload_file(
        &mut file,
        &parsed,
        &ProgressSink::none(),
        &CancelToken::new(),
        "Verifying installer package",
    )?;
    let side_image_data_url = parsed
        .manifest
        .side_image
        .as_ref()
        .map(|image| format!("data:{};base64,{}", image.mime, image.base64));
    Ok(PackageInfo {
        package_path: package.to_string_lossy().to_string(),
        package_size: parsed.file_len,
        manifest: parsed.manifest,
        verification,
        side_image_data_url,
    })
}

pub fn default_install_destination(manifest: &InstallerManifest, home: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        home.join("Applications").join(&manifest.install_dir_name)
    }
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Local"));
        base.join("Programs").join(&manifest.install_dir_name)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        home.join(".local")
            .join("share")
            .join(&manifest.install_dir_name)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstallReceipt {
    product_name: String,
    product_version: String,
    publisher: String,
    destination: String,
    payload_sha256: String,
    signer: String,
    key_id: String,
    installed_at_unix: u64,
    files_extracted: u32,
    bytes_written: u64,
}

/// Verify an installer package and extract its payload into `destination`.
pub fn install_package(
    package: &Path,
    destination: &Path,
    accept_terms: bool,
    local_public_key: Option<&str>,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<InstallReport, InstallerError> {
    if destination.as_os_str().is_empty() {
        return Err(InstallerError::input(
            "choose an installation folder before installing",
        ));
    }
    let mut file = File::open(package)?;
    let parsed = parse_header(&mut file)?;
    let verification = verify_parsed_signature(&parsed, local_public_key)?;
    if let Some(image) = &parsed.manifest.side_image {
        decode_side_image(image)?;
    }
    if parsed.manifest.terms.require_accept && !accept_terms {
        return Err(InstallerError::TermsNotAccepted);
    }
    if let Ok(meta) = fs::symlink_metadata(destination) {
        if !meta.is_dir() {
            return Err(InstallerError::input(format!(
                "installation destination is not a folder: {}",
                destination.display()
            )));
        }
    }
    fs::create_dir_all(destination)?;
    let canonical_dest = fs::canonicalize(destination)?;
    if canonical_dest.parent().is_none() {
        return Err(InstallerError::input(
            "refusing to install directly into a filesystem root",
        ));
    }

    // Copy the payload to a private temp file while hashing it. The extension
    // matches the archive format (libzpaq requires .zpaq).
    let started = Instant::now();
    let (temp_path, mut temp_file) = unique_temp_in(
        &std::env::temp_dir(),
        PAYLOAD_EXT,
        Some(parsed.manifest.tier.extension()),
    )?;
    let _guard = TempGuard::new(temp_path.clone());
    file.seek(SeekFrom::Start(parsed.payload_offset))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut copied = 0u64;
    let total = parsed.manifest.payload_size;
    while copied < total {
        if cancel.is_cancelled() {
            return Err(InstallerError::Cancelled);
        }
        let want = ((total - copied) as usize).min(buf.len());
        let n = file.read(&mut buf[..want])?;
        if n == 0 {
            return Err(InstallerError::invalid("payload ended unexpectedly"));
        }
        hasher.update(&buf[..n]);
        temp_file.write_all(&buf[..n])?;
        copied += n as u64;
        emit_progress(
            progress,
            "installer",
            "Verifying installer payload",
            copied,
            total,
            None,
            0,
            parsed.manifest.payload_file_count,
            started.elapsed(),
        );
    }
    temp_file.flush()?;
    drop(temp_file);
    let actual = crate::model::hex(&hasher.finalize());
    if actual != parsed.manifest.payload_sha256 {
        return Err(InstallerError::BadSignature(format!(
            "payload SHA-256 mismatch (expected {}, got {actual}); the installer was modified after signing",
            parsed.manifest.payload_sha256
        )));
    }

    emit_progress(
        progress,
        "installer",
        "Extracting application files",
        0,
        parsed.manifest.payload_total_bytes,
        None,
        0,
        parsed.manifest.payload_file_count,
        started.elapsed(),
    );
    let mut options = ExtractOptions::new(canonical_dest.clone());
    options.overwrite = true;
    options.conflict = krat_core::ConflictPolicy::Overwrite;
    options.limits.allow_symlinks = false;
    let extract = krat_formats::extract_archive(&temp_path, None, &options, progress, cancel)?;

    let receipt_path = canonical_dest.join(RECEIPT_FILE);
    let receipt = InstallReceipt {
        product_name: parsed.manifest.product_name.clone(),
        product_version: parsed.manifest.product_version.clone(),
        publisher: parsed.manifest.publisher.clone(),
        destination: canonical_dest.to_string_lossy().to_string(),
        payload_sha256: parsed.manifest.payload_sha256.clone(),
        signer: parsed.manifest.signing.signer.clone(),
        key_id: parsed.manifest.signing.key_id.clone(),
        installed_at_unix: now_unix(),
        files_extracted: extract.files_extracted,
        bytes_written: extract.bytes_written,
    };
    let receipt_bytes = serde_json::to_vec_pretty(&receipt).map_err(|err| {
        InstallerError::InvalidPackage(format!("receipt serialization failed: {err}"))
    })?;
    write_atomic(&receipt_path, &receipt_bytes)?;

    emit_progress(
        progress,
        "installer",
        "Installation complete",
        parsed.manifest.payload_total_bytes.max(1),
        parsed.manifest.payload_total_bytes.max(1),
        None,
        parsed.manifest.payload_file_count,
        parsed.manifest.payload_file_count,
        started.elapsed(),
    );

    Ok(InstallReport {
        product_name: parsed.manifest.product_name,
        product_version: parsed.manifest.product_version,
        publisher: parsed.manifest.publisher,
        destination: canonical_dest.to_string_lossy().to_string(),
        files_extracted: extract.files_extracted,
        dirs_created: extract.dirs_created,
        bytes_written: extract.bytes_written,
        entries_skipped: extract.entries_skipped,
        payload_sha256: parsed.manifest.payload_sha256,
        signer: verification.signer,
        key_id: verification.key_id,
        trusted: verification.trusted,
        receipt_path: receipt_path.to_string_lossy().to_string(),
        warnings: extract.warnings,
    })
}

/// Package a prebuilt payload plus manifest bytes into a signed installer
/// container written atomically to `output_path`.
pub(crate) fn write_package(
    output_path: &Path,
    manifest_bytes: &[u8],
    signature_text: &str,
    payload_path: &Path,
) -> Result<(), InstallerError> {
    let manifest_len = u32::try_from(manifest_bytes.len())
        .map_err(|_| InstallerError::input("manifest is too large"))?;
    let signature_bytes = signature_text.as_bytes();
    let signature_len = u32::try_from(signature_bytes.len())
        .map_err(|_| InstallerError::input("signature is too large"))?;
    if manifest_len as usize > MAX_MANIFEST_BYTES || signature_len as usize > MAX_SIGNATURE_BYTES {
        return Err(InstallerError::input("installer header exceeds limits"));
    }
    let parent = output_path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let (temp_path, mut out) = unique_temp_in(parent, "krat-installer-build", Some("tmp"))?;
    let _guard = TempGuard::new(temp_path.clone());
    let result = (|| -> Result<(), InstallerError> {
        out.write_all(PACKAGE_MAGIC)?;
        out.write_all(&[PACKAGE_VERSION])?;
        out.write_all(&manifest_len.to_le_bytes())?;
        out.write_all(&signature_len.to_le_bytes())?;
        out.write_all(manifest_bytes)?;
        out.write_all(signature_bytes)?;
        let mut payload = File::open(payload_path)?;
        std::io::copy(&mut payload, &mut out)?;
        out.flush()?;
        out.sync_all()?;
        drop(out);
        replace_file(&temp_path, output_path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}
