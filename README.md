<p align="center">
  <img src="assets/logo.png" width="132" alt="Krat Archiver logo"/>
</p>

<h1 align="center">Krat</h1>

<p align="center"><strong>A memory-safe Rust successor to KGB Archiver.</strong> Dark chalkboard archiver for .zip · .7z · .rar · .kgb · .zpaq.</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-1.89+-orange?logo=rust"/>
  <img src="https://img.shields.io/badge/Tauri-2-blue?logo=tauri"/>
  <img src="https://img.shields.io/badge/formats-.zip%7C.7z%7C.rar%7C.kgb%7C.zpaq-lightgrey"/>
  <img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-green"/>
  <img src="https://img.shields.io/badge/platforms-macOS%7CWindows%7CLinux-lightgrey"/>
  <img src="https://img.shields.io/badge/status-v0.4.2-brightgreen"/>
</p>

<div align="center">
<table>
<thead><tr><td colspan="3"><b>Feature pills</b></td></tr></thead>
<tr>
<td>Reads legacy KGB 1.x &amp; 2 beta</td>
<td>Clean-room PAQ6 codec</td>
<td>Dark chalkboard GUI</td>
</tr>
<tr>
<td>Add or update archives in place</td>
<td>Skip · rename · overwrite · ask policies</td>
<td>Split volumes &amp; transparent .001 open</td>
</tr>
<tr>
<td>Safe extraction (Zip Slip, bombs, symlinks)</td>
<td>Compressibility &amp; RAM estimator</td>
<td>krat CLI + Tauri desktop</td>
</tr>
</table>
</div>

A memory-safe Rust successor to **KGB Archiver**, with a Tauri 2 desktop app and a scriptable `krat` CLI.

Krat reads and writes everyday archives and extreme-compression tiers in one place. Before a slow job starts, it measures entropy, estimates duplicate content, predicts the output size and shows the peak RAM you need to compress **and** to extract later. Extraction is guarded against path traversal, symlink escapes and decompression bombs.

> **Status:** v0.4.2 (latest stable release). The CLI, core crates, clean-room KGB codec, legacy KGB compatibility reader (plus KGB2 AES), independent RAR decoder/preview, signed Installer Builder, updater, split volumes, benchmark, fuzz harness and desktop GUI all build and run. v0.4.2 fixes the Installer Builder selected-tier overlay so tier text stays readable. It includes v0.4.1's update-manifest fallbacks and RAR preset cleanup, plus all v0.4.0 features: KGB v3 block container (`KRATKGB\x03`), read-only legacy readers (LHA/LZH, ARJ, ZOO, ARC/PAK, CAB), archive delete/rename/convert and multi-volume creation, and Hugeicons-based GUI icons. See [Current limits](#current-limits) for remaining gaps, [What's new in v0.4.2](#whats-new-in-v042), [What's new in v0.4.1](#whats-new-in-v041) and [What's new in v0.4.0](#whats-new-in-v040).

![Krat desktop window, preview build with sample data](./docs/screenshot-shell.png)

---

## Download

| Platform | Package | Link |
| :--- | :--- | :--- |
| **macOS** (Apple Silicon + Intel) | Universal DMG | [Krat_0.4.2_universal.dmg](https://github.com/legionsa/Krat-Archiever/releases/download/v0.4.2/Krat_0.4.2_universal.dmg) |
| **Windows** (x64) | NSIS installer | [Krat_0.4.2_x64-setup.exe](https://github.com/legionsa/Krat-Archiever/releases/download/v0.4.2/Krat_0.4.2_x64-setup.exe) |
| **Linux** (x86_64) | AppImage | [Krat_0.4.2_amd64.AppImage](https://github.com/legionsa/Krat-Archiever/releases/download/v0.4.2/Krat_0.4.2_amd64.AppImage) |
| **Linux** (Debian/Ubuntu) | `.deb` package | [Krat_0.4.2_amd64.deb](https://github.com/legionsa/Krat-Archiever/releases/download/v0.4.2/Krat_0.4.2_amd64.deb) |

Latest release: [v0.4.2](https://github.com/legionsa/Krat-Archiever/releases/tag/v0.4.2) · [all releases](https://github.com/legionsa/Krat-Archiever/releases). Release assets and `update.json` are served from the public repository. Builds are notarized for macOS when repository signing secrets are configured; otherwise the macOS DMG is unsigned and Gatekeeper requires right-click → Open.

## What's new in v0.4.2

* **Installer selected-tier readability fix:** `.tier-mark` now establishes its own positioning context, so the selected tier's green mark fill stays inside the 20 px checkbox instead of stretching over the whole card and hiding the tier name/tagline/figures. The selected card keeps its dark canvas background and cream text.
* **Version bump:** 0.4.2 across Cargo, Tauri, GUI, fuzz, package manifests, README, Homebrew cask, and `update.json`.

## What's new in v0.4.1

* **Update manifest fallback:** Help → Check for Updates now tries the canonical `raw.githubusercontent.com` manifest, then jsDelivr, then the GitHub Contents API (raw media type) when a network blocks or times out on the first host. Connect timeout is 4 s and each endpoint is bounded to 10 s, so a blocked raw.githubusercontent.com no longer leaves the updater stuck on `timeout: connect`. Built-in fallback URLs still require official GitHub release asset URLs.
* **RAR external-CLI card removed:** the RAR creation preset metadata and password hint were removed from the GUI; RAR remains read-only extraction through `rarchive` (with external `rar` fallback for advanced RAR features). The CLI external RAR creation backend is unchanged.
* **Version bump:** 0.4.1 across Cargo, Tauri, GUI, fuzz, package manifests, README, Homebrew cask, and `update.json`.
* **Updating from 0.3.0:** the 0.3.0 binary only knows `raw.githubusercontent.com`; if that host is blocked on your network, download the v0.4.1 asset for your platform manually from the Download table above. 0.4.1 and later use the fallback chain automatically.

## What's new in v0.4.0

* **KGB v3 block container (`KRATKGB\x03`):** new KGB archives are split into independent blocks (default 1 MiB), compressed in parallel with rayon, and carry per-block CRC-32 plus a block index. Optional Reed–Solomon parity blocks (0–4 per 255-block stripe) recover corrupted blocks; optional per-block XChaCha20-Poly1305 encryption uses Argon2id. Existing `KRATKGB\x01`/`\x02` archives remain readable. See [`docs/KGB_V3_FORMAT.md`](./docs/KGB_V3_FORMAT.md).
* **Legacy format readers (read-only):** LHA/LZH, ARJ, ZOO, ARC, PAK and CAB archives can be listed, tested, previewed and extracted through `unarc-rs` with Krat's path sanitizer, bomb guard, conflict policies and staging. Creation/update of these formats is refused; see [`docs/LEGACY_FORMATS_ROADMAP.md`](./docs/LEGACY_FORMATS_ROADMAP.md).
* **Archive editing and conversion:** `krat d/delete`, `krat rename`, `krat convert` and `krat c --volume-size SIZE` (plus GUI Command → Delete selected entries / Rename selected entry / Convert archive) edit archives atomically via staged extraction + rewrite. RAR and legacy formats stay read-only.
* **RAR creation hidden from the GUI archive options:** RAR is no longer offered in the Add drawer; extraction stays fully available (independent `rarchive` plus external `rar` fallback for legacy/advanced RAR features). An optional external RAR CLI backend remains available through the CLI (`krat c --format rar`) when a licensed `rar` is installed; it is not bundled due to RARLAB licensing.
* **KGB v2 codec profile:** Krat's v2/v3 codec profile adds order-5/order-7 context models for levels 1–9 (with matching memory-budget accounting); v1 archives remain decodable with the original profile.
* **Legacy KGB status:** `.kge` archives are detected and refused with a clear message; KGB2 PAQ1–PAQ5/PAQ7 remain refused (PAQ6/stored and KGB2 AES stored/PAQ6 are supported). See [`docs/LEGACY_KGB_COMPATIBILITY.md`](./docs/LEGACY_KGB_COMPATIBILITY.md).
* **Hugeicons UI:** toolbar, path bar, row icons and close controls now use Hugeicons Free (MIT) SVGs, with attribution in `apps/krat-gui/dist/js/hugeicons.js`.

## What's new in v0.3.0

* **Installer Builder (`.kratinst`):** Tools → Create Installer… packages selected files into a single cross-platform signed installer with five speed/size tiers (`Fastest` ZIP, `Quick` ZIP max, `Balanced` 7z, `Small` 7z max, `Smallest` ZPAQ), custom product metadata, Welcome title/body, Terms title/body/checkbox label/require-accept, a sidebar PNG/JPEG/WebP image, optional VirusTotal cloud scan before packing, and an Ed25519/minisign signature from Krat Archiver's local installer key. File → Open installer… plays a dedicated Welcome → Terms checkbox → Destination → Install → Done wizard, re-verifies the signature/payload/side image, extracts with the normal Zip-Slip/bomb guards, and writes `.krat-installer-receipt.json`. **Standalone export:** on macOS the result panel can export a `.dmg` bundling `Krat.app`, the `.kratinst` payload and a launcher app (`Install <Product>.app`); on Windows it generates and builds an NSIS `.exe` when `makensis` is installed. OS signing uses `CODESIGN_IDENTITY` (macOS) or `WINDOWS_CERT_PFX`/`WINDOWS_CERT_PASSWORD` + `signtool` (Windows), falling back to ad-hoc/unsigned with a warning. See [`docs/INSTALLER_FORMAT.md`](./docs/INSTALLER_FORMAT.md) and the [use-case comic](./docs/krat-installer-use-case.png).
* **WinRAR-style compression levels:** Create drawer shows explicit level labels (`Store (0)` … `Maximum (9)`) for ZIP/7z/KGB, `ZPAQ 0–5`, and `Store (m0)` … `Best (m5)` for RAR, alongside estimated output size/ratio per preset.
* **RAR creation through an installed RAR tool:** optional preset when a licensed WinRAR/RAR CLI is found on PATH or via `KRAT_RAR_BIN` (`-ma5`, `-m0`–`-m5`, `-hp` password/header encryption); not bundled due to RARLAB licensing. Extraction stays independent pure-Rust `rarchive`.
* **Quick Look preview for solid archives:** KGB (native/legacy), KGB2, solid 7z/RAR and ZPAQ now support bounded text/hex previews via capped extraction/sinks; limits and temp cleanup apply.
* **ZPAQ progress/cancel:** libzpaq runs in a helper process (`--krat-zpaq-helper`); extraction progress tracks extracted files, creation progress tracks archive growth, and Cancel kills the helper mid-run. Creation uses up to 16 threads.
* **In-app updater + TCC-friendly downloads:** Help → Check for Updates… reads `update.json` from the public GitHub repo, compares versions, and downloads with progress/cancel into Krat's app-data `updates/` folder (not Downloads), verifies SHA-256 before keeping, and opens the OS installer. Launch no longer auto-restores macOS `Desktop`/`Documents`/`Downloads` folders, so Downloads TCC prompts no longer appear on every launch.
* **Updater preferences & signing:** automatic checks can be disabled in Preferences; the updater/release workflow and public repository links are included.

## What's new in v0.2.0

* **Add/update archives:** `krat a` / GUI Add to archive with ZIP raw-copy fast path, atomic 7z/KGB/ZPAQ rewrites and parallel ZIP creation. The preset picker shows an estimated output size and ratio for every preset from the analyzer, plus a clearly labelled read-only RAR extraction entry.
* **Conflict policies:** overwrite, skip, auto-rename and GUI “Ask me” pre-flight checks; an explicit archive password field in Extract and Test drawers.
* **Split volumes & benchmark:** `krat split --parts/--size`, transparent opening of any `.001`–`.999` part, and real round-trip-verified `krat bench`.
* **Desktop workflow:** Preferences (default destination/preset/conflict policy, verify-first, shell integration toggle, automatic update checks), Open Recent, persisted folder/sort/window state, extract-and-open, update mode, one-click recommended preset, Windows Explorer registry integration and default-installed shell actions.
* **In-app updater:** Help → Check for Updates… fetches `update.json` from the GitHub repository (`https://raw.githubusercontent.com/legionsa/Krat-Archiever/main/update.json`), compares the release version, picks the asset for macOS/Windows/Linux, shows release notes and size, downloads with progress/cancel to `Krat’s application-data `updates/` folder, verifies the manifest SHA-256 before keeping the file, and offers Open installer / Reveal in folder. Automatic checks on launch can be disabled in Preferences; nothing installs silently.
* **Extraction & cryptography:** KGB2 AES-256 decryption for stored/PAQ6 archives, non-solid RAR preview, safe relative RAR symlinks with `--allow-symlinks`, hardened path sanitizer (Windows device names, ADS, trailing dots/spaces, controls), owner-only temp files, strict webview CSP and executable auto-open blocklist.
* **Brand & distribution:** Krat logo/app icons, README hero, CI/release workflows with fail-closed macOS signing/notarization, `SHA256SUMS`, Linux desktop/Nautilus packaging, Homebrew cask, fuzz targets, and hardened security documentation.

<p align="center">
  <img src="./docs/krat-installer-use-case.png" width="860" alt="Krat use-case comic: open legacy archives, choose a size/speed tier, customize and sign an installer, minimal installer wizard">
</p>

## What Krat does

| Format | List / Test / Extract | Create | Notes |
| :--- | :--- | :--- | :--- |
| **`.zip`** | Yes | Yes | Deflate output with selectable level, ZIP64, WinZip AES-256 and ZipCrypto on read. Reads Stored, Deflate, Bzip2, Zstd, LZMA, XZ and PPMd entries. |
| **`.7z`** | Yes | Yes | Solid LZMA2 writing with optional AES-256 and encrypted headers. Reads LZMA, LZMA2, PPMd and BZip2 streams. |
| **`.rar`** | Yes | CLI only via installed WinRAR/RAR CLI (`rar` or `KRAT_RAR_BIN`; not bundled; hidden in the GUI) | Reads RAR 1.5–5.x, solid streams, RAR methods store/LZ/PPMd/audio, RAR5 filters, AES-128/256 and volumes through the independent MIT pure-Rust `rarchive`; unsupported RAR 1.3/1.4, custom RarVM, PKWARE strong encryption and >4 GB dictionaries fall back to the external `rar` CLI (staged, sanitized extraction) when installed. CLI creation via external `rar` (`-ma5`, levels m0–m5, `-hp` header-encrypted passwords); native RAR creation is not included (RARLAB license). See [`docs/RAR_COMPATIBILITY.md`](./docs/RAR_COMPATIBILITY.md). |
| **`.kgb`** | Yes (Krat v1/v2/v3; legacy KGB 1.x; KGB2 PAQ6/stored, plus KGB2 AES-encrypted stored/PAQ6 with password) | Yes (Krat v3 block container; v1/v2 archives still readable) | Clean-room Rust context-mixing codec with `-m0` to `-m9` memory presets and optional XChaCha20-Poly1305 (Argon2id) encryption. New archives use `KRATKGB\x03` (parallel blocks, per-block CRC, optional Reed–Solomon parity recovery, optional per-block encryption); `KRATKGB\x01`/`\x02` decode with the original/v2 profiles. A read-only compatibility reader decodes legacy `KGB_arch -N`, KGB2 PAQ6/stored archives and KGB2 AES-256 encrypted stored/PAQ6 payloads (checksum-verified). |
| **`.lha` / `.lzh`** | Yes (read-only) | No | LHA/LZH stored `-lh0-` and common methods via `unarc-rs`; shared Krat security guards. |
| **`.arj`** | Yes (read-only) | No | ARJ stored and compressed methods via `unarc-rs`; read-only. |
| **`.zoo`** | Yes (read-only) | No | ZOO stored entries via `unarc-rs`; read-only. |
| **`.arc` / `.pak`** | Yes (read-only) | No | ARC/PAK stored, crunched and distilled methods via `unarc-rs`; read-only. |
| **`.cab`** | Yes (read-only) | No | Microsoft Cabinet stored and MSZIP entries via `unarc-rs`; read-only. |
| **`.zpaq`** | Yes (with `zpaq` feature) | Yes | JIDAC archives through `zpaq_rs` wrapping `libzpaq`, including native `-key` encryption. Enabled by default in the desktop app. |

### Krat-specific features

* **Installer Builder (`Tools → Create Installer…`):** builds one signed `.kratinst` package from selected files with five compression/speed tiers, Welcome/Terms pages, an acceptance checkbox, side image, optional VirusTotal pre-scan (hash lookup; opt-in upload ≤32 MiB), and a Krat Archiver Ed25519 signature. Runtime wizard verifies signature/payload hashes, enforces terms, extracts to a chosen folder with normal security guards, and records a receipt. See [`docs/INSTALLER_FORMAT.md`](./docs/INSTALLER_FORMAT.md).
* **Compression levels:** WinRAR-style labels for ZIP/7z/KGB (`Store` … `Maximum`) and ZPAQ 0–5; the builder shows estimated output size/ratio. RAR creation is hidden from the GUI (optional external `rar` CLI via CLI only); extraction remains independent `rarchive` with external fallback.
* **Compressibility and RAM estimator (`krat analyze` / Analyze view):** samples up to 64 MB, computes order-0 and order-1 conditional entropy, estimates content-defined chunk dedup, and forecasts output size plus peak pack/unpack RAM for all four presets. A 1 GB folder usually answers in well under a second.
* **Plain-language presets:** Compatible (`zip`), Balanced (`7z` LZMA2), Extreme (`zpaq`), Legacy KGB (`.kgb`, PAQ6 lineage with `-m0`..`-m9`).
* **Security-first extraction:** rejects absolute paths, `..` traversal, Windows drive prefixes, Windows reserved device names (`CON`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`, also with extensions), alternative data-stream colons, trailing dots/spaces and control characters, symlinks by default and decompression-bomb ratio or size violations. Files are staged to a temporary name, CRC-checked, then renamed into place. Wrong passwords fail before any corrupt output is committed.
* **Integrity checks (`krat t` / Test view):** verifies stored CRC-32 values on ZIP, 7z, KGB and RAR, and uses `rarchive` / libzpaq's own test modes for the checksums those formats carry.
* **Add or update existing archives (`krat a` / GUI Add to archive):** append new files or replace same-path entries while keeping everything else. ZIP uses a raw-copy fast path (no recompression of untouched entries); 7z, KGB and ZPAQ are rebuilt atomically from a staged extraction, so a failed update never corrupts the original. Preset/level/password match the archive format.
* **Conflict policies:** extraction supports overwrite, skip existing, keep both (auto-rename `name (1).ext`) and an Ask mode in the GUI that checks the destination first and lets you decide before any file is written. Works for ZIP, 7z, RAR, ZPAQ, native KGB and legacy KGB.
* **Split / multi-volume archives (`krat split`):** split any archive into numbered `.001`, `.002`, ... parts by count or byte size. Opening, listing, testing, previewing or extracting the `.001` part transparently joins contiguous parts into a cleaned-up temp file and reports the format as split.
* **Built-in benchmark (`krat bench`):** runs create → extract → byte-for-byte verification over a deterministic built-in corpus (or your own paths) for ZIP, 7z, KGB and optional ZPAQ, reporting stable timings, throughput and ratio.
* **Preferences and durable UI state:** preference drawer for default extraction folder, default compression preset, default conflict policy, verify-before-extract, automatic update checks and the operating-system shell integration toggle. Recent archives, last folder, column sort, sort direction and window size persist in `settings.json` in the app config folder; drawers, modals and previews trap focus and restore it on close. Shell integration (macOS Finder Quick Actions or Windows Explorer context-menu registry entries) is installed by default on first launch unless you turn it off in Preferences.
* **Extract and open:** preview modal has “Open with default app” (also Command > Open selected entry, `Cmd+Shift+O`) which extracts one member to a private temp folder (mode `0700`, file mode `0600` on Unix) and hands it to the OS default application. Executable/script formats (`.exe`, `.app`, `.command`, `.bat`, `.sh`, `.ps1`, Office macros, installers, libraries and similar) are refused by auto-open so a hostile archive cannot launch code with one click. The webview uses a strict Content-Security-Policy (`script-src 'self'`; no remote origins).
* **Desktop GUI:** A Tauri 2 archiver window with the familiar file-manager layout (menu bar, icon toolbar, breadcrumb path bar, sortable detail list, status bar) restyled with the dark chalkboard language of [`DESIGN.md`](./DESIGN.md). It has drag and drop, password prompts, Quick Look style entry previews with default-app opening, per-file compressed ratio column, "Extract as" rename, test-before-extract with failed-entry flags, add/update mode for the open archive, conflict policy picker with an Ask dialog, batch compression (one archive per source), sequential extraction of several archives, Open Recent, Preferences, keyboard-first navigation, One-click recommended preset from the Analyzer, live progress with throughput, ETA and a live process RAM gauge, cancel buttons, filterable entry tables, split `.001` part recognition, unsupported-member reporting and magic-byte diagnostics with a matching `krat` CLI command when an archive fails to open.
* **macOS Finder integration and Windows Explorer integration:** two Quick Actions appear on right-click for compressing files or folders with Krat as `.zip` or `.zpaq` (installed by default; removable from Preferences), plus document associations so double-clicking a `.rar`, `.kgb`, `.zpaq` or split `.001` part opens Krat and extracts it to a sibling folder with a Cancel button in the progress drawer. On Windows the same two verbs are registered under `HKCU\Software\Classes\*\shell` and `HKCU\Software\Classes\Directory\shell` at startup and by the NSIS installer, with no administrator rights required; Preferences toggles registration on/off.
* **Safe by default:** `#![forbid(unsafe_code)]` on `krat-core`, `krat-paq6`, `krat-formats`, `krat-cli` and the Tauri backend. The only C++ FFI is the optional `zpaq_rs` crate behind the `zpaq` Cargo feature. No telemetry. Archiving remains local; the only outbound requests are the optional GitHub update-manifest check and explicit update downloads. `cargo-fuzz` targets live in `fuzz/`, and the deterministic `fuzz_smoke` test mutates 200 archive inputs on every `cargo test`.

---

## Prerequisites

* **Rust** stable (`rustc >= 1.89`) via [rustup](https://rustup.rs/)
* **C/C++ build toolchain**: a C compiler (`cc` / `cl`) is needed by transitive crates such as `zstd-sys` and `bzip2-sys`. A C++ compiler is additionally needed when building `zpaq_rs` (the `zpaq` feature, enabled by default for the GUI):
  * macOS: `xcode-select --install`
  * Linux: `build-essential`
  * Windows: MSVC Build Tools
* **Node.js + Tauri 2 CLI** only if you want the `npm run tauri ...` workflow (`cargo run -p krat-gui` works without Node)

The CLI skips the optional libzpaq C++ codec unless the `zpaq` feature is enabled:

```bash
cargo build --release --bin krat
cargo build --release --bin krat --features zpaq   # adds .zpaq support
```

Run the desktop app:

```bash
cargo run --release -p krat-gui
# or, using the Tauri CLI:
cd apps/krat-gui
npm install
npm run dev
npm run build
```

Run tests:

```bash
cargo test --workspace
cargo test -p krat-formats --features zpaq
```

---

## CLI usage

```bash
# Forecast entropy, dedup, output size and peak RAM before compressing
krat analyze ./backup-folder
krat analyze ./backup-folder --json

# List archive contents (format is detected from magic bytes, not the extension)
krat l archive.rar

# Verify integrity without writing files
krat t archive.7z
krat t locked.zip -p "password"

# Extract safely (Zip Slip, bomb caps and symlink rejection on by default)
krat x archive.kgb -o ./output
krat x archive.zip -o ./output --select "logs/app.log" --no-overwrite
krat x archive.rar --max-total-mb 2048 --max-ratio 200

# Create archives with presets or an explicit format
krat c ./logs --preset compatible -o logs.zip
krat c ./logs --preset balanced   -o logs.7z -m 6
krat c ./logs --preset extreme    -o logs.zpaq        # needs --features zpaq
krat c ./logs --preset legacy-kgb -o logs.kgb -m 3    # -m0..-m9 memory presets
krat c ./logs --preset balanced   -o logs.7z -p "password"

# Add or replace files in an existing archive (ZIP fast path; 7z/KGB/ZPAQ rewrite atomically)
krat a logs.zip ./new-notes.txt ./logs/app.log
krat a ./logs.7z ./new-folder -m 1

# Edit archives: delete/rename entries, convert formats, create split volumes directly
krat d logs.zip "logs/old.txt"
krat rename logs.zip "logs/old.txt" "logs/new.txt"
krat convert logs.7z logs.kgb -m 3
krat c ./logs --preset legacy-kgb -o logs.kgb --volume-size 64MiB

# Conflict policies on extract: overwrite (default), skip, rename
krat x archive.zip -o ./output --conflict skip
krat x archive.zip -o ./output --conflict rename

# Split into numbered parts and open any part transparently (resolves to .001)
krat split archive.kgb --parts 4
krat split archive.zip --size 64MiB
krat l archive.kgb.001
krat x archive.kgb.001 -o ./output
krat t archive.kgb.002

# Built-in or custom round-trip benchmark
krat bench --formats zip,7z,kgb --json
krat bench ./my-folder --formats zip,7z,kgb,zpaq

# Explicit format, JSON output, quiet mode
krat c ./logs --format 7z -o bundle.bin --json
krat --quiet t archive.kgb
```

Global flags: `-p/--password` (or `KRAT_PASSWORD`), `--json`, `-q/--quiet`.
Extract flags: `-o/--output`, `--select <ENTRY>` (repeatable), `--conflict overwrite|skip|rename`, `--no-overwrite` (legacy alias for skip), `--allow-symlinks`, `--max-total-mb`, `--max-ratio`.
Create flags: `-o/--output`, `--preset compatible|balanced|extreme|legacy-kgb`, `--format zip|7z|kgb|zpaq`, `-m/--level 0..9`, `--volume-size SIZE`.
Update (`a` / `add` / `update`) flags: positional archive + paths, `-m/--level`, `--preset` (must match the archive format).
Edit flags: `d/delete ARCHIVE ENTRY...`, `rename ARCHIVE FROM TO`, `convert SOURCE OUTPUT [--format] [--preset] [-m] [--new-password]`.
Split flags: positional archive, `--parts N`, `--size HUMAN` (e.g. `64MiB`), `--output-base PATH`, `--remove`.
Bench flags: optional paths, `--formats zip,7z,kgb,zpaq`, `--level 0..9`.

Capabilities:
  - `.rar` creation is hidden from the GUI archive presets by design. The optional CLI backend (`krat c --format rar`) works only when a licensed WinRAR/RAR CLI (`rar`, or `KRAT_RAR_BIN`) is installed; Krat does not bundle a RAR encoder. It uses `rar a -ma5` with levels `-m0`–`-m5` and optional `-hp` header-encrypted passwords; passwords are passed to that external tool and may appear in its process list.
  - RAR reading/extraction stays independent (`rarchive`, MIT) and never links RARLAB/UnRAR code. Unsupported RAR features (RAR 1.3/1.4, custom RarVM, PKWARE strong encryption, RAR7 >4 GB dictionaries) use the external `rar` CLI fallback when installed; without it they fail with the named member/reason.

---

## Desktop GUI

The GUI lives in [`apps/krat-gui`](./apps/krat-gui): a Tauri 2 Rust backend in `src-tauri/` and a dependency-free ES module frontend in `dist/` (bundled Inter Tight font, no build step). The layout borrows the classic archiver window from KuaiZip and WinZip (menu bar, icon toolbar, path bar, detail list, status bar) while every surface follows the GSAP-derived dark canvas, cream type, hairline rules and five-color category language in [`DESIGN.md`](./DESIGN.md).

**Window anatomy**

* **Menu bar:** File, Command, Tools and Help menus with real actions: open archive, choose folder, Open Recent (last 8) + Clear Recent Archives, close archive, compress, add to archive, extract, verify, analyze, stop current job, Preferences… (`Cmd+,`), new archive, install Finder Quick Actions, reveal in Finder, Check for Updates…, About Krat.
* **Icon toolbar:** Add (compress), Extract to, Test, Analyze, Open archive and Up, drawn as custom 1.5px cream line icons on dark tiles with category colors: green for Add, orange for Extract, blue for Test, lilac for Analyze.
* **Path bar:** an editable folder path in browse mode, or the archive path with format, size, solid and encryption tags in archive mode. The archive mode adds a live entry filter and a Close archive button. Up navigates parents or leaves an archive back to its folder.
* **Detail list:** browse local folders with Name, Size, Item type and Date modified columns; open archives as entries with Name, Size, Ratio, Type (method) and Date modified plus inline tags for encrypted, symlink, unsupported and failed members. Ratio shows per-entry packed size where the format records it and is grayed out as "solid" for KGB archives. Every column header is clickable to sort ascending or descending, with the active arrow and `aria-sort` state exposed.
* **Keyboard first:** roving row focus with arrow keys, `Space` toggles selection, `Enter` opens a folder/archive or previews an entry, `Cmd+A` selects all, `Delete` clears selection, `Cmd+O` opens an archive, `Cmd+Shift+O` opens the selected entry in its default app, `Cmd+L` edits the path (breadcrumb segments are clickable), `Cmd+F` filters archive entries, `Cmd+,` opens Preferences, `Esc` closes the top panel. Modal, preview and drawer Tab focus is trapped and restored to the invoking control on close.
* **Status bar:** folder and file totals, uncompressed bytes, selection count, failed checks and archive tags, echoing KuaiZip's footer strip.

**Drawers**

* **Add (compress):** sources, preset list (prefilled from Preferences), destination, level, optional password, a live RAM forecast and Start. While running it shows progress, throughput, ETA, current path, a process RAM gauge compared with the forecast, and Cancel. The close button stays locked until the job finishes or is cancelled. When an archive is open, the toolbar Add button or Command > Add to archive opens the same drawer in **update mode**: destination and format preset are locked to the open archive, new/replacement entries replace same-path members while keeping the rest, and the open archive refreshes when the atomic update finishes. Dropping files or folders onto an open archive opens update mode prefilled.
* **Analyzer:** opens from the Analyze toolbar button for selected items (or the current folder), shows the compressibility tier, 2x2 entropy and dedup stats, recommendation and per-preset size and RAM forecasts. A one-click **Use recommended: <preset>** button applies the recommended preset and opens the compressor with those sources; the existing preset radio + Create button remains.
* **Extract to:** destination folder (prefilled from Preferences when set), an **archive password** field for encrypted ZIP, 7z, RAR, KGB, legacy KGB2 AES and ZPAQ archives (Krat also prompts automatically when needed), conflict policy selector (overwrite / skip / rename / ask), optional "Extract as" rename for a single selected file, selected entry summary, unsupported-member list, "Test archive checksums before extracting" toggle (default from Preferences), security note and Cancel support. When verification is on, Krat runs the integrity test first, stops if any entry fails and flags those entries in the list; "Extract anyway" remains available. When policy is “Ask me”, Krat checks the destination first; if files already exist it shows the count and sample names with Overwrite / Skip / Keep both / Cancel buttons before writing anything. Every file is staged to a temp name and moved into place only after its CRC matches.
* **Preferences:** default extraction folder, default compression preset, default conflict policy, verify-before-extract, and Finder Quick Actions install toggle with live install status (macOS; hidden elsewhere). Saves to `settings.json` in the app config folder. Recent archives, last folder, browser/archive sort, and window size are restored on next launch.
* **Test:** verifies stored checksums without writing to disk, reports OK or FAILED with per-file failures, flags failing entries in the archive list, and includes an archive password field for encrypted archives.
* **Quick Look preview:** select one file and use Command > Quick Look preview, or double-click the entry. Shows metadata, CRC-32 and a bounded text or hex preview for ZIP, 7z/RAR (solid or non-solid), ZPAQ and KGB/KGB2 entries; safety caps refuse giant solid streams cleanly. "Open with default app" extracts a single member to a temp folder and opens it with the OS default app; "Extract this file" runs a one-file extraction. Command > Open selected entry / `Cmd+Shift+O` does the same without opening preview.
* **Batch jobs:** with two or more selected sources in Add, "Create one archive per source" writes one archive per item sequentially. With one or more archive files selected in the folder browser, Extract to extracts them one after another; launching several archives from Finder queues them in the same drawer. Every batch shows per-task status and supports Cancel to stop the remaining queue.
* **Diagnostics on failure:** a failed archive open shows the first bytes, detected signature, a reminder that extensions are not trusted, and a copyable `krat t` or `krat analyze` command for the same file. Unreadable folders offer Retry, Open in Finder, Go home and Choose folder.

**Drag and drop:** drop an archive anywhere to open it; drop files or folders to open the Add drawer prefilled with them.

### macOS Finder integration

Running the macOS build once installs two Automator Quick Actions into `~/Library/Services` (also available from Tools > Install Finder Quick Actions):

* **Compress with Krat (.zip)** runs `krat-gui --compress zip` with the selected Finder items, opening the Add drawer prefilled and auto-started.
* **Compress with Krat (.zpaq)** runs `krat-gui --compress zpaq` for the ZPAQ extreme tier.

The app bundle also declares document types for `.zip`, `.7z`, `.rar`, `.kgb` and `.zpaq` (`.kgb` and `.zpaq` are exported UTIs owned by Krat; `.rar` is registered as an opener). When LaunchServices hands one or more files to Krat, the app opens them and extracts each sequentially to a sibling folder named after the archive, with a batch queue, per-task status and a Cancel button in the Extract drawer. Legacy `.kgb` files decode through the same path. On other platforms, passing an archive path as the first command-line argument triggers the same flow.

In Finder, if you do not see the actions immediately, look under right-click > Quick Actions (or Services). `.zip` and `.7z` remain alternate handlers so archive utilities you already chose as default keep working; choose Open With > Krat, or set Krat as the default for those extensions if you want double-click extraction for them too.

The frontend falls back to a deterministic preview bridge when opened in a plain browser without Tauri (`python3 -m http.server` inside `apps/krat-gui/dist`). In that mode a **preview data** label appears in the header and all archive and folder data is synthetic. URL parameters `?os=extract`, `?os=compress-zip` and `?os=compress-zpaq` simulate an OS launch request for preview testing.

---

## Project structure

```text
krat/
├── Cargo.toml                     # Workspace root
├── README.md
├── PRD.md                         # Product requirements and implementation status
├── DESIGN.md                      # Visual direction used by the GUI
├── assets/                        # Krat SVG/PNG logo used by README and app icons
├── crates/
│   ├── krat-core/                 # Unified traits, types, magic sniffing, security guards, analyzer, conflict helper
│   ├── krat-paq6/                 # Clean-room context-mixing codec, .kgb v1 container, defense/legacy decoders (PAQ6 + AES)
│   ├── krat-formats/              # Adapters for zip, 7z, rar, kgb, optional zpaq, update, split, preview, creation dispatch
│   ├── krat-installer/            # Signed .kratinst format, signing, VirusTotal scan, builder/installer core
│   └── krat-cli/                  # `krat` CLI (analyze, l/t/x/c/a/split/bench, clap)
├── apps/
│   └── krat-gui/
│       ├── dist/                  # index.html, styles.css, js modules (incl. prefs.js), Inter Tight font
│       └── src-tauri/             # Tauri 2 commands, dialogs, progress events, settings persistence, Finder actions
├── fuzz/                          # cargo-fuzz targets (sniff, open archive, legacy PAQ6) + README
├── scripts/                       # build-universal.sh, notarize.sh, install-linux-desktop.sh
├── packaging/                     # macOS entitlements, Linux desktop/MIME/Nautilus scripts, Homebrew cask
├── .github/workflows/             # CI matrix and release workflow
├── update.json                     # Release manifest checked by the in-app updater
├── docs/INSTALLER_FORMAT.md       # .kratinst layout, signing, VirusTotal scan, runtime safeguards
├── docs/krat-installer-use-case.svg/.png  # Minimalist use-case comic embedded above
└── docs/DISTRIBUTION.md           # Universal build, notarization, Linux/Windows, Homebrew, fuzzing, updater
```

### How the unified layer works

* `krat-core` defines `Format`, `Preset`, `ConflictPolicy`, `EntryMeta`, `ArchiveInfo`, `Progress`, `ProgressSink`, `CancelToken`, `SecurityLimits`, `BombGuard`, `StagedFile`, `resolve_conflict_target` and the `ArchiveReader` / `ArchiveWriter` traits. CLI and GUI call the same functions in `krat-formats`.
* `krat-formats` detects the format from magic bytes via `krat_core::sniff`, dispatches to a per-format reader, shares extraction security checks and conflict policy handling, joins split `.001` parts transparently, handles add/update (`update.rs`), splitting (`split.rs`) and Quick Look preview (`preview.rs`). The CLI and Tauri commands never write archive-specific code.
* **ZIP creation runs in parallel** through `zip`'s rayon-backed writer when unencrypted and level > 0, falling back to the sequential path for encrypted archives. The codec hot loops in `krat-paq6` were tuned for speed while preserving a byte-identical bitstream (locked by a determinism checksum test and compared against a pre-tuning release binary).
* **Legacy KGB2 AES:** KGB2 encrypted payloads use AES-256-ECB with a zero-padded 32-byte password key and a header checksum (`sum(bytes) mod 9223372036854780000`). Krat decrypts stored and PAQ6 payloads to a private temp file, verifies the checksum, maps mismatches to `WrongPassword`, and removes the temp file on every exit path.
* `krat-paq6` implements the KGB codec. The stream is solid: files are concatenated, compressed with a binary arithmetic coder driven by logistic context mixing (order-0/1 direct tables, hashed order-2/3/4/6/8 tables, word and sparse models, a match model, two mixers and an SSE/APM stage). Metadata, per-file CRC-32 and header hash live in a versioned `KRATKGB\x03` block container (new archives; `KRATKGB\x01`/`\x02` archives remain readable with their original profiles). Memory budgets follow the classic PAQ6 `-m0`..`-m9` scale (1.5 MB up to about 1.6 GB), and the same codec runs in both directions.
* With a password, the payload is encrypted in 1 MiB chunks with XChaCha20-Poly1305. Chunk nonces use a random 16-byte base plus a counter, and each chunk authenticates the header hash and a final-chunk flag so truncation or reordering fails. The key comes from Argon2id (19 MiB, 2 passes, 1 lane). Header metadata stays readable; CRCs are verified after decryption.

### `.kgb` details

| Field | Value |
| :--- | :--- |
| Magic | `KRATKGB\x03` (8 bytes, current v3 blocks) / `KRATKGB\x02` (v2) / `KRATKGB\x01` (v1, readable) |
| Flags | bit 0 = encrypted payload |
| Mem level | `0..=9`, maps to `-m0`..`-m9` budgets |
| Header | entry table (path, kind, size, CRC-32, mtime, optional symlink target), truncated SHA-256 header hash |
| Encryption | XChaCha20-Poly1305 chunked AEAD, Argon2id key derivation, salt and nonce base in header |
| Legacy magic | `KGB_arch -` (KGB 1.x, PAQ6/stored), `KGB2` (KGB 2 beta; stored/PAQ6, optional AES-256-ECB), PAQ1–5/7 detected and refused with a clear reason |

---

## Current limits

Krat is honest about what does not work yet:

* **Legacy KGB coverage is decode-only.** `KGB_arch -N` (KGB 1.x) and KGB2 PAQ6 or stored entries are listed, tested and extracted bit for bit, including KGB2 AES-256 encrypted stored/PAQ6 payloads when a password is supplied (checksum verified; wrong/missing password reports a clean error). KGB2 archives compressed with PAQ1 through PAQ5 or PAQ7 and KGB1 encrypted `.kge` files are detected and refused with a clear explanation (see [`docs/LEGACY_KGB_COMPATIBILITY.md`](./docs/LEGACY_KGB_COMPATIBILITY.md)). Krat writes new `.kgb` files in its documented v3 block container (`KRATKGB\x03`) and still reads Krat v1/v2 archives unchanged. Full PAQ1-5/7 compatibility remains a future milestone.
* **RAR creation and advanced RAR decoding are not native.** Native RAR encoding is proprietary and not included. RAR creation is hidden from the GUI archive presets by design. The optional CLI backend (`krat c --format rar`) works only via an installed, licensed WinRAR/RAR command-line tool (`rar`/`KRAT_RAR_BIN`, `-ma5`, levels m0–m5, `-hp` passwords; passwords are passed to that tool and may appear in its process list). When `rarchive` refuses RAR 1.3/1.4, custom RarVM programs, PKWARE strong encryption or RAR 7 dictionaries over 4 GB, Krat falls back to the same external RAR CLI for listing (`rar lb`, names only, sizes shown as 0), test (`rar t`) and extraction (`rar x` into a private `0700` staging folder, then sanitized/conflict/bomb-guarded moves into the destination; `-p` passwords). Without that tool those archives are refused with the named member/reason. Add to archive on a RAR or legacy KGB archive fails with a read-only message.
* **ZPAQ runs libzpaq's JIDAC engine in a helper process for progress and mid-run cancel.** The CLI/app re-invokes itself with `--krat-zpaq-helper`; the parent tracks extracted file sizes (or archive growth during creation) and kills the helper when Cancel is pressed. In-process library/embedded use falls back to one-pass execution without mid-run cancel. Creation uses up to 16 threads; extraction remains libzpaq's single-threaded decoder. Our creation path stores names relative to the shared source root and refuses a destination inside a source folder because libzpaq scans folders itself. Add/update on ZPAQ rewrites via extraction + recompression.
* **ZPAQ compression speed is slow** by design (context mixing). The estimator labels it accordingly.
* **The KGB codec is slower and generally weaker than tuned PAQ8/ZPAQ** implementations. It is a clean-room, dependency-light, memory-bounded implementation, not a byte-identical clone of PAQ6. Krat writes the v3 block container (`KRATKGB\x03`) with parallel block compression, per-block CRC and optional Reed–Solomon parity recovery; v1/v2 archives remain readable. The v3 reader/writer currently holds the archive image in memory, so very large archives need RAM proportional to archive size. It remains an archival/compatibility tier rather than the fastest everyday choice.
* **Legacy format readers are read-only and method-limited.** LHA/LZH, ARJ, ZOO, ARC/PAK and CAB extraction is delegated to `unarc-rs`; unsupported methods/encryption are refused with a clear error. Creating or updating these formats is not supported; extract and repack into ZIP/7z/KGB/ZPAQ instead.
* **Archive editing rewrites the whole archive.** Delete/rename/convert extract to a private temp directory and rebuild atomically; this costs time proportional to archive size. RAR and legacy formats remain read-only.
* **Quick Look preview** covers ZIP, non-solid/solid 7z and RAR, ZPAQ, and native/legacy KGB entries using bounded extraction/sinks. Very large solid archives or entries beyond the safety caps are refused with a clear error instead of decoding unbounded output; temp folders are cleaned up.
* **Split archives are joined through a temporary file.** Opening `name.001` streams contiguous `.001`, `.002`, ... parts into a unique file in the system temp folder, uses it for list/test/extract/preview, and deletes it when the reader drops. It needs temporary disk space equal to the joined archive; splitting writes new parts and refuses to overwrite existing part names. Any numeric part can be opened; Krat resolves it to the sibling `.001` first part (if `.001` is missing you get a clear message). Missing or non-contiguous tail parts fail archive validation. Keep the archive extension in the part names for encrypted ZPAQ archives (default `archive.zpaq.001`), because libzpaq needs the `.zpaq` extension on the joined temporary file.
* **ZIP add/update fast path preserves existing raw-compressed entries; encrypted or symlink-containing ZIPs fall back to an extract+rewrite update.** `7z`/KGB/ZPAQ updates also extract+rewrite atomically (temp archive + rename). This costs time proportional to archive size. Existing entries are kept only when the update succeeds.
* **Updater opens the OS installer instead of replacing the running app silently.** Downloads are constrained to official GitHub release URLs, validated by platform/extension, capped at 512 MiB, streamed to a `0600` temp file and saved only when the SHA-256 matches the GitHub manifest; macOS DMG/Windows NSIS/Linux AppImage/deb then need the user to open them. The manifest itself is trusted as served over HTTPS from the repository.
* **Standalone installer export is platform-specific and OS signing is optional.** `.kratinst` itself is one cross-platform signed package opened by Krat's runtime wizard. Exporting a standalone `.dmg` (macOS, bundles Krat.app + launcher) or `.exe` (Windows, requires NSIS `makensis`) is available from the builder result panel; Linux standalone export is not implemented. OS signing requires `CODESIGN_IDENTITY` (macOS) or `WINDOWS_CERT_PFX`/`WINDOWS_CERT_PASSWORD` + `signtool` (Windows); without credentials the export is ad-hoc/unsigned and not notarized. VirusTotal scanning needs a free API key (`VIRUSTOTAL_API_KEY` or the builder field), hash lookup only unless upload of unknown files ≤32 MiB is enabled, and skipped-scan builds record a warning. Local installer signing uses Krat's generated Ed25519 key (`installer-signing.key`, mode 0600), not an OS code-signing certificate.
* **`--allow-symlinks` is opt-in.** Safe relative symlinks can be recreated by KGB, ZIP and RAR adapters. Absolute targets and `..` escapes are rejected before any link is created; symlink handling on Windows still depends on the OS policy (Developer Mode or elevation) and RAR/7z links that rarchive cannot materialize are refused with a clear reason.
* **Decompression-bomb ratio checks** rely on declared entry sizes where formats provide them; solid streams and legacy KGB without per-entry checksums rely on total output caps and expansion checks.
* **Local DMGs are not notarized.** No Apple Developer ID identity is configured on this machine, so `dist/Krat_<version>_universal.dmg` is ad-hoc signed and Gatekeeper will reject it on another Mac. The release workflow imports a signing certificate into a temporary keychain and runs `scripts/notarize.sh` to sign/notarize/staple the app and a fresh DMG when full signing credentials are provided; with no credentials it builds an explicitly unsigned DMG, and with partial/incomplete credentials it fails closed. It publishes checksums in both cases. The in-app updater downloads only SHA-256-verified packages from the GitHub release and opens the OS installer; it does not silently replace the running app.


---

See [`docs/LEGACY_FORMATS_ROADMAP.md`](./docs/LEGACY_FORMATS_ROADMAP.md) for a compatibility assessment of abandoned archivers (LHA/LZH, ARJ, ZOO, ARC, PAK, CAB, FreeArc, UHARC, StuffIt, ACE and others) and which are worth integrating into Krat.

## Distribution, CI and fuzzing

* **Universal macOS DMG:** `./scripts/build-universal.sh` builds both `aarch64-apple-darwin` and `x86_64-apple-darwin` via Tauri, stages `Krat.app` with `/Applications`, and writes `dist/Krat_<version>_universal.dmg` with a SHA-256. `--no-dmg` stages the app only.
* **Repository hygiene:** the root `.gitignore` excludes Cargo targets, generated installers/DMGs, `node_modules`, fuzzing corpora, logs, QA screenshots, local editor/agent state and signing credentials.
* **Codesign + notarize:** `./scripts/notarize.sh [path/to/Krat.app|DMG]` requires `CODESIGN_IDENTITY`, `APPLE_ID`, `APPLE_TEAM_ID` and `APPLE_APP_PASSWORD`; it applies the hardened runtime with `packaging/macos/entitlements.plist`, signs nested binaries, submits with `notarytool --wait`, staples and verifies with `spctl`. Without credentials it exits with a clear message. Use Apple Developer ID credentials in CI secrets for public downloads.
* **Linux parity:** `packaging/linux/krat.desktop`, shared MIME definitions, Nautilus “Compress with Krat (.zip/.zpaq)” scripts and `scripts/install-linux-desktop.sh` install desktop entries, icons and MIME database hooks for the current user.
* **Homebrew cask:** `packaging/homebrew/krat.rb` points at the GitHub release universal DMG (cask `sha256` updated per release).
* **CI / release workflows:** `.github/workflows/ci.yml` runs fmt, strict clippy, workspace tests, CLI release build, frontend syntax checks and a macOS Tauri build smoke across Linux/macOS/Windows; `.github/workflows/release.yml` builds universal DMG, NSIS installer and Linux AppImage/deb on `v*` tags and publishes a GitHub Release.
* **Fuzzing:** `fuzz/` contains cargo-fuzz targets for magic sniffing, archive opening/preview, and legacy PAQ6 decoding. Run e.g. `cargo install cargo-fuzz && cargo fuzz run fuzz_open_archive -- -max_total_time=60`. `cargo test` also runs the deterministic `fuzz_smoke` mutation test (200 inputs) every time. See [`fuzz/README.md`](./fuzz/README.md) and [`docs/DISTRIBUTION.md`](./docs/DISTRIBUTION.md).

---

## Windows build

The Rust backend, CLI, file browser, dialogs and archive engine are cross-platform. Windows-specific pieces:

* **Installer:** `tauri.conf.json` configures NSIS (`installMode: currentUser`, WebView2 bootstrapper embedded). Running `npm run build` on Windows produces `Krat_<version>_x64-setup.exe`.
* **Explorer context menu and registry:** on startup Krat registers `Compress with Krat (.zip)` and `Compress with Krat (.zpaq)` for files (`HKCU\Software\Classes\*\shell`) and folders (`HKCU\Software\Classes\Directory\shell`), with `Icon` and `command` values pointing at the current `krat-gui.exe --compress zip|zpaq "%1"` (current-user HKCU, no administrator rights). The same keys are added by `apps/krat-gui/src-tauri/windows/hooks.nsh` during install and removed on uninstall; Preferences can disable registration, which removes the keys on next launch. Terminal servers and roamed profiles can still use the CLI flags below.
* **Double-click extraction:** Tauri registers `.zip`, `.7z`, `.rar`, `.kgb` and `.zpaq` associations from `bundle.fileAssociations`; Windows passes the file path as the first argument, which Krat converts into the same auto-extraction queue used on macOS. `.rar`, `.kgb` and `.zpaq` are owned by Krat; `.zip` and `.7z` are alternate handlers so you can choose Krat via Open With.
* **Linux:** Finder/Explorer integration is hidden; use the packaged desktop file, MIME definitions and Nautilus scripts, or the `--compress zip|zpaq <paths>` and `--extract <path>` flags in shortcuts.

---

## License and third-party notes

Unless noted otherwise, Krat is dual-licensed under **MIT OR Apache-2.0** (see [`LICENSE-MIT`](./LICENSE-MIT) and [`LICENSE-APACHE`](./LICENSE-APACHE)).

1. **Clean-room KGB codec.** The original KGB Archiver (Tomasz Pawlak, GPL-2.0-only) and the FS-make-simple/kgb fork (GPL-2.0-or-later) were not copied. `krat-paq6` is a clean-room Rust implementation from published context-mixing descriptions. The legacy compatibility decoder in `krat-paq6::legacy_paq6` is an independent Rust implementation of the published PAQ6 algorithm (Matt Mahoney, GPL) for reading old `.kgb` archives; its test fixtures were generated with the original algorithm as an interop oracle. Do not paste GPL C++ code into this repository if you want to keep dual MIT/Apache-2.0 licensing.
2. **RAR.** `rarchive` v0.1.2 is pure Rust and MIT licensed. Krat does not use `unrar` / `unrar_sys` (RARLAB's non-OSI UnRAR license), does not bundle `unrar-free` or `7-Zip` RAR code, and ships no RAR encoder. See [`docs/RAR_COMPATIBILITY.md`](./docs/RAR_COMPATIBILITY.md) for the method matrix and why this decoder was chosen.
3. **Dependencies.**
   * `zip` v9.10.1: MIT. Pinned above v9.0.0 for the `RUSTSEC-2026-0548` fix.
   * `sevenz-rust2` v0.30.0: Apache-2.0.
   * `rarchive` v0.1.2: MIT.
   * `zpaq_rs` v1.0.4: wrapper CC0-1.0; bundles `libzpaq` (public domain / Unlicense, see `zpaq/COPYING` in the crate).
   * `tauri` v2: Apache-2.0 OR MIT. `rfd`, `sysinfo`: MIT.
   * Font: **Inter Tight** (SIL Open Font License 1.1), bundled at `apps/krat-gui/dist/fonts/InterTight.ttf` with its license text next to it.
4. **Contributions.** Unless you state otherwise, contributions are dual-licensed as MIT OR Apache-2.0 without additional terms.
