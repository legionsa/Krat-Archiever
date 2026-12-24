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
triple. No Developer ID identity is configured in this repository, so the published
v0.2.0 DMG was built unsigned (ad-hoc signed, not notarized) by the workflow; once
signing secrets are added, the same workflow signs, notarizes and staples the app and DMG.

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

`packaging/homebrew/krat.rb` references the universal DMG. For v0.2.0 it pins the checksum of the published v0.2.0 release
`Krat_0.2.0_universal.dmg`:

```
sha256 "71f31a8f01bfafb705342264d12f52629a9c2fda1d982377a7fc917b013af285"
```

The maintainer must update this sha256 after each new universal build. The cask
installs `Krat.app`; the `krat` CLI is not symlinked (see the cask caveats).

## Updater (Tauri) — documented, not wired into production code

The Tauri updater plugin is intentionally **not** added to `apps/krat-gui`
production code or `tauri.conf.json` to avoid breaking config. To enable it
later:

1. Add the `tauri-plugin-updater` dependency to `apps/krat-gui/src-tauri/Cargo.toml`
   and register the plugin in the Tauri backend.
2. Generate a signing keypair (`tauri signer` or `cargo tauri signer`) and set
   `TAURI_SIGNING_PRIVATE_KEY` (CI) / embed `TAURI_UPDATER_PUBKEY` in the
   updater config.
3. Publish releases via GitHub; the updater checks the release assets.

Add commented env hints in CI:
```
# TAURI_SIGNING_PRIVATE_KEY=...
# TAURI_UPDATER_PUBKEY=...
```
No updater signing happens locally; no private key exists on this host.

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

Signing (macOS/Windows), notarization, the Homebrew sha256 token, and the
Tauri updater private key all require maintainer credentials. They are
CI-ready via GitHub Actions secrets and are never executed on this host.
