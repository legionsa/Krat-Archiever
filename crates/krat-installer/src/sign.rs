use std::fs::{self, OpenOptions};
use std::io::{Cursor, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use minisign::{KeyPair, PublicKey, SecretKey, SecretKeyBox, SignatureBox};
use serde::{Deserialize, Serialize};

use crate::error::InstallerError;
use crate::model::{
    now_unix, SigningInfo, SIGNATURE_ALGORITHM, SIGNER_NAME,
};

static KEY_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SigningIdentityInfo {
    pub signer: String,
    pub key_id: String,
    pub public_key: String,
    pub algorithm: String,
    pub key_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SignatureVerification {
    pub verified: bool,
    pub signer: String,
    pub key_id: String,
    pub public_key: String,
    pub signed_at_unix: u64,
    pub trusted: bool,
    pub trust_detail: String,
}

pub struct SigningIdentity {
    secret_key: SecretKey,
    public_key: PublicKey,
    public_key_base64: String,
    key_id: String,
}

impl SigningIdentity {
    /// Generate a fresh unencrypted minisign/Ed25519 keypair in memory.
    pub fn generate() -> Result<Self, InstallerError> {
        let pair = KeyPair::generate_unencrypted_keypair()
            .map_err(|err| InstallerError::Signing(err.to_string()))?;
        Self::from_parts(pair.pk, pair.sk)
    }

    fn from_parts(
        public_key: PublicKey,
        secret_key: SecretKey,
    ) -> Result<Self, InstallerError> {
        let public_key_base64 = public_key.to_base64();
        let key_id = key_id_for(&public_key);
        Ok(Self {
            secret_key,
            public_key,
            public_key_base64,
            key_id,
        })
    }

    /// Load the Krat installer signing key, generating one on first use.
    /// Secret keys are stored unencrypted with mode 0600 on Unix because the
    /// desktop app signs locally without a password prompt; the file must be
    /// protected by the user's account permissions.
    pub fn load_or_create(path: &Path) -> Result<Self, InstallerError> {
        if let Ok(meta) = fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() {
                return Err(InstallerError::Signing(format!(
                    "refusing to read installer signing key through symlink: {}",
                    path.display()
                )));
            }
            if !meta.is_file() {
                return Err(InstallerError::Signing(format!(
                    "installer signing key path is not a regular file: {}",
                    path.display()
                )));
            }
            tighten_key_permissions(path)?;
            let text = fs::read_to_string(path)?;
            let secret_box = SecretKeyBox::from_string(&text)
                .map_err(|err| InstallerError::Signing(format!("invalid signing key: {err}")))?;
            let secret = secret_box
                .into_unencrypted_secret_key()
                .map_err(|err| InstallerError::Signing(format!("could not unlock signing key: {err}")))?;
            let public = PublicKey::from_secret_key(&secret).map_err(|err| {
                InstallerError::Signing(format!("could not derive public key: {err}"))
            })?;
            return Self::from_parts(public, secret);
        }

        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let pair = KeyPair::generate_unencrypted_keypair()
            .map_err(|err| InstallerError::Signing(err.to_string()))?;
        let secret_text = pair
            .sk
            .to_box(Some("krat installer signing key"))
            .map_err(|err| InstallerError::Signing(err.to_string()))?
            .into_string();
        write_new_secret(path, secret_text.as_bytes())?;
        Self::from_parts(pair.pk, pair.sk)
    }

    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    pub fn public_key_base64(&self) -> &str {
        &self.public_key_base64
    }

    pub fn public_info(&self, key_path: Option<&Path>) -> SigningIdentityInfo {
        SigningIdentityInfo {
            signer: SIGNER_NAME.to_string(),
            key_id: self.key_id.clone(),
            public_key: self.public_key_base64.clone(),
            algorithm: SIGNATURE_ALGORITHM.to_string(),
            key_path: key_path.map(|path| path.to_string_lossy().to_string()),
        }
    }

    pub fn signing_info(&self) -> SigningInfo {
        SigningInfo {
            signer: SIGNER_NAME.to_string(),
            key_id: self.key_id.clone(),
            public_key: self.public_key_base64.clone(),
            algorithm: SIGNATURE_ALGORITHM.to_string(),
            signed_at_unix: now_unix(),
        }
    }

    /// Sign raw bytes (normally the serialized manifest) and return the
    /// minisign signature box text.
    pub fn sign(&self, data: &[u8]) -> Result<String, InstallerError> {
        let signature = minisign::sign(
            Some(&self.public_key),
            &self.secret_key,
            Cursor::new(data),
            Some("timestamp:krat-installer"),
            Some("Krat Archiver installer signature"),
        )
        .map_err(|err| InstallerError::Signing(err.to_string()))?;
        Ok(signature.to_string())
    }
}

pub fn key_id_for(public_key: &PublicKey) -> String {
    let keynum = public_key.keynum();
    if keynum.len() >= 8 {
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&keynum[..8]);
        format!("{:016X}", u64::from_le_bytes(bytes))
    } else {
        crate::model::hex(keynum).to_ascii_uppercase()
    }
}

fn tighten_key_permissions(path: &Path) -> Result<(), InstallerError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::symlink_metadata(path)?.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn write_new_secret(path: &Path, bytes: &[u8]) -> Result<(), InstallerError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "installer-signing.key".to_string());
    for attempt in 0..32u64 {
        let temp = parent.join(format!(
            ".{file_name}.part-{}-{}-{}",
            std::process::id(),
            KEY_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed),
            attempt
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&temp) {
            Ok(mut file) => {
                let result = (|| -> Result<(), InstallerError> {
                    file.write_all(bytes)?;
                    file.sync_all()?;
                    drop(file);
                    match fs::symlink_metadata(path) {
                        Ok(_) => {
                            return Err(InstallerError::Signing(format!(
                                "signing key already exists: {}",
                                path.display()
                            )))
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                        Err(err) => return Err(err.into()),
                    }
                    fs::rename(&temp, path)?;
                    Ok(())
                })();
                if result.is_err() {
                    let _ = fs::remove_file(&temp);
                }
                return result;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        }
    }
    Err(InstallerError::Signing(
        "could not create a unique temporary key file".into(),
    ))
}

/// Verify the manifest signature and signer metadata. `local_public_key`
/// marks the signature as trusted on this device when it matches the local
/// Krat Archiver signing identity. `KRAT_INSTALLER_PUBLIC_KEY` can pin an
/// additional trusted key for CI or managed deployments.
pub fn verify_manifest_signature(
    manifest: &crate::model::InstallerManifest,
    manifest_bytes: &[u8],
    signature_text: &str,
    local_public_key: Option<&str>,
) -> Result<SignatureVerification, InstallerError> {
    if manifest.signing.signer != SIGNER_NAME {
        return Err(InstallerError::BadSignature(format!(
            "signer is '{}', expected '{}'",
            manifest.signing.signer, SIGNER_NAME
        )));
    }
    if manifest.signing.algorithm != SIGNATURE_ALGORITHM {
        return Err(InstallerError::BadSignature(format!(
            "unsupported signature algorithm '{}'",
            manifest.signing.algorithm
        )));
    }
    let public_key = PublicKey::from_base64(manifest.signing.public_key.trim())
        .map_err(|err| InstallerError::BadSignature(format!("invalid public key: {err}")))?;
    let expected_key_id = key_id_for(&public_key);
    if manifest.signing.key_id != expected_key_id {
        return Err(InstallerError::BadSignature(format!(
            "key id {} does not match public key {}",
            manifest.signing.key_id, expected_key_id
        )));
    }
    let signature = SignatureBox::from_string(signature_text.trim())
        .map_err(|err| InstallerError::BadSignature(format!("invalid signature: {err}")))?;
    minisign::verify(
        &public_key,
        &signature,
        Cursor::new(manifest_bytes),
        true,
        false,
        false,
    )
    .map_err(|err| InstallerError::BadSignature(err.to_string()))?;

    let pinned_env = std::env::var("KRAT_INSTALLER_PUBLIC_KEY").ok();
    let local_match = local_public_key
        .map(|key| key.trim() == manifest.signing.public_key)
        .unwrap_or(false);
    let env_match = pinned_env
        .as_deref()
        .map(|key| key.trim() == manifest.signing.public_key)
        .unwrap_or(false);
    let trusted = local_match || env_match;
    let trust_detail = if trusted {
        "Signed with a Krat Archiver key trusted on this device.".to_string()
    } else {
        format!(
            "Signature is valid and names Krat Archiver, but key {} is not this device's local Krat Archiver key.",
            manifest.signing.key_id
        )
    };
    Ok(SignatureVerification {
        verified: true,
        signer: manifest.signing.signer.clone(),
        key_id: expected_key_id,
        public_key: manifest.signing.public_key.clone(),
        signed_at_unix: manifest.signing.signed_at_unix,
        trusted,
        trust_detail,
    })
}
