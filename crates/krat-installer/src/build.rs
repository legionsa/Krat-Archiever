use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use krat_core::{
    analyze_paths, collect_sources, AnalyzeOptions, CancelToken, CreateOptions, Preset,
    ProgressSink,
};
use serde::{Deserialize, Serialize};

use crate::av::{scan_files, ScanFile, ScanOptions};
use crate::error::InstallerError;
use crate::fs_util::{unique_temp_in, TempGuard};
use crate::model::{
    make_side_image_meta, now_unix, InstallerManifest, InstallerTier, ScanSummary, SideImageMeta,
    TermsPage, WelcomePage,
};
use crate::package::{emit_progress, write_package};
use crate::sign::{
    verify_manifest_signature, SignatureVerification, SigningIdentity, SigningIdentityInfo,
};

#[derive(Debug, Clone)]
pub struct SideImageInput {
    pub mime: Option<String>,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct BuildRequest {
    pub sources: Vec<PathBuf>,
    pub output: PathBuf,
    pub product_name: String,
    pub product_version: String,
    pub publisher: String,
    pub install_dir_name: String,
    pub tier: InstallerTier,
    pub welcome_title: String,
    pub welcome_body: String,
    pub terms_title: String,
    pub terms_body: String,
    pub terms_checkbox_label: String,
    pub require_accept: bool,
    pub side_image: Option<SideImageInput>,
    pub scan: ScanOptions,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildReport {
    pub output: String,
    pub package_size: u64,
    pub payload_size: u64,
    pub payload_sha256: String,
    pub payload_file_count: u32,
    pub payload_total_bytes: u64,
    pub tier: InstallerTier,
    pub compression_label: String,
    pub scan: Option<ScanSummary>,
    pub verification: SignatureVerification,
    pub identity: SigningIdentityInfo,
    pub side_image_size: Option<u64>,
    pub elapsed_ms: u64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TierEstimate {
    pub tier: InstallerTier,
    pub id: String,
    pub label: String,
    pub tagline: String,
    pub pack_speed: String,
    pub install_speed: String,
    pub available: bool,
    pub estimated_bytes: u64,
    pub ratio: f64,
    pub compress_ram_mb: f64,
    pub extract_ram_mb: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallerEstimateReport {
    pub total_bytes: u64,
    pub files: u64,
    pub dirs: u64,
    pub tiers: Vec<TierEstimate>,
    pub warnings: Vec<String>,
}

fn output_inside_source(sources: &[PathBuf], output: &Path) -> Result<bool, InstallerError> {
    let output_abs = std::path::absolute(output)?;
    for source in sources {
        let metadata = fs::metadata(source).map_err(|err| {
            InstallerError::input(format!("cannot read source {}: {err}", source.display()))
        })?;
        if metadata.is_dir() {
            let source_canon = fs::canonicalize(source)?;
            // Resolve the existing parent of the output so symlinked parents
            // cannot hide the output inside a source folder.
            let mut probe = output_abs.clone();
            loop {
                if let Ok(canon) = fs::canonicalize(&probe) {
                    if canon.starts_with(&source_canon) {
                        return Ok(true);
                    }
                    break;
                }
                if !probe.pop() {
                    break;
                }
            }
        } else {
            let source_abs = std::path::absolute(source)?;
            if output_abs == source_abs {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Estimate installer size and pack/extract costs for every tier using the
/// same sampled analyzer as the main compressor.
pub fn estimate_installer(sources: &[PathBuf]) -> Result<InstallerEstimateReport, InstallerError> {
    if sources.is_empty() {
        return Err(InstallerError::input(
            "choose at least one file or folder to install",
        ));
    }
    let options = AnalyzeOptions {
        progress: ProgressSink::none(),
        cancel: CancelToken::new(),
        ..AnalyzeOptions::default()
    };
    let report = analyze_paths(sources, &options)?;
    let mut tiers = Vec::new();
    for tier in InstallerTier::ALL {
        let base_preset = match tier {
            InstallerTier::Fastest | InstallerTier::Quick => Preset::Compatible,
            InstallerTier::Balanced | InstallerTier::Small => Preset::Balanced,
            InstallerTier::Smallest => Preset::Extreme,
        };
        let base = report
            .estimates
            .iter()
            .find(|estimate| estimate.preset == base_preset);
        let (estimated_bytes, compress_ram_mb, extract_ram_mb) = match base {
            Some(estimate) => {
                let adjusted =
                    (estimate.estimated_bytes as f64 * tier.estimate_factor()).round() as u64;
                (
                    adjusted.max(1),
                    estimate.compress_ram_mb,
                    estimate.extract_ram_mb,
                )
            }
            None => (report.total_bytes.max(1), 0.0, 0.0),
        };
        let ratio = if report.total_bytes > 0 {
            ((estimated_bytes as f64 / report.total_bytes as f64) * 10000.0).round() / 10000.0
        } else {
            0.0
        };
        tiers.push(TierEstimate {
            tier,
            id: tier.id().to_string(),
            label: tier.label().to_string(),
            tagline: tier.tagline().to_string(),
            pack_speed: tier.pack_speed().to_string(),
            install_speed: tier.install_speed().to_string(),
            available: tier.available(),
            estimated_bytes,
            ratio,
            compress_ram_mb,
            extract_ram_mb,
        });
    }
    Ok(InstallerEstimateReport {
        total_bytes: report.total_bytes,
        files: report.files,
        dirs: report.dirs,
        tiers,
        warnings: report.warnings,
    })
}

/// Build, scan, pack, sign and atomically write a `.kratinst` package.
pub fn build_installer(
    request: &BuildRequest,
    signer: &SigningIdentity,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<BuildReport, InstallerError> {
    let started = Instant::now();
    if request.sources.is_empty() {
        return Err(InstallerError::input(
            "choose at least one file or folder to include in the installer",
        ));
    }
    if request.output.as_os_str().is_empty() {
        return Err(InstallerError::input(
            "choose where to save the .kratinst installer",
        ));
    }
    request.tier.ensure_available()?;
    if let Some(parent) = request.output.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    if output_inside_source(&request.sources, &request.output)? {
        return Err(InstallerError::input(
            "the installer output cannot be placed inside a selected source folder",
        ));
    }

    let collection = collect_sources(&request.sources, &request.output)?;
    if collection.entries.is_empty() {
        return Err(InstallerError::input(
            "the selected sources contain nothing",
        ));
    }
    let side_image: Option<SideImageMeta> = match &request.side_image {
        Some(input) => Some(make_side_image_meta(input.mime.as_deref(), &input.bytes)?),
        None => None,
    };

    let mut warnings = collection.skipped.clone();
    let scan_files_list: Vec<ScanFile> = collection
        .entries
        .iter()
        .filter(|entry| !entry.is_dir)
        .map(|entry| ScanFile {
            source_path: entry.source_path.clone(),
            archive_path: entry.archive_path.clone(),
        })
        .collect();
    let scan_summary = scan_files(&scan_files_list, &request.scan, progress, cancel)?;
    if scan_summary.is_none() {
        warnings.push(
            "Cloud antivirus scan was disabled for this build; the files were not checked with VirusTotal."
                .into(),
        );
    }
    if cancel.is_cancelled() {
        return Err(InstallerError::Cancelled);
    }

    let output_parent = request
        .output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let (payload_path, payload_file) = unique_temp_in(
        output_parent,
        "krat-installer-payload",
        Some(request.tier.extension()),
    )?;
    drop(payload_file);
    fs::remove_file(&payload_path)?;
    let _payload_guard = TempGuard::new(payload_path.clone());

    emit_progress(
        progress,
        "installer",
        &format!("Packing payload · {}", request.tier.label()),
        0,
        collection.total_bytes,
        None,
        0,
        collection.file_count,
        started.elapsed(),
    );
    let mut create_options = CreateOptions::new(
        request.sources.clone(),
        payload_path.clone(),
        request.tier.format(),
    );
    create_options.preset = request.tier.preset();
    create_options.level = Some(request.tier.level());
    let create_report =
        krat_formats::create_archive(&create_options, progress, cancel).map_err(|err| {
            if matches!(err, krat_core::KratError::Cancelled) {
                InstallerError::Cancelled
            } else {
                InstallerError::Krat(err)
            }
        })?;
    warnings.extend(create_report.warnings.iter().cloned());
    tighten_temp_permissions(&payload_path)?;
    let (payload_sha256, payload_size) = crate::model::sha256_file(&payload_path)?;
    if payload_size == 0 {
        return Err(InstallerError::invalid("packed payload is empty"));
    }

    emit_progress(
        progress,
        "installer",
        "Signing installer with Krat Archiver",
        payload_size,
        payload_size,
        None,
        collection.file_count,
        collection.file_count,
        started.elapsed(),
    );
    let manifest = InstallerManifest {
        schema: 1,
        product_name: request.product_name.trim().to_string(),
        product_version: request.product_version.trim().to_string(),
        publisher: request.publisher.trim().to_string(),
        install_dir_name: request.install_dir_name.trim().to_string(),
        tier: request.tier,
        payload_format: request.tier.extension().to_string(),
        payload_sha256,
        payload_size,
        payload_file_count: collection.file_count,
        payload_total_bytes: collection.total_bytes,
        welcome: WelcomePage {
            title: request.welcome_title.trim().to_string(),
            body: request.welcome_body.clone(),
        },
        terms: TermsPage {
            title: request.terms_title.trim().to_string(),
            body: request.terms_body.clone(),
            checkbox_label: request.terms_checkbox_label.trim().to_string(),
            require_accept: request.require_accept,
        },
        side_image,
        signing: signer.signing_info(),
        scan: scan_summary.clone(),
        created_at_unix: now_unix(),
    };
    manifest.validate()?;
    let manifest_bytes = serde_json::to_vec(&manifest)
        .map_err(|err| InstallerError::invalid(format!("could not serialize manifest: {err}")))?;
    let signature_text = signer.sign(&manifest_bytes)?;
    let verification = verify_manifest_signature(
        &manifest,
        &manifest_bytes,
        &signature_text,
        Some(signer.public_key_base64()),
    )?;
    write_package(
        &request.output,
        &manifest_bytes,
        &signature_text,
        &payload_path,
    )?;
    let package_size = fs::metadata(&request.output)?.len();
    emit_progress(
        progress,
        "installer",
        "Installer signed and ready",
        payload_size.max(1),
        payload_size.max(1),
        None,
        collection.file_count,
        collection.file_count,
        started.elapsed(),
    );

    Ok(BuildReport {
        output: request.output.to_string_lossy().to_string(),
        package_size,
        payload_size,
        payload_sha256: manifest.payload_sha256.clone(),
        payload_file_count: manifest.payload_file_count,
        payload_total_bytes: manifest.payload_total_bytes,
        tier: request.tier,
        compression_label: request.tier.label().to_string(),
        scan: scan_summary,
        verification,
        identity: signer.public_info(None),
        side_image_size: manifest.side_image.as_ref().map(|image| image.size),
        elapsed_ms: started.elapsed().as_millis() as u64,
        warnings,
    })
}

fn tighten_temp_permissions(path: &Path) -> Result<(), InstallerError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[allow(dead_code)]
fn _assert_io_write<T: Write>() {}
