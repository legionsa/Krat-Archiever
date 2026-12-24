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
runs `npm install`/`npm run build` in `apps/krat-gui`, locates
`target/universal-apple-darwin/release/bundle/macos/Krat.app`, and prints the
DMG sha256.

### Signing & notarization (CI only)

`scripts/notarize.sh <app> [dmg]` signs the bundle with hardened runtime +
`packaging/macos/entitlements.plist`, signs nested binaries, makes a ditto zip,
submits to `xcrun notarytool submit --wait`, staples the app and optional DMG,
and verifies with `spctl --assess --type execute`.

Required env vars:
- `CODESIGN_IDENTITY` (or `APPLE_SIGNING_IDENTITY`)
- `APPLE_ID`
- `APPLE_TEAM_ID`
- `APPLE_APP_PASSWORD` (app-specific password)

If any are missing, the script exits with a clear error. In
`.github/workflows/release.yml`, signing/notarization only run when the four
secrets are present (`APPLE_CERTIFICATE`/`APPLE_ID`/`APPLE_PASSWORD`/`APPLE_TEAM_ID`);
otherwise the step is skipped cleanly. No identities exist on this host.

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

`packaging/homebrew/krat.rb` is a cask template referencing the universal DMG.
It leaves the sha256 as a placeholder:

```
sha256 "REPLACE_WITH_UNIVERSAL_DMG_SHA256"
```

The maintainer must replace this token with the sha256 of the published
`Krat_<version>_universal.dmg` after a universal build. The cask installs
`Krat.app`; the `krat` CLI is not symlinked (see the cask caveats).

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
