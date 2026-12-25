# Distribution — Krat Archiver

Concise guide for building, signing, notarizing, packaging, and distributing
Krat on macOS, Windows, and Linux. Signing, notarization, and the Tauri
updater require maintainer credentials and are CI-ready, **not** executed
locally — this host has no Apple signing identities.

## macOS — universal DMG

`scripts/build-universal.sh` builds a universal-apple-darwin (Apple Silicon +
Intel) Tauri app bundle and creates `dist/Krat_<VERSION>_universal.dmg` with
an `/Applications` symlink staged inside.

```
./scripts/build-universal.sh
# or, to only stage the .app without a DMG:
./scripts/build-universal.sh --no-dmg
```

It reads the version from the workspace `Cargo.toml`, ensures the
`aarch64-apple-darwin` and `x86_64-apple-darwin` rust targets are installed,
runs `npm ci` (when `node_modules` is absent) and `npm run build` in
`apps/krat-gui`, locates `target/universal-apple-darwin/release/bundle/macos/Krat.app`,
and prints the DMG sha256. `--no-dmg` prints the built `.app` path directly,
which is the input for the signed/notarized release path.

### Signing & notarization (CI only)

`scripts/notarize.sh <app> [dmg_out]` signs nested binaries and the bundle with
hardened runtime + `packaging/macos/entitlements.plist` (no `--deep` signing),
verifies the signature, zips the app with `ditto`, submits to
`xcrun notarytool submit --wait` using a temporary keychain profile, staples and
validates the app. When `dmg_out` is supplied it then builds a **fresh DMG from
the signed/stapled app**, notarizes and staples that DMG, assesses it with
`spctl --type open`, and prints its sha256. Any failure exits non-zero. Temp
files are removed with a `trap`.

Signing identity:
- `CODESIGN_IDENTITY` (or `APPLE_SIGNING_IDENTITY`)

Notary credentials (choose one):
- **App Store Connect API key (recommended; no password in argv):**
  `APPLE_API_KEY` (path to `AuthKey_XXXX.p8`), `APPLE_API_KEY_ID`,
  `APPLE_API_ISSUER`
- **Apple ID:** `APPLE_ID`, `APPLE_TEAM_ID`, `APPLE_APP_PASSWORD` (app-specific
  password; passed once to `notarytool store-credentials`)

`.github/workflows/release.yml` now **fails closed** on tag builds: it verifies
the tag matches `Cargo.toml`, imports `APPLE_CERTIFICATE` +
`APPLE_CERTIFICATE_PASSWORD` into a temporary keychain, derives the Developer
ID Application identity, writes `APPLE_API_KEY` to a mode-0600 temp file when
provided, runs `notarize.sh` to produce the notarized DMG, deletes the
temporary keychain in an `always()` step, and uploads only the notarized DMG.
Required repository secrets: `APPLE_CERTIFICATE`,
`APPLE_CERTIFICATE_PASSWORD`, plus either the API-key triple or Apple ID
triple. No Developer ID identity is configured in this repository, so published DMGs are
built unsigned (ad-hoc signed, not notarized) unless the full signing secret set
is configured (partial signing secrets fail the build). When secrets are present,
the workflow signs, notarizes and staples the app and a fresh DMG. The updater
saves downloads under the app-data `updates/` folder rather than Downloads, and
macOS startup skips auto-restoring Desktop/Documents/Downloads to avoid repeated
TCC prompts.

## Windows — NSIS

On Windows, `npm run build` in `apps/krat-gui` produces an NSIS installer
(`Krat_<version>_x64-setup.exe`) via `tauri.conf.json` bundle config, with
Explorer context-menu hooks in `apps/krat-gui/src-tauri/windows/hooks.nsh`.
The release job builds on `windows-latest` and uploads the `.exe`.

## Linux — desktop integration

- `packaging/linux/krat.desktop` — desktop entry (Utility;Archiving;).
- `packaging/linux/krat-mime.xml` — shared-mime-info types for `.kgb`/`.zpaq`.
- `packaging/linux/nautilus-scripts/Compress with Krat (.zip|.zpaq).sh` —
  right-click compression scripts (`krat c --preset compatible|extreme`).
- `scripts/install-linux-desktop.sh` — installs desktop file, icon, MIME
  package, and Nautilus scripts to user dirs; refreshes
  `update-desktop-database`, `update-mime-database`, and `gtk-update-icon-cache`
  when available.

Run as a normal user (installs to `~/.local/share`, no root required).

## Homebrew cask

`packaging/homebrew/krat.rb` references the universal DMG. For v0.3.0 it pins the checksum of the published v0.3.0 release
`Krat_0.3.0_universal.dmg`:

```
sha256 "d777163da5f7b931fe92f42e8f5401512f1274a8926a59dc28288719ae36e072"
```

The maintainer must update this sha256 after each new universal build. The cask
installs `Krat.app`; the `krat` CLI is not symlinked (see the cask caveats).

## In-app updater (GitHub manifest)

Krat uses a lightweight updater implemented in the Tauri backend (`src-tauri/src/updater.rs`) instead of the Tauri updater plugin. It checks the manifest committed to the repository root:

```
https://raw.githubusercontent.com/legionsa/Krat-Archiever/main/update.json
```

`KRAT_UPDATE_MANIFEST_URL` can override the manifest URL for local QA (HTTPS, or plain HTTP only for `localhost`/`127.0.0.1`). The repository must be public for the default raw manifest URL and release asset downloads to be reachable without GitHub credentials; for a private repository, host the manifest and packages on a public endpoint and point `KRAT_UPDATE_MANIFEST_URL` at it.

### Manifest schema

See [`../update.json`](../update.json). Fields:

- `schema`: must be `1`.
- `version`: latest release version (`major.minor.patch`, optional `-prerelease`).
- `publishedAt`, `notes`: display metadata (notes capped at 8,000 characters).
- `assets`: map of `macos`, `windows`, `linux-appimage`, `linux-deb` (platform keys) to:
  - `name`: validated filename with the platform’s allowed extension (`.dmg/.pkg`, `.exe/.msi`, `.AppImage`, `.deb`).
  - `url`: must be `https://github.com/legionsa/Krat-Archiever/releases/download/...`.
  - `sha256`: 64 lowercase hex characters.
  - `size`: optional byte size, capped at 512 MiB.

### Update flow

1. **Check:** Help → Check for Updates… (or automatic on launch when “Automatically check for updates on launch” is enabled in Preferences) fetches the manifest over HTTPS with a short timeout and 256 KiB response cap, compares versions and selects the asset for the current OS (`linux-appimage` preferred over `linux-deb`).
2. **Download:** Download update streams the asset with progress/ETA/cancel into `Krat’s application-data `updates/` folder` with a `0600` temp file, enforces the size limit, hashes with SHA-256, deletes on mismatch, and only then renames into place.
3. **Install:** Open installer launches only a validated archive inside Krat’s own update folder (`.dmg/.pkg/.exe/.msi/.AppImage/.deb`). Krat never replaces its own binary silently; the OS installer handles the final step.

### Releasing a new version

1. Bump `version` in `Cargo.toml`, commit, tag `vX.Y.Z`, and let the release workflow publish assets.
2. Read the published `SHA256SUMS` (or the release assets’ digests) and write `update.json` with the new `version`, `publishedAt`, `notes`, asset names, URLs and SHA-256 values.
3. Commit and push `update.json` to `main`. Existing Krat apps with the updater enabled will offer the new version on their next check.

The updater requires no private signing key beyond the manifest’s SHA-256 hashes; ensure the repository’s `main` branch is protected so only maintainers can change `update.json`. The downloaded package itself is not platform-code-signed unless the release workflow’s Apple signing/notarization secrets are configured (see above).

## CI / release workflows

- `.github/workflows/ci.yml` — push/PR: fmt, clippy, `cargo test --workspace`,
  CLI release build (`--features zpaq`), GUI frontend syntax check, Tauri
  build smoke on macOS, and Linux GUI crate check (webkit2gtk deps).
- `.github/workflows/release.yml` — push tags `v*`: macOS universal DMG,
  Windows NSIS, Linux AppImage/deb, then `softprops/action-gh-release@v2`
  creates the GitHub Release from the downloaded artifacts.

## Fuzzing

`fuzz/` is a standalone cargo-fuzz crate (excluded from the parent workspace)
with targets `fuzz_sniff`, `fuzz_open_archive`, and `fuzz_legacy_paq6`. See
`fuzz/README.md` for run commands. `crates/krat-formats/tests/fuzz_smoke.rs`
is a deterministic seeded-mutation smoke test included in `cargo test
--workspace`.

## Credentials

Signing (macOS/Windows), notarization and the Homebrew sha256 update require
maintainer credentials. They are CI-ready via GitHub Actions secrets and are
never executed on this host. The in-app updater only needs the committed
`update.json` hashes.
