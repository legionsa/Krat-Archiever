#![forbid(unsafe_code)]

pub mod av;
pub mod build;
pub mod error;
mod fs_util;
pub mod model;
pub mod package;
pub mod sign;

pub use av::{scan_files, ScanFile, ScanOptions};
pub use build::{
    build_installer, estimate_installer, BuildReport, BuildRequest, InstallerEstimateReport,
    SideImageInput, TierEstimate,
};
pub use error::InstallerError;
pub use model::{
    decode_side_image, detect_image_mime, make_side_image_meta, sha256_file, validate_side_image_bytes,
    InstallerManifest, InstallerTier, ScanSummary, SideImageMeta, SigningInfo, TermsPage,
    WelcomePage, PACKAGE_EXTENSION,
};
pub use package::{
    default_install_destination, inspect_package, install_package, InstallReport, PackageInfo,
};
pub use sign::{
    verify_manifest_signature, SignatureVerification, SigningIdentity, SigningIdentityInfo,
};
