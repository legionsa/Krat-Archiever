# Krat Installer (`.kratinst`)

Krat's next-version installer builder packages selected files into a signed, optionally VirusTotal-scanned installer and plays it through a built-in wizard: Welcome → Terms (checkbox) → Destination → Install → Done.

> Status: implemented in the desktop app/backend after v0.2.x. Installer creation is a local action; `krat-installer` does not need network access unless the cloud antivirus scan is enabled.

## Package layout

```
"KRATINST"            8-byte magic
version               1 byte (1)
manifest_len          u32 LE (max 8 MiB)
signature_len         u32 LE (max 16 KiB)
manifest              UTF-8 JSON (schema 1)
signature             minisign/Ed25519 signature box over exact manifest bytes
payload               archive bytes (ZIP, 7z or ZPAQ)
```

The manifest pins `payloadSha256`, `payloadSize`, `payloadFormat` and
`payloadFileCount`. The side image is embedded as base64 with its MIME type,
SHA-256 and size; only PNG/JPEG/WebP up to 2 MiB are accepted (SVG is rejected).

## Manifest highlights

- `productName`, `productVersion`, `publisher`, `installDirName` (validated as a single plain folder name via the same Windows-safe sanitizer used for extraction)
- `tier`: `fastest` (ZIP Deflate 1), `quick` (ZIP Deflate 9), `balanced` (7z LZMA2 3), `small` (7z LZMA2 9), `smallest` (ZPAQ)
- `welcome`: `{ title, body }`
- `terms`: `{ title, body, checkboxLabel, requireAccept }`
- `signing`: `{ signer: "Krat Archiver", keyId, publicKey, algorithm: "minisign-ed25519", signedAtUnix }`
- `scan`: optional VirusTotal summary `{ provider, filesScanned, clean, unknown, malicious, suspicious, uploaded, warnings, scannedAtUnix }`
- `sideImage`: optional `{ mime, base64, sha256, size }`

Manifest text fields are length-limited and reject NUL/control characters;
every embedded asset is hash-checked twice (metadata + SHA-256).

## Signing identity

On first use Krat generates a local minisign/Ed25519 keypair in the app config
directory (`installer-signing.key`, mode `0600` on Unix) and signs the manifest.
The builder displays the key ID; the runtime verifies the signature before
showing the wizard. The package is marked “trusted” when the signing public key
matches the local Krat identity (or `KRAT_INSTALLER_PUBLIC_KEY`); signatures from
other Krat keys verify cryptographically and are clearly labelled as not this
device's key.

The signing key is a local Krat identity, not an Apple Developer ID or Windows
Authenticode certificate. OS code signing still comes from the release pipeline
when its credentials are configured.

## Cloud antivirus scan (VirusTotal)

Before packing, the builder hashes every selected regular file and looks up its
SHA-256 through VirusTotal API v3 (`GET /api/v3/files/{sha256}`). API key comes
from the builder field or `VIRUSTOTAL_API_KEY` (never persisted). Optional
“upload unknown files” posts files ≤ 32 MiB to `/api/v3/files` and polls the
analysis. Malicious or suspicious detections block the build; unknown files are
listed as warnings. If scanning is enabled without a key or the network fails,
the build stops; the GUI has an explicit “Skip cloud scan (not recommended)”
checkbox that records that warning in the manifest/report.

For local QA `KRAT_VIRUSTOTAL_BASE_URL` can point at an `http://localhost` mock;
production requires HTTPS.

## Standalone export (`.dmg` / `.exe`)

The builder result panel can export a standalone installer on the host OS:

- **macOS `.dmg`:** stages a copy of the running `Krat.app`, the `.kratinst` payload as `payload.kratinst`, and a launcher app `Install <Product>.app` whose script runs `Krat.app/Contents/MacOS/krat-gui --installer payload.kratinst`. Creates the DMG with `diskutil image create`. Signs the launcher (and Krat.app/DMG) with `CODESIGN_IDENTITY` when set, otherwise ad-hoc signs the launcher and warns. Notarization is not performed by the builder.
- **Windows `.exe`:** generates an NSIS script that installs `krat-gui.exe` + `payload.kratinst` and launches `--installer`; requires `makensis` on PATH. If `WINDOWS_CERT_PFX` and `WINDOWS_CERT_PASSWORD` are set, signs with `signtool` (SHA-256, DigiCert timestamp); otherwise warns that the `.exe` is unsigned. If `makensis` is missing, the generated `.nsi` is saved next to the output path.
- **Linux:** standalone export is not implemented; use the `.kratinst` package with Krat installed.

## Constructor / runtime safeguards

- Output cannot be inside a selected source directory.
- Builds/payloads are written via unique `0600` temporary files and atomically renamed.
- Install requires `acceptTerms=true` when `requireAccept` is set.
- Installation re-verifies signature, payload SHA-256 and side image, then
  extracts through the normal `krat-formats` pipeline (Zip-Slip, symlinks
  disabled, bomb limits, conflict Overwrite); it writes
  `.krat-installer-receipt.json` in the destination.
- Windows device names, ADS colons, trailing dots/spaces and control characters
  are rejected in all filenames/paths.
- The runtime opens nothing automatically and does not run scripts.
