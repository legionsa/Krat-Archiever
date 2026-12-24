# Krat

A memory-safe Rust successor to **KGB Archiver**, with a Tauri 2 desktop app and a scriptable `krat` CLI.

Krat reads and writes everyday archives and extreme-compression tiers in one place. Before a slow job starts, it measures entropy, estimates duplicate content, predicts the output size and shows the peak RAM you need to compress **and** to extract later. Extraction is guarded against path traversal, symlink escapes and decompression bombs.

> **Status:** v0.1.0, early development. The CLI, core crates, clean-room KGB codec and desktop GUI all build and run. See [Current limits](#current-limits) for the honest gaps, especially legacy 2006-era KGB/PAQ6 bitstreams.

![Krat desktop app on macOS, home view](./docs/screenshot-home.png)

---

## What Krat does

| Format | List / Test / Extract | Create | Notes |
| :--- | :--- | :--- | :--- |
| **`.zip`** | Yes | Yes | Deflate output with selectable level, ZIP64, WinZip AES-256 and ZipCrypto on read. Reads Stored, Deflate, Bzip2, Zstd, LZMA, XZ and PPMd entries. |
| **`.7z`** | Yes | Yes | Solid LZMA2 writing with optional AES-256 and encrypted headers. Reads LZMA, LZMA2, PPMd and BZip2 streams. |
| **`.rar`** | Yes | No (proprietary) | RAR 1.5 to 5.x, solid streams, AES-256 and volumes through the pure-Rust `rarchive` crate. Unsupported members are named before decoding. |
| **`.kgb`** | Yes (Krat v1 container) | Yes | Clean-room Rust context-mixing codec with `-m0` to `-m9` memory presets and optional XChaCha20-Poly1305 (Argon2id) encryption. Legacy KGB 1.x / 2 beta streams are detected and reported, not decoded bit for bit. |
| **`.zpaq`** | Yes (with `zpaq` feature) | Yes | JIDAC archives through `zpaq_rs` wrapping `libzpaq`, including native `-key` encryption. Enabled by default in the desktop app. |

### Krat-specific features

* **Compressibility and RAM estimator (`krat analyze` / Analyze view):** samples up to 64 MB, computes order-0 and order-1 conditional entropy, estimates content-defined chunk dedup, and forecasts output size plus peak pack/unpack RAM for all four presets. A 1 GB folder usually answers in well under a second.
* **Plain-language presets:** Compatible (`zip`), Balanced (`7z` LZMA2), Extreme (`zpaq`), Legacy KGB (`.kgb`, PAQ6 lineage with `-m0`..`-m9`).
* **Security-first extraction:** rejects absolute paths, `..` traversal, Windows drive prefixes, symlinks by default and decompression-bomb ratio or size violations. Files are staged to a temporary name, CRC-checked, then renamed into place. Wrong passwords fail before any corrupt output is committed.
* **Integrity checks (`krat t` / Test view):** verifies stored CRC-32 values on ZIP, 7z, KGB and RAR, and uses `rarchive` / libzpaq's own test modes for the checksums those formats carry.
* **Desktop GUI:** Tauri 2 shell with a dark editorial interface following [`DESIGN.md`](./DESIGN.md). It has drag and drop, password prompts, live progress with throughput, ETA, a live process RAM gauge against the forecast, cancel buttons, filterable entry tables and unsupported-member reporting.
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

The GUI lives in [`apps/krat-gui`](./apps/krat-gui): a Tauri 2 Rust backend in `src-tauri/` and a dependency-free ES module frontend in `dist/` (bundled Inter Tight font, no build step).

* **Home:** drop anything anywhere in the window. Folders and loose files start an analysis; an archive opens in the extractor.
* **Analyze:** pick files or a folder, read entropy, dedup and the preset forecast table, choose a preset, then hand it to Create.
* **Create:** choose sources, preset, destination, level and optional password. The form shows real RAM numbers for the selected level. Progress, throughput, ETA, current file, a live process RAM gauge (RSS against forecast) and Cancel stay visible while it runs.
* **Open:** filter entries, see methods and flags, read unsupported-member reasons before decoding starts, select what to extract, set the destination, then extract or jump to verification. Every file is staged to a temp name until its CRC matches.
* **Test:** verify stored checksums without writing to disk, with failures listed file by file.

The frontend falls back to a deterministic preview bridge when opened in a plain browser without Tauri (`python3 -m http.server` inside `apps/krat-gui/dist`). In that mode a **preview data** label appears in the header and all archive data is synthetic. In the desktop app it calls the Rust backend directly.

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

* **Legacy KGB / PAQ6 bit-exact compatibility is not implemented.** Krat's `.kgb` uses a clean-room PAQ6-lineage codec in its own documented v1 container. Existing 2006-era `.kgb` archives are recognized by magic bytes and refused with a clear explanation instead of being misread. Use the original KGB Archiver for those files, or keep them alongside new Krat archives.
* **No native `.rar` creation.** Read, list, test and extract only. `rarchive` reports the first unsupported member (for example RAR 7 dictionaries over 4 GB or custom RarVM filters); Krat surfaces that member and reason before decoding and errors if you try to extract it.
* **ZPAQ creation and extraction run through libzpaq's JIDAC engine in one pass.** Progress and Cancel are honored before and after the call; fine-grained cancel mid-run is not available for ZPAQ. Our creation path stores names relative to the shared source root and refuses a destination inside a source folder because libzpaq scans folders itself.
* **ZPAQ compression speed is slow** by design (context mixing). The estimator labels it accordingly.
* **The KGB codec is slower and weaker than tuned PAQ8/ZPAQ** implementations. It is a clean-room, dependency-light, memory-bounded implementation, not a byte-identical clone of PAQ6.
* **`--allow-symlinks` is limited.** Safe relative symlinks can be recreated by KGB/ZIP adapters; RAR link members are always refused because materializing them safely is not supported by the current decoder.
* **Decompression-bomb ratio checks** rely on declared entry sizes where formats provide them; solid streams without per-entry compressed sizes rely on total output caps and expansion checks.

---

## License and third-party notes

Unless noted otherwise, Krat is dual-licensed under **MIT OR Apache-2.0** (see [`LICENSE-MIT`](./LICENSE-MIT) and [`LICENSE-APACHE`](./LICENSE-APACHE)).

1. **Clean-room KGB codec.** The original KGB Archiver (Tomasz Pawlak, GPL-2.0-only) and the FS-make-simple/kgb fork (GPL-2.0-or-later) were not copied. `krat-paq6` is a clean-room Rust implementation from published context-mixing descriptions. Do not paste GPL C++ code into this repository if you want to keep dual MIT/Apache-2.0 licensing.
2. **RAR.** `rarchive` v0.1.2 is pure Rust and MIT licensed. Krat does not use `unrar` / `unrar_sys` (RARLAB's non-OSI UnRAR license) and ships no RAR encoder.
3. **Dependencies.**
   * `zip` v9.10.1: MIT. Pinned above v9.0.0 for the `RUSTSEC-2026-0548` fix.
   * `sevenz-rust2` v0.30.0: Apache-2.0.
   * `rarchive` v0.1.2: MIT.
   * `zpaq_rs` v1.0.4: wrapper CC0-1.0; bundles `libzpaq` (public domain / Unlicense, see `zpaq/COPYING` in the crate).
   * `tauri` v2: Apache-2.0 OR MIT. `rfd`, `sysinfo`: MIT.
   * Font: **Inter Tight** (SIL Open Font License 1.1), bundled at `apps/krat-gui/dist/fonts/InterTight.ttf` with its license text next to it.
4. **Contributions.** Unless you state otherwise, contributions are dual-licensed as MIT OR Apache-2.0 without additional terms.
