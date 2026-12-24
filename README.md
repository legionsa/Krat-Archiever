<p align="center">
  <img src="assets/logo.svg" width="132" alt="Krat Archiver logo"/>
</p>

<h1 align="center">Krat</h1>

<p align="center"><strong>A memory-safe Rust successor to KGB Archiver.</strong> Dark chalkboard archiver for .zip · .7z · .rar · .kgb · .zpaq.</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-1.89+-orange?logo=rust"/>
  <img src="https://img.shields.io/badge/Tauri-2-blue?logo=tauri"/>
  <img src="https://img.shields.io/badge/formats-.zip%7C.7z%7C.rar%7C.kgb%7C.zpaq-lightgrey"/>
  <img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-green"/>
  <img src="https://img.shields.io/badge/platforms-macOS%7CWindows%7CLinux-lightgrey"/>
  <img src="https://img.shields.io/badge/status-v0.1.0-brightgreen"/>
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
<td>Safe extraction (Zip Slip, bombs, symlinks)</td>
<td>Compressibility &amp; RAM estimator</td>
<td>krat CLI + Tauri desktop</td>
</tr>
</table>
</div>

A memory-safe Rust successor to **KGB Archiver**, with a Tauri 2 desktop app and a scriptable `krat` CLI.

Krat reads and writes everyday archives and extreme-compression tiers in one place. Before a slow job starts, it measures entropy, estimates duplicate content, predicts the output size and shows the peak RAM you need to compress **and** to extract later. Extraction is guarded against path traversal, symlink escapes and decompression bombs.

> **Status:** v0.1.0, early development. The CLI, core crates, clean-room KGB codec, legacy KGB compatibility reader and desktop GUI all build and run. See [Current limits](#current-limits) for the honest gaps around KGB2 algorithms, RAR feature coverage and ZPAQ one-pass cancellation.

![Krat desktop window, preview build with sample data](./docs/screenshot-shell.png)

---

## What Krat does

| Format | List / Test / Extract | Create | Notes |
| :--- | :--- | :--- | :--- |
| **`.zip`** | Yes | Yes | Deflate output with selectable level, ZIP64, WinZip AES-256 and ZipCrypto on read. Reads Stored, Deflate, Bzip2, Zstd, LZMA, XZ and PPMd entries. |
| **`.7z`** | Yes | Yes | Solid LZMA2 writing with optional AES-256 and encrypted headers. Reads LZMA, LZMA2, PPMd and BZip2 streams. |
| **`.rar`** | Yes | No (proprietary) | RAR 1.5 to 5.x, solid streams, AES-256 and volumes through the pure-Rust `rarchive` crate. Unsupported members are named before decoding. |
| **`.kgb`** | Yes (Krat v1, legacy KGB 1.x, KGB2 PAQ6 and stored) | Yes (Krat v1 container) | Clean-room Rust context-mixing codec with `-m0` to `-m9` memory presets and optional XChaCha20-Poly1305 (Argon2id) encryption. A read-only compatibility reader decodes legacy `KGB_arch -N` and KGB2 PAQ6/stored archives. |
| **`.zpaq`** | Yes (with `zpaq` feature) | Yes | JIDAC archives through `zpaq_rs` wrapping `libzpaq`, including native `-key` encryption. Enabled by default in the desktop app. |

### Krat-specific features

* **Compressibility and RAM estimator (`krat analyze` / Analyze view):** samples up to 64 MB, computes order-0 and order-1 conditional entropy, estimates content-defined chunk dedup, and forecasts output size plus peak pack/unpack RAM for all four presets. A 1 GB folder usually answers in well under a second.
* **Plain-language presets:** Compatible (`zip`), Balanced (`7z` LZMA2), Extreme (`zpaq`), Legacy KGB (`.kgb`, PAQ6 lineage with `-m0`..`-m9`).
* **Security-first extraction:** rejects absolute paths, `..` traversal, Windows drive prefixes, symlinks by default and decompression-bomb ratio or size violations. Files are staged to a temporary name, CRC-checked, then renamed into place. Wrong passwords fail before any corrupt output is committed.
* **Integrity checks (`krat t` / Test view):** verifies stored CRC-32 values on ZIP, 7z, KGB and RAR, and uses `rarchive` / libzpaq's own test modes for the checksums those formats carry.
* **Desktop GUI:** A Tauri 2 archiver window with the familiar file-manager layout (menu bar, icon toolbar, breadcrumb path bar, sortable detail list, status bar) restyled with the dark chalkboard language of [`DESIGN.md`](./DESIGN.md). It has drag and drop, password prompts, Quick Look style entry previews, per-file compressed ratio column, "Extract as" rename, test-before-extract with failed-entry flags, batch compression (one archive per source), sequential extraction of several archives, keyboard-first navigation, live progress with throughput, ETA and a live process RAM gauge, cancel buttons, filterable entry tables, unsupported-member reporting and magic-byte diagnostics with a matching `krat` CLI command when an archive fails to open.
* **macOS Finder integration:** two Quick Actions appear on right-click for compressing files or folders with Krat as `.zip` or `.zpaq`, plus document associations so double-clicking a `.rar`, `.kgb` or `.zpaq` file opens Krat and extracts it to a sibling folder with a Cancel button in the progress drawer.
* **Safe by default:** `#![forbid(unsafe_code)]` on `krat-core`, `krat-paq6`, `krat-formats`, `krat-cli` and the Tauri backend. The only C++ FFI is the optional `zpaq_rs` crate behind the `zpaq` Cargo feature. No network calls or telemetry.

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

# Explicit format, JSON output, quiet mode
krat c ./logs --format 7z -o bundle.bin --json
krat --quiet t archive.kgb
```

Global flags: `-p/--password` (or `KRAT_PASSWORD`), `--json`, `-q/--quiet`.
Extract flags: `-o/--output`, `--select <ENTRY>` (repeatable), `--no-overwrite`, `--allow-symlinks`, `--max-total-mb`, `--max-ratio`.
Create flags: `-o/--output`, `--preset compatible|balanced|extreme|legacy-kgb`, `--format zip|7z|kgb|zpaq`, `-m/--level 0..9`.

> `.rar` creation is intentionally absent. The RAR compression algorithm is proprietary and RARLAB's UnRAR license forbids building an encoder from its source.

---

## Desktop GUI

The GUI lives in [`apps/krat-gui`](./apps/krat-gui): a Tauri 2 Rust backend in `src-tauri/` and a dependency-free ES module frontend in `dist/` (bundled Inter Tight font, no build step). The layout borrows the classic archiver window from KuaiZip and WinZip (menu bar, icon toolbar, path bar, detail list, status bar) while every surface follows the GSAP-derived dark canvas, cream type, hairline rules and five-color category language in [`DESIGN.md`](./DESIGN.md).

**Window anatomy**

* **Menu bar:** File, Command, Tools and Help menus with real actions: open archive, choose folder, close archive, compress, extract, verify, analyze, stop current job, new archive, install Finder Quick Actions, reveal in Finder, About Krat.
* **Icon toolbar:** Add (compress), Extract to, Test, Analyze, Open archive and Up, drawn as custom 1.5px cream line icons on dark tiles with category colors: green for Add, orange for Extract, blue for Test, lilac for Analyze.
* **Path bar:** an editable folder path in browse mode, or the archive path with format, size, solid and encryption tags in archive mode. The archive mode adds a live entry filter and a Close archive button. Up navigates parents or leaves an archive back to its folder.
* **Detail list:** browse local folders with Name, Size, Item type and Date modified columns; open archives as entries with Name, Size, Ratio, Type (method) and Date modified plus inline tags for encrypted, symlink, unsupported and failed members. Ratio shows per-entry packed size where the format records it and is grayed out as "solid" for KGB archives. Every column header is clickable to sort ascending or descending, with the active arrow and `aria-sort` state exposed.
* **Keyboard first:** roving row focus with arrow keys, `Space` toggles selection, `Enter` opens a folder/archive or previews an entry, `Cmd+A` selects all, `Delete` clears selection, `Cmd+O` opens an archive, `Cmd+L` edits the path (breadcrumb segments are clickable), `Cmd+F` filters archive entries, `Esc` closes the top panel.
* **Status bar:** folder and file totals, uncompressed bytes, selection count, failed checks and archive tags, echoing KuaiZip's footer strip.

**Drawers**

* **Add (compress):** sources, preset list, destination, level, optional password, a live RAM forecast and Start. While running it shows progress, throughput, ETA, current path, a process RAM gauge compared with the forecast, and Cancel. The close button stays locked until the job finishes or is cancelled.
* **Analyzer:** opens from the Analyze toolbar button for selected items (or the current folder), shows the compressibility tier, 2x2 entropy and dedup stats, recommendation and per-preset size and RAM forecasts, then hands the selected preset to the Add drawer.
* **Extract to:** destination folder, optional "Extract as" rename for a single selected file, selected entry summary, unsupported-member list, "Test archive checksums before extracting" toggle, security note and Cancel support. When verification is on, Krat runs the integrity test first, stops if any entry fails and flags those entries in the list; "Extract anyway" remains available. Every file is staged to a temp name and moved into place only after its CRC matches.
* **Test:** verifies stored checksums without writing to disk, reports OK or FAILED with per-file failures, and flags failing entries in the archive list.
* **Quick Look preview:** select one file and use Command > Quick Look preview, or double-click the entry. Shows metadata, CRC-32 and a text or hex preview for ZIP entries and non-solid 7z archives. Solid archives explain why content preview requires decoding the stream. "Extract this file" runs a one-file extraction.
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
├── crates/
│   ├── krat-core/                 # Unified traits, types, magic sniffing, security guards, analyzer
│   ├── krat-paq6/                 # Clean-room context-mixing codec, .kgb v1 container, encryption
│   ├── krat-formats/              # Adapters for zip, 7z, rar, kgb, optional zpaq + creation dispatch
│   └── krat-cli/                  # `krat` CLI (clap)
└── apps/
    └── krat-gui/
        ├── dist/                  # index.html, styles.css, js modules, Inter Tight font
        └── src-tauri/             # Tauri 2 commands, dialogs, progress events, capabilities
```

### How the unified layer works

* `krat-core` defines `Format`, `Preset`, `EntryMeta`, `ArchiveInfo`, `Progress`, `ProgressSink`, `CancelToken`, `SecurityLimits`, `BombGuard`, `StagedFile` and the `ArchiveReader` / `ArchiveWriter` traits. CLI and GUI call the same functions in `krat-formats`.
* `krat-formats` detects the format from magic bytes via `krat_core::sniff`, dispatches to a per-format reader, and shares extraction security checks. The CLI and Tauri commands never write archive-specific code.
* `krat-paq6` implements the KGB codec. The stream is solid: files are concatenated, compressed with a binary arithmetic coder driven by logistic context mixing (order-0/1 direct tables, hashed order-2/3/4/6/8 tables, word and sparse models, a match model, two mixers and an SSE/APM stage). Metadata, per-file CRC-32 and header hash live in a versioned `KRATKGB\x01` header. Memory budgets follow the classic PAQ6 `-m0`..`-m9` scale (1.5 MB up to about 1.6 GB), and the same codec runs in both directions.
* With a password, the payload is encrypted in 1 MiB chunks with XChaCha20-Poly1305. Chunk nonces use a random 16-byte base plus a counter, and each chunk authenticates the header hash and a final-chunk flag so truncation or reordering fails. The key comes from Argon2id (19 MiB, 2 passes, 1 lane). Header metadata stays readable; CRCs are verified after decryption.

### `.kgb` details

| Field | Value |
| :--- | :--- |
| Magic | `KRATKGB\x01` (8 bytes) |
| Flags | bit 0 = encrypted payload |
| Mem level | `0..=9`, maps to `-m0`..`-m9` budgets |
| Header | entry table (path, kind, size, CRC-32, mtime, optional symlink target), truncated SHA-256 header hash |
| Encryption | XChaCha20-Poly1305 chunked AEAD, Argon2id key derivation, salt and nonce base in header |
| Legacy magic | `KGB_arch -` (KGB 1.x), `KGB2` (KGB 2 beta): detected and refused with a clear message |

---

## Current limits

Krat is honest about what does not work yet:

* **Legacy KGB coverage is decode-only.** `KGB_arch -N` (KGB 1.x) and KGB2 archives using PAQ6 or stored entries are listed, tested and extracted bit for bit. KGB2 archives compressed with PAQ1 through PAQ5 or PAQ7, KGB2 AES-encrypted archives, and KGB1 encrypted `.kge` files are detected and refused with a clear explanation. Krat itself writes `.kgb` files in its documented v1 container.
* **No native `.rar` creation.** Read, list, test and extract only. `rarchive` reports the first unsupported member (for example RAR 7 dictionaries over 4 GB or custom RarVM filters); Krat surfaces that member and reason before decoding and errors if you try to extract it.
* **ZPAQ creation and extraction run through libzpaq's JIDAC engine in one pass.** Progress and Cancel are honored before and after the call; fine-grained cancel mid-run is not available for ZPAQ. Our creation path stores names relative to the shared source root and refuses a destination inside a source folder because libzpaq scans folders itself.
* **ZPAQ compression speed is slow** by design (context mixing). The estimator labels it accordingly.
* **The current KGB codec is slower and weaker than tuned PAQ8/ZPAQ** implementations. It is a clean-room, dependency-light, memory-bounded implementation, not a byte-identical clone of PAQ6.
* **Quick Look preview** covers ZIP entries and non-solid 7z archives. KGB, RAR, ZPAQ and solid 7z archives show metadata plus an explanation instead of content because their streams are solid.
* **`--allow-symlinks` is limited.** Safe relative symlinks can be recreated by KGB/ZIP adapters; RAR link members are always refused because materializing them safely is not supported by the current decoder.
* **Decompression-bomb ratio checks** rely on declared entry sizes where formats provide them; solid streams and legacy KGB without per-entry checksums rely on total output caps and expansion checks.

---

## Windows build

The Rust backend, CLI, file browser, dialogs and archive engine are cross-platform. Windows-specific pieces:

* **Installer:** `tauri.conf.json` configures NSIS (`installMode: currentUser`, WebView2 bootstrapper embedded). Running `npm run build` on Windows produces `Krat_<version>_x64-setup.exe`.
* **Explorer context menu:** `apps/krat-gui/src-tauri/windows/hooks.nsh` adds "Compress with Krat (.zip)" and "Compress with Krat (.zpaq)" to the right-click menu for files and folders (single selection passes `%1`) and removes them on uninstall.
* **Double-click extraction:** Tauri registers `.zip`, `.7z`, `.rar`, `.kgb` and `.zpaq` associations from `bundle.fileAssociations`; Windows passes the file path as the first argument, which Krat converts into the same auto-extraction queue used on macOS. `.rar`, `.kgb` and `.zpaq` are owned by Krat; `.zip` and `.7z` are alternate handlers so you can choose Krat via Open With.
* **No Finder Quick Actions on Windows or Linux:** those menu items are hidden, and the same `--compress zip|zpaq <paths>` and `--extract <path>` flags work for shortcuts or scripts.

---

## License and third-party notes

Unless noted otherwise, Krat is dual-licensed under **MIT OR Apache-2.0** (see [`LICENSE-MIT`](./LICENSE-MIT) and [`LICENSE-APACHE`](./LICENSE-APACHE)).

1. **Clean-room KGB codec.** The original KGB Archiver (Tomasz Pawlak, GPL-2.0-only) and the FS-make-simple/kgb fork (GPL-2.0-or-later) were not copied. `krat-paq6` is a clean-room Rust implementation from published context-mixing descriptions. The legacy compatibility decoder in `krat-paq6::legacy_paq6` is an independent Rust implementation of the published PAQ6 algorithm (Matt Mahoney, GPL) for reading old `.kgb` archives; its test fixtures were generated with the original algorithm as an interop oracle. Do not paste GPL C++ code into this repository if you want to keep dual MIT/Apache-2.0 licensing.
2. **RAR.** `rarchive` v0.1.2 is pure Rust and MIT licensed. Krat does not use `unrar` / `unrar_sys` (RARLAB's non-OSI UnRAR license) and ships no RAR encoder.
3. **Dependencies.**
   * `zip` v9.10.1: MIT. Pinned above v9.0.0 for the `RUSTSEC-2026-0548` fix.
   * `sevenz-rust2` v0.30.0: Apache-2.0.
   * `rarchive` v0.1.2: MIT.
   * `zpaq_rs` v1.0.4: wrapper CC0-1.0; bundles `libzpaq` (public domain / Unlicense, see `zpaq/COPYING` in the crate).
   * `tauri` v2: Apache-2.0 OR MIT. `rfd`, `sysinfo`: MIT.
   * Font: **Inter Tight** (SIL Open Font License 1.1), bundled at `apps/krat-gui/dist/fonts/InterTight.ttf` with its license text next to it.
4. **Contributions.** Unless you state otherwise, contributions are dual-licensed as MIT OR Apache-2.0 without additional terms.
