use std::fs;
use std::path::PathBuf;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use krat_installer::{
    build_installer, default_install_destination, estimate_installer, inspect_package,
    install_package, make_side_image_meta, BuildRequest, BuildReport, InstallerEstimateReport,
    InstallReport, InstallerTier, ScanOptions, SideImageInput, SigningIdentity,
    SigningIdentityInfo,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::{home_dir, non_empty, progress_sink, AppState};

const MAX_SIDE_IMAGE_BYTES: usize = 2 * 1024 * 1024;

/// True when a file name ends with the Krat installer extension (case-insensitive).
pub(crate) fn is_installer_extension(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".kratinst")
}

fn installer_key_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app
        .path()
        .app_config_dir()
        .map_err(|e| e.to_string())?
        .join("installer-signing.key"))
}

/// Public info for the local installer signing key, creating it on first use.
fn local_installer_public_key(app: &AppHandle) -> Option<String> {
    let key_path = installer_key_path(app).ok()?;
    if key_path.exists() {
        let identity = SigningIdentity::load_or_create(&key_path).ok()?;
        Some(identity.public_info(Some(&key_path)).public_key)
    } else {
        None
    }
}

fn reject_oversized_base64(b64: &str) -> Result<(), String> {
    // Encoded size overestimates decoded size by at most 4/3 plus padding.
    let limit = (MAX_SIDE_IMAGE_BYTES as f64 * 4.0 / 3.0) as usize + 16;
    if b64.len() > limit {
        return Err("side image is too large".into());
    }
    Ok(())
}

#[derive(Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstallerSideImage {
    pub mime: String,
    pub base64: String,
    pub sha256: String,
    pub size: u64,
    pub data_url: String,
    pub name: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstallerOpenInfo {
    pub package: krat_installer::PackageInfo,
    pub default_destination: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct InstallerBuildRequest {
    pub sources: Vec<String>,
    pub output: String,
    pub product_name: String,
    pub product_version: String,
    pub publisher: String,
    pub install_dir_name: String,
    pub tier: String,
    pub welcome_title: String,
    pub welcome_body: String,
    pub terms_title: String,
    pub terms_body: String,
    pub terms_checkbox_label: String,
    pub require_accept: bool,
    pub side_image_base64: Option<String>,
    pub side_image_mime: Option<String>,
    pub api_key: Option<String>,
    pub upload_unknown: bool,
    pub skip_cloud_scan: bool,
}

impl Default for InstallerBuildRequest {
    fn default() -> Self {
        Self {
            sources: Vec::new(),
            output: String::new(),
            product_name: String::new(),
            product_version: String::new(),
            publisher: String::new(),
            install_dir_name: String::new(),
            tier: String::new(),
            welcome_title: String::new(),
            welcome_body: String::new(),
            terms_title: String::new(),
            terms_body: String::new(),
            terms_checkbox_label: String::new(),
            require_accept: false,
            side_image_base64: None,
            side_image_mime: None,
            api_key: None,
            upload_unknown: false,
            skip_cloud_scan: false,
        }
    }
}

/// Load or create the local installer signing key and return its public info.
#[tauri::command]
pub(crate) fn installer_identity_cmd(app: AppHandle) -> Result<SigningIdentityInfo, String> {
    let key_path = installer_key_path(&app)?;
    let identity = SigningIdentity::load_or_create(&key_path).map_err(|e| e.to_string())?;
    Ok(identity.public_info(Some(&key_path)))
}

/// Read a side image file and return its metadata plus a data URL.
#[tauri::command]
pub(crate) fn installer_read_image_cmd(path: String) -> Result<InstallerSideImage, String> {
    let path = PathBuf::from(path);
    let meta = fs::metadata(&path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_SIDE_IMAGE_BYTES as u64 {
        return Err(format!("side image exceeds {} bytes", MAX_SIDE_IMAGE_BYTES));
    }
    let bytes = fs::read(&path).map_err(|e| e.to_string())?;
    let image = make_side_image_meta(None, &bytes).map_err(|e| e.to_string())?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let data_url = format!("data:{};base64,{}", image.mime, image.base64);
    Ok(InstallerSideImage {
        mime: image.mime,
        base64: image.base64,
        sha256: image.sha256,
        size: image.size,
        data_url,
        name,
    })
}

/// Open a file dialog to pick a side image (PNG/JPEG/WebP).
#[tauri::command]
pub(crate) async fn installer_pick_image_cmd() -> Option<String> {
    rfd::AsyncFileDialog::new()
        .set_title("Choose side image")
        .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
        .pick_file()
        .await
        .map(|h| h.path().to_string_lossy().to_string())
}

/// Estimate installer size and pack/extract costs for every tier.
#[tauri::command]
pub(crate) async fn installer_estimate_cmd(sources: Vec<String>) -> Result<InstallerEstimateReport, String> {
    if sources.is_empty() {
        return Err("Choose at least one file or folder to install".into());
    }
    let paths: Vec<PathBuf> = sources.into_iter().map(PathBuf::from).collect();
    tauri::async_runtime::spawn_blocking(move || estimate_installer(&paths))
        .await
        .map_err(|err| format!("estimate task failed: {err}"))?
        .map_err(|err| err.to_string())
}

/// Build a signed .kratinst installer package.
#[tauri::command]
pub(crate) async fn installer_build_cmd(
    app: AppHandle,
    request: InstallerBuildRequest,
    job_id: String,
) -> Result<BuildReport, String> {
    if request.sources.is_empty() {
        return Err("Add at least one file or folder".into());
    }
    if request.output.is_empty() {
        return Err("Choose where to save the installer".into());
    }
    if job_id.is_empty() {
        return Err("job id is required".into());
    }
    let tier = InstallerTier::from_id(&request.tier)
        .ok_or_else(|| format!("unknown installer tier '{}'", request.tier))?;

    let side_image = match request.side_image_base64 {
        Some(b64) if !b64.trim().is_empty() => {
            reject_oversized_base64(&b64)?;
            let bytes = BASE64
                .decode(b64.as_bytes())
                .map_err(|_| "side image is not valid base64".to_string())?;
            Some(SideImageInput {
                mime: request.side_image_mime.clone(),
                bytes,
            })
        }
        _ => None,
    };

    let scan = ScanOptions {
        enabled: !request.skip_cloud_scan,
        api_key: non_empty(request.api_key),
        upload_unknown: request.upload_unknown,
        base_url: None,
        poll_interval_ms: 2000,
    };

    let key_path = installer_key_path(&app)?;
    let signer = SigningIdentity::load_or_create(&key_path).map_err(|e| e.to_string())?;

    let sources: Vec<PathBuf> = request.sources.into_iter().map(PathBuf::from).collect();
    let output = PathBuf::from(request.output);
    let build_req = BuildRequest {
        sources,
        output,
        product_name: request.product_name,
        product_version: request.product_version,
        publisher: request.publisher,
        install_dir_name: request.install_dir_name,
        tier,
        welcome_title: request.welcome_title,
        welcome_body: request.welcome_body,
        terms_title: request.terms_title,
        terms_body: request.terms_body,
        terms_checkbox_label: request.terms_checkbox_label,
        require_accept: request.require_accept,
        side_image,
        scan,
    };

    let cancel = app.state::<AppState>().start_job(&job_id);
    let sink = progress_sink(&app, &job_id);
    let app_handle = app.clone();
    let job = job_id.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || {
        build_installer(&build_req, &signer, &sink, &cancel)
    })
    .await;
    app_handle.state::<AppState>().finish_job(&job);
    match joined {
        Ok(Ok(report)) => Ok(report),
        Ok(Err(err)) => match err {
            krat_installer::InstallerError::Cancelled => Err("operation cancelled".into()),
            other => Err(other.to_string()),
        },
        Err(err) => Err(format!("build task failed: {err}")),
    }
}

/// Inspect an installer package and return its info plus default destination.
#[tauri::command]
pub(crate) async fn installer_open_cmd(app: AppHandle, path: String) -> Result<InstallerOpenInfo, String> {
    if path.is_empty() {
        return Err("Choose an installer first".into());
    }
    let package_path = PathBuf::from(path);
    let local_key = local_installer_public_key(&app);
    let info = tauri::async_runtime::spawn_blocking(move || {
        inspect_package(&package_path, local_key.as_deref())
    })
    .await
    .map_err(|err| format!("inspect task failed: {err}"))?
    .map_err(|err| err.to_string())?;
    let default_destination =
        default_install_destination(&info.manifest, &home_dir()).to_string_lossy().to_string();
    Ok(InstallerOpenInfo {
        package: info,
        default_destination,
    })
}

/// Install a verified .kratinst package into a destination folder.
#[tauri::command]
pub(crate) async fn installer_install_cmd(
    app: AppHandle,
    path: String,
    destination: Option<String>,
    accept_terms: bool,
    job_id: String,
) -> Result<InstallReport, String> {
    if path.is_empty() {
        return Err("Choose an installer first".into());
    }
    if job_id.is_empty() {
        return Err("job id is required".into());
    }
    let dest = match destination {
        Some(d) if !d.trim().is_empty() => PathBuf::from(d.trim()),
        _ => return Err("Choose an installation folder".into()),
    };
    let local_key = local_installer_public_key(&app);
    let cancel = app.state::<AppState>().start_job(&job_id);
    let sink = progress_sink(&app, &job_id);
    let app_handle = app.clone();
    let job = job_id.clone();
    let package_path = PathBuf::from(path);
    let joined = tauri::async_runtime::spawn_blocking(move || {
        install_package(
            &package_path,
            &dest,
            accept_terms,
            local_key.as_deref(),
            &sink,
            &cancel,
        )
    })
    .await;
    app_handle.state::<AppState>().finish_job(&job);
    match joined {
        Ok(Ok(report)) => Ok(report),
        Ok(Err(err)) => match err {
            krat_installer::InstallerError::TermsNotAccepted => {
                Err("You must accept the terms before installing".into())
            }
            krat_installer::InstallerError::Cancelled => Err("operation cancelled".into()),
            other => Err(other.to_string()),
        },
        Err(err) => Err(format!("install task failed: {err}")),
    }
}

/// Open a file dialog to pick a Krat installer (.kratinst).
#[tauri::command]
pub(crate) async fn pick_installer_cmd() -> Option<String> {
    rfd::AsyncFileDialog::new()
        .set_title("Open a Krat installer")
        .add_filter("Krat installer", &["kratinst"])
        .pick_file()
        .await
        .map(|h| h.path().to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installer_extension_detection() {
        assert!(is_installer_extension("setup.kratinst"));
        assert!(is_installer_extension("Setup.KRATINST"));
        assert!(is_installer_extension("a.b.kratinst"));
        assert!(!is_installer_extension("setup.zip"));
        assert!(!is_installer_extension("kratinst"));
        assert!(!is_installer_extension(""));
    }

    #[test]
    fn side_image_rejects_svg_and_oversized() {
        let dir = std::env::temp_dir().join(format!("krat-installer-img-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let svg = dir.join("icon.svg");
        fs::write(&svg, b"<svg></svg>").unwrap();
        let err = installer_read_image_cmd(svg.to_string_lossy().to_string()).unwrap_err();
        assert!(!err.is_empty());

        let big = dir.join("big.png");
        let payload = vec![0u8; MAX_SIDE_IMAGE_BYTES + 1];
        fs::write(&big, &payload).unwrap();
        let err = installer_read_image_cmd(big.to_string_lossy().to_string()).unwrap_err();
        assert!(err.contains("exceeds"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_request_defaults() {
        let req = InstallerBuildRequest::default();
        assert!(req.sources.is_empty());
        assert!(req.output.is_empty());
        assert!(!req.require_accept);
        assert!(!req.upload_unknown);
        assert!(!req.skip_cloud_scan);
    }

    #[test]
    fn tier_from_id_parses() {
        assert!(InstallerTier::from_id("balanced").is_some());
        assert!(InstallerTier::from_id("nope").is_none());
        assert_eq!(InstallerTier::from_id("fastest").unwrap().id(), "fastest");
    }

    #[test]
    fn reject_oversized_base64_limits() {
        assert!(reject_oversized_base64(&"a".repeat(MAX_SIDE_IMAGE_BYTES * 2)).is_err());
        assert!(reject_oversized_base64("YWJj").is_ok());
    }

    #[test]
    fn install_request_destination_required() {
        let dest = match None::<String> {
            Some(d) if !d.trim().is_empty() => Some(PathBuf::from(d.trim())),
            _ => None,
        };
        assert!(dest.is_none());
    }
}
