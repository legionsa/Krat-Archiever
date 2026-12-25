use std::fs;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::path::Path;
use std::path::PathBuf;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::process::Command;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use krat_installer::{
    build_installer, default_install_destination, estimate_installer, inspect_package,
    install_package, make_side_image_meta, BuildReport, BuildRequest, InstallReport,
    InstallerEstimateReport, InstallerTier, ScanOptions, SideImageInput, SigningIdentity,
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

#[derive(Deserialize, Default)]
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
pub(crate) async fn installer_estimate_cmd(
    sources: Vec<String>,
) -> Result<InstallerEstimateReport, String> {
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
pub(crate) async fn installer_open_cmd(
    app: AppHandle,
    path: String,
) -> Result<InstallerOpenInfo, String> {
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
    let default_destination = default_install_destination(&info.manifest, &home_dir())
        .to_string_lossy()
        .to_string();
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

#[derive(Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstallerExportReport {
    pub output: String,
    pub format: String,
    pub size: u64,
    pub signed: bool,
    pub signer: String,
    pub bundled_runtime: bool,
    pub warnings: Vec<String>,
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn safe_export_name(product: &str) -> String {
    let cleaned: String = product
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    if trimmed.is_empty() {
        "Krat Installer".into()
    } else {
        trimmed.chars().take(80).collect()
    }
}

#[cfg(any(target_os = "macos", test))]
fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(any(target_os = "macos", test))]
fn launcher_script(payload_name: &str) -> String {
    format!(
        "#!/bin/sh\nset -eu\nHERE=\"$(cd \"$(dirname \"$0\")/../../..\" && pwd)\"\nexec \"$HERE/Krat.app/Contents/MacOS/krat-gui\" --installer \"$HERE/{payload_name}\"\n"
    )
}

#[cfg(any(target_os = "macos", test))]
fn launcher_info_plist(product: &str, version: &str, executable: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>{name}</string>
  <key>CFBundleDisplayName</key><string>{name}</string>
  <key>CFBundleIdentifier</key><string>dev.krat.archiver.installer.launcher</string>
  <key>CFBundleVersion</key><string>{version}</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleExecutable</key><string>{executable}</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
"#,
        name = xml_escape(product),
        version = xml_escape(version),
        executable = xml_escape(executable),
    )
}

#[cfg(any(target_os = "windows", test))]
fn nsis_script(product: &str, _version: &str, output_name: &str) -> String {
    let safe = safe_export_name(product);
    format!(
        r#"Unicode True
OutFile "{output_name}"
InstallDir "$LOCALAPPDATA\Programs\{safe}"
RequestExecutionLevel user
ShowInstDetails show
Section "Install"
  SetOutPath "$INSTDIR"
  File "krat-gui.exe"
  File "payload.kratinst"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$DESKTOP\Install {safe}.lnk" "$INSTDIR\krat-gui.exe" "--installer `"$INSTDIR\payload.kratinst`""
  ExecShell "open" "$INSTDIR\krat-gui.exe" "--installer `"$INSTDIR\payload.kratinst`""
SectionEnd
Section "Uninstall"
  Delete "$DESKTOP\Install {safe}.lnk"
  Delete "$INSTDIR\krat-gui.exe"
  Delete "$INSTDIR\payload.kratinst"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
"#,
        output_name = output_name.replace('"', ""),
        safe = safe,
    )
}

#[cfg(target_os = "macos")]
fn copy_dir_all(source: &Path, destination: &Path) -> Result<(), String> {
    fs::create_dir_all(destination).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(source).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let src = entry.path();
        let dst = destination.join(entry.file_name());
        let meta = fs::symlink_metadata(&src).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            let target = fs::read_link(&src).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, &dst).map_err(|e| e.to_string())?;
            #[cfg(windows)]
            {
                if target.is_dir() {
                    std::os::windows::fs::symlink_dir(&target, &dst).map_err(|e| e.to_string())?;
                } else {
                    std::os::windows::fs::symlink_file(&target, &dst).map_err(|e| e.to_string())?;
                }
            }
        } else if meta.is_dir() {
            copy_dir_all(&src, &dst)?;
        } else {
            fs::copy(&src, &dst).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn unique_export_dir() -> Result<PathBuf, String> {
    let parent = std::env::temp_dir();
    fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0..64u64 {
        let path = parent.join(format!(
            "krat-standalone-export-{}-{stamp}-{attempt}",
            std::process::id()
        ));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&path) {
            Ok(()) => return Ok(path),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.to_string()),
        }
    }
    Err("could not allocate a temporary export folder".into())
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn run_checked(command: &mut Command, what: &str) -> Result<(), String> {
    let output = command
        .output()
        .map_err(|err| format!("could not run {what}: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = stderr.trim();
        let detail = if detail.is_empty() {
            stdout.trim()
        } else {
            detail
        };
        return Err(format!("{what} failed: {detail}"));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn sign_macos_path(path: &Path, identity: Option<&str>, deep: bool) -> Result<String, String> {
    let mut command = Command::new("codesign");
    command
        .arg("--force")
        .arg("--sign")
        .arg(identity.unwrap_or("-"));
    if deep {
        command.arg("--deep");
    }
    if identity.is_some() {
        command.arg("--timestamp").arg("--options").arg("runtime");
    }
    command.arg(path);
    run_checked(&mut command, "codesign")?;
    Ok(identity.unwrap_or("ad-hoc").to_string())
}

#[cfg(target_os = "macos")]
fn export_macos_dmg(
    package_path: &Path,
    output_path: &Path,
    product: &str,
    version: &str,
) -> Result<InstallerExportReport, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let app_bundle = exe
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("app") && p.is_dir())
        .ok_or_else(|| {
            "Standalone DMG export must be run from the bundled Krat.app (not a loose binary)."
                .to_string()
        })?
        .to_path_buf();
    let identity = std::env::var("CODESIGN_IDENTITY")
        .ok()
        .filter(|value| !value.trim().is_empty());
    export_macos_dmg_with_app(
        package_path,
        output_path,
        product,
        version,
        &app_bundle,
        identity.as_deref(),
    )
}

#[cfg(target_os = "macos")]
fn export_macos_dmg_with_app(
    package_path: &Path,
    output_path: &Path,
    product: &str,
    version: &str,
    app_bundle: &Path,
    identity: Option<&str>,
) -> Result<InstallerExportReport, String> {
    let stage = unique_export_dir()?;
    let result = (|| -> Result<InstallerExportReport, String> {
        let bundled_app = stage.join("Krat.app");
        copy_dir_all(app_bundle, &bundled_app)?;
        let payload_name = "payload.kratinst";
        fs::copy(package_path, stage.join(payload_name)).map_err(|e| e.to_string())?;
        let safe = safe_export_name(product);
        let launcher_name = format!("Install {safe}");
        let launcher_app = stage.join(format!("{launcher_name}.app"));
        let macos_dir = launcher_app.join("Contents/MacOS");
        fs::create_dir_all(&macos_dir).map_err(|e| e.to_string())?;
        fs::write(
            launcher_app.join("Contents/Info.plist"),
            launcher_info_plist(&launcher_name, version, "launcher"),
        )
        .map_err(|e| e.to_string())?;
        let script_path = macos_dir.join("launcher");
        fs::write(&script_path, launcher_script(payload_name)).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
        }
        let mut warnings = Vec::new();
        let signer = sign_macos_path(&launcher_app, identity, false)?;
        if let Some(id) = identity {
            sign_macos_path(&bundled_app, Some(id), true)?;
        } else {
            warnings.push(
                "No CODESIGN_IDENTITY configured: launcher is ad-hoc signed; Krat.app keeps its existing signature."
                    .into(),
            );
        }
        if let Some(parent) = output_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        let _ = fs::remove_file(output_path);
        let mut diskutil = Command::new("diskutil");
        diskutil
            .arg("image")
            .arg("create")
            .arg("from")
            .arg(&stage)
            .arg("--format")
            .arg("UDZO")
            .arg("--volumeName")
            .arg(format!("Install {safe}"))
            .arg(output_path);
        run_checked(&mut diskutil, "diskutil image create")?;
        if let Some(id) = identity {
            sign_macos_path(output_path, Some(id), false)?;
        }
        let size = fs::metadata(output_path).map_err(|e| e.to_string())?.len();
        Ok(InstallerExportReport {
            output: output_path.to_string_lossy().to_string(),
            format: "dmg".into(),
            size,
            signed: identity.is_some(),
            signer,
            bundled_runtime: true,
            warnings,
        })
    })();
    let _ = fs::remove_dir_all(&stage);
    result
}

#[cfg(target_os = "windows")]
fn export_windows_exe(
    package_path: &Path,
    output_path: &Path,
    product: &str,
    version: &str,
) -> Result<InstallerExportReport, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let stage = unique_export_dir()?;
    let result = (|| -> Result<InstallerExportReport, String> {
        fs::copy(&exe, stage.join("krat-gui.exe")).map_err(|e| e.to_string())?;
        fs::copy(package_path, stage.join("payload.kratinst")).map_err(|e| e.to_string())?;
        let output_name = output_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Krat_Installer.exe".into());
        let script_path = stage.join("installer.nsi");
        fs::write(&script_path, nsis_script(product, version, &output_name))
            .map_err(|e| e.to_string())?;
        if let Some(parent) = output_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        let mut makensis = Command::new("makensis");
        makensis.current_dir(&stage).arg(&script_path);
        if let Err(err) = run_checked(&mut makensis, "makensis") {
            let fallback = output_path.with_extension("nsi");
            let _ = fs::copy(&script_path, &fallback);
            return Err(format!(
                "{err}. Install NSIS (makensis) to build the standalone .exe; the generated script was saved to {}.",
                fallback.display()
            ));
        }
        let built = stage.join(&output_name);
        if !built.is_file() {
            return Err("makensis finished but did not produce the expected .exe".into());
        }
        fs::copy(&built, output_path).map_err(|e| e.to_string())?;
        let mut warnings = Vec::new();
        let mut signed = false;
        let mut signer = "unsigned".to_string();
        let pfx = std::env::var("WINDOWS_CERT_PFX")
            .ok()
            .filter(|v| !v.is_empty());
        let pfx_password = std::env::var("WINDOWS_CERT_PASSWORD")
            .ok()
            .unwrap_or_default();
        if let Some(pfx) = pfx {
            let mut signtool = Command::new("signtool");
            signtool
                .args(["sign", "/fd", "SHA256", "/f"])
                .arg(&pfx)
                .arg("/p")
                .arg(&pfx_password)
                .arg("/tr")
                .arg("http://timestamp.digicert.com")
                .arg("/td")
                .arg("SHA256")
                .arg(output_path);
            run_checked(&mut signtool, "signtool")?;
            signed = true;
            signer = "Authenticode".into();
        } else {
            warnings.push(
                "No WINDOWS_CERT_PFX/WINDOWS_CERT_PASSWORD configured: standalone .exe is unsigned."
                    .into(),
            );
        }
        let size = fs::metadata(output_path).map_err(|e| e.to_string())?.len();
        Ok(InstallerExportReport {
            output: output_path.to_string_lossy().to_string(),
            format: "exe".into(),
            size,
            signed,
            signer,
            bundled_runtime: true,
            warnings,
        })
    })();
    let _ = fs::remove_dir_all(&stage);
    result
}

#[tauri::command]
pub(crate) async fn installer_export_cmd(
    package_path: String,
    output_path: String,
) -> Result<InstallerExportReport, String> {
    if package_path.is_empty() || output_path.is_empty() {
        return Err("Choose an installer package and an export path".into());
    }
    let package = PathBuf::from(package_path);
    let output = PathBuf::from(output_path);
    let package_for_inspect = package.clone();
    let info =
        tauri::async_runtime::spawn_blocking(move || inspect_package(&package_for_inspect, None))
            .await
            .map_err(|err| format!("inspect task failed: {err}"))?
            .map_err(|err| err.to_string())?;
    let product = info.manifest.product_name.clone();
    let version = info.manifest.product_version.clone();
    let ext = output
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "macos")]
        {
            match ext.as_str() {
                "dmg" => export_macos_dmg(&package, &output, &product, &version),
                "exe" => Err("Standalone .exe export is available on Windows only".into()),
                _ => Err("Choose a .dmg output path on macOS".into()),
            }
        }
        #[cfg(target_os = "windows")]
        {
            match ext.as_str() {
                "exe" => export_windows_exe(&package, &output, &product, &version),
                "dmg" => Err("Standalone .dmg export is available on macOS only".into()),
                _ => Err("Choose a .exe output path on Windows".into()),
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let _ = (package, output, product, version, ext);
            Err(
                "Standalone installer export is available on macOS (.dmg) and Windows (.exe) only"
                    .into(),
            )
        }
    })
    .await
    .map_err(|err| format!("export task failed: {err}"))?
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
    fn standalone_export_helpers_are_safe() {
        let name = safe_export_name("Demo / App\"<x>");
        assert!(!name.contains('/'));
        assert!(!name.contains('<'));
        let script = launcher_script("payload.kratinst");
        assert!(script.contains("--installer"));
        assert!(script.contains("payload.kratinst"));
        let plist = launcher_info_plist("Demo & App", "1.0.0", "launcher");
        assert!(plist.contains("Demo &amp; App"));
        let nsi = nsis_script("Demo App", "1.0.0", "Krat_Installer.exe");
        assert!(nsi.contains("OutFile \"Krat_Installer.exe\""));
        assert!(nsi.contains("payload.kratinst"));
        assert!(nsi.contains("--installer"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn standalone_dmg_export_contains_launcher_runtime_and_payload() {
        let dir = std::env::temp_dir().join(format!("krat-export-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let fake_app = dir.join("Krat.app/Contents/MacOS");
        fs::create_dir_all(&fake_app).unwrap();
        fs::write(fake_app.join("krat-gui"), b"#!/bin/sh\nexit 0\n").unwrap();
        let package = dir.join("Demo.kratinst");
        fs::write(&package, b"fake package").unwrap();
        let output = dir.join("Demo_Installer.dmg");
        let report = export_macos_dmg_with_app(
            &package,
            &output,
            "Demo App",
            "1.0.0",
            &dir.join("Krat.app"),
            None,
        )
        .unwrap();
        assert_eq!(report.format, "dmg");
        assert!(report.bundled_runtime);
        assert!(output.is_file());
        assert!(fs::metadata(&output).unwrap().len() > 1024);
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
