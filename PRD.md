# Product Requirements Document (PRD): Krat

| Field | Value |
| :--- | :--- |
| **Product Name** | **Krat** (modern Rust successor to KGB Archiver) |
| **Document Status** | v1.0 implemented baseline (v0.1.0) |
| **Target Platforms** | Windows 10/11, Linux, macOS (CLI + Tauri 2 desktop GUI) |
| **Core Stack** | Rust stable (Cargo workspace) + Tauri 2 |
| **License** | MIT OR Apache-2.0 (clean-room rewrite; avoids GPL-2.0-only lock-in) |
| **Last Updated** | December 2026 |

---

## 1. Problem and Opportunity

Classic extreme archivers like **KGB Archiver** earned a reputation for squeezing compressible data far tighter than `.zip`, yet carried three problems:

1. **Abandoned maintenance.** Legacy C++ codebases (the original 2006 to 2013 Win32 GUI and the `FS-make-simple/kgb` community fork) are difficult to build safely on modern 64-bit systems.
2. **Opaque UX.** Users had no upfront entropy analysis, no ETA, and no warning that PAQ6 requires the same RAM to extract as it used to compress.
3. **Fragmented format support.** Users juggled WinRAR, 7-Zip and KGB Archiver separately.

Rust makes it practical to ship a single memory-safe, multi-format archiver that pairs everyday formats (`.zip`, `.7z`, read-only `.rar`) with legacy `.kgb` framing and a modern extreme tier.

---

## 2. Goals and Non-Goals

### Goals

* Full **read, test, extract and create** support for `.zip`, `.7z`, and native `.kgb` archives, plus the optional `.zpaq` extreme tier.
* **Read, list, test and extract** support for `.rar` (RAR 1.5 to 5.x) with no external WinRAR installation.
* Replace blind trial-and-error compression with an **upfront Compressibility and Resource Estimator**: order-0 / order-1 entropy scan, rolling-hash chunk deduplication estimate, predicted compressibility tier, peak RAM needed to compress *and* extract, and a recommended preset.
* Defend users against hostile archives: **Zip Slip** path traversal, **decompression bombs**, and unsafe symlink escapes.
* Ship a scriptable **CLI** (`krat`) and a cross-platform **desktop GUI** sharing 100% of the core logic.

### Non-Goals (out of scope)

* **Native `.rar` creation.** The RAR algorithm is proprietary and RARLAB's UnRAR license forbids using its code to build an encoder.
* **Guaranteed extreme ratios on high-entropy data.** Encrypted blobs, MP4, JPEG and existing ZIPs cannot be losslessly compressed to a fraction of their size.
* **In-place editing of solid archives.** Solid KGB and ZPAQ streams cannot add, remove or update one file without re-compressing. Krat implements atomic add/update through a ZIP raw-copy fast path and extract+rewrite for 7z/KGB/ZPAQ (no in-place byte patching).
* **KGB2 algorithms outside PAQ6 and stored.** KGB2 supports PAQ0 (stored) through PAQ7; Krat decodes PAQ0 and PAQ6 bit for bit, including KGB2 AES-256-ECB encrypted stored/PAQ6 payloads with checksum verification. PAQ1-5/7 and KGB1 `.kge` remain detected and refused with a clear reason. Krat writes its own versioned `.kgb` v1 container using a clean-room PAQ6-lineage codec.

---

## 3. Format, Codec and Crate Matrix

| Format | List / Test / Extract | Create | Stack | License / Caveat |
| :--- | :--- | :--- | :--- | :--- |
| **`.zip`** | Yes (ZIP64, split archives, WinZip AES, ZipCrypto) | Yes (Deflate levels 0..9, AES-256) | `zip` v9.10.1 | MIT; pinned >= 9.0.0 for the `RUSTSEC-2026-0548` fix |
| **`.7z`** | Yes (LZMA, LZMA2, PPMd, BZip2, AES-256, solid blocks) | Yes (solid LZMA2, optional AES-256 with encrypted header) | `sevenz-rust2` v0.30.0 | Apache-2.0; verify in SBOM before release |
| **`.rar`** | Yes (RAR 1.5 to 5.x, solid streams, AES-256, volumes) | **No** (proprietary) | `rarchive` v0.1.2 | MIT; pure Rust, no C++ UnRAR; misses RAR 7 dictionaries > 4 GB and custom RarVM programs |
| **`.kgb`** | Yes (Krat KGB v1, legacy KGB 1.x, KGB2 PAQ6/stored incl. AES-256 encrypted stored/PAQ6) | Yes (Krat KGB v1, `-m0`..`-m9`, optional XChaCha20-Poly1305) | Custom `krat-paq6` + legacy PAQ6/AES compatibility decoder | MIT OR Apache-2.0; KGB2 PAQ1-5/7 and KGB1 `.kge` are detected and refused |
| **`.zpaq`** | Yes (with `zpaq` Cargo feature) | Yes (with `zpaq` feature) | `zpaq_rs` v1.0.4 wrapping `libzpaq` | Wrapper CC0-1.0; bundled `libzpaq` is public domain; optional C++ FFI isolated behind the feature flag |

**Licensing boundary:** Krat does not depend on `unrar` / `unrar_sys`. RARLAB's C++ UnRAR source carries a non-OSI license that conflicts with GPL distribution and forbids reuse for an encoder. `rarchive` (pure Rust, MIT) avoids that entirely.

---

## 4. Functional Requirements and Status

### P0: CLI and Core Engine (implemented)

* **Unified archive layer:** `krat-core` defines `Format`, `Preset`, `EntryMeta`, `ArchiveInfo`, `OpenOptions`, `ExtractOptions`, `CreateOptions`, `Progress`, `ProgressSink`, `CancelToken`, `SecurityLimits`, `BombGuard`, `StagedFile` and the `ArchiveReader` / `ArchiveWriter` traits. `krat-formats` implements adapters and dispatching. CLI and GUI share all of it.
* **Format detection by magic bytes:** `krat_core::sniff` checks ZIP, 7z, RAR 4/5, `KRATKGB\x01`, legacy `KGB_arch -`, `KGB2`, ZPAQ (`zPQ` and JIDAC tag). File extensions are never trusted alone.
* **Smart pre-flight inspector (`krat analyze`):** computes order-0 and order-1 conditional entropy, content-defined chunk dedup (gear rolling hash plus FNV chunk hashes), compressibility tier, per-preset size and peak RAM forecasts, recommended preset and warnings. Sampling budget defaults to 64 MB total and 8 MB per file. Completed.
* **Safe extraction engine:** rejects absolute paths, `..`, drive prefixes, NUL bytes; refuses symlinks by default; enforces total and per-entry size caps, entry-count cap and expansion ratio cap; stages each file to a temp name and commits after CRC validation; cleans up on error or cancel. Completed.
* **KGB codec and framing:** solid binary arithmetic coder with context mixing (order-0/1 direct tables, hashed order-2/3/4/6/8, word and sparse models, match model, two logistic mixers, SSE/APM). Level `-m0`..`-m9` share the classic PAQ6 memory scale (about 1.5 MB to 1.6 GB). KGB v1 header stores entries, sizes, CRC-32, mtimes, symlink targets and a truncated SHA-256 header hash. Optional chunked XChaCha20-Poly1305 encryption with Argon2id.
* **Legacy KGB compatibility reader:** parses `KGB_arch -N` and KGB2 headers for listing and decodes KGB1 PAQ6 streams and KGB2 PAQ6 or stored streams bit for bit into staged files with progress and cancel. KGB2 AES-256-ECB encrypted stored/PAQ6 payloads decrypt to a private temp file and are verified against the header checksum before decoding; wrong or missing passwords map to clean errors. Validated against PAQ6 fixtures for `-m0` through `-m6`, AES NIST vectors and encrypted KGB2 stored/PAQ6 fixtures. KGB2 PAQ1-5/7 and KGB1 `.kge` are listed and marked unsupported. Completed (PAQ1-5/7 remain out of scope).
* **Plain-language presets:** Compatible (`zip`), Balanced (`7z` LZMA2), Extreme (`zpaq`), Legacy KGB (`.kgb`). Completed.

### P1: Desktop GUI and Power Features (implemented)

* **Tauri 2 desktop GUI (`apps/krat-gui`):** a KuaiZip-style archiver window (menu bar, icon toolbar, breadcrumb path bar, sortable detail list, status bar) restyled with `DESIGN.md` tokens (dark chalkboard canvas, warm cream type, outlined pills, green gradient primary CTA, five-color action taxonomy). Add, Analyzer, Extract and Test open as right-side drawers with native dialogs, drag and drop, password modal with retry, progress with throughput, ETA and current path, live process RAM gauge against the forecast, cancel buttons, filterable archive entries, column sorting (including per-file ratio), unsupported-member reporting and failed-entry flags. Quick Look style previews show metadata and text/hex content for ZIP and non-solid 7z. "Extract as" renames a single selected file after extraction. Test-first verification can stop extraction before writing. Batch compression writes one archive per source; batch extraction queues multiple archives from the browser or Finder. Keyboard shortcuts cover open, path edit, filter, select all, row navigation, toggle, preview and clear. Failed archive opens show magic-byte diagnostics and a suggested `krat` CLI command; unreadable folders offer Retry and Open in Finder.
* **macOS Finder integration:** the app installs Automator Quick Actions (`Compress with Krat (.zip)` and `Compress with Krat (.zpaq)`) for Finder right-click, declares `.zip`, `.7z`, `.rar`, `.kgb` and `.zpaq` document types, and handles OS open events by extracting the archive to a sibling folder with a cancelling progress drawer. CLI flags `--compress zip|zpaq <paths>` and `--extract <path>` drive the same flows.
* **Integrity check and report:** Test view and `krat t` verify ZIP, 7z, KGB and RAR without writing to disk, and use libzpaq `-test` for ZPAQ. Failures are listed per file.
* **Unsupported-member transparency:** `ArchiveInfo.entries` carries `supported` and `unsupported_reason`. RAR's first unsupported member is marked before decoding; the Open view blocks extraction of unsupported entries and lists them. ZIP unsupported compression methods are flagged the same way.

### P2: Ecosystem and Polish (deferred)

* OS shell integration (Explorer context menu, Quick Actions, `.desktop` MIME handlers).
* Content-defined chunking preprocessor before compression (the analyzer already estimates dedup with CDC).
* Cross-platform SFX stub generator.
* Optional external `rar` CLI hook for user-supplied `.rar` creation.
* KGB2 PAQ1 through PAQ5 and PAQ7 decoders, plus KGB1 `.kge` decryption.

---

## 5. Non-Functional Requirements and Status

| Category | Requirement | Status |
| :--- | :--- | :--- |
| **Memory safety** | `#![forbid(unsafe_code)]` in core, codec, format routing and CLI | Enforced in `krat-core`, `krat-paq6`, `krat-formats`, `krat-cli` and the Tauri backend crate. Only `zpaq_rs` wraps C++ behind the optional feature. |
| **Security** | Zip Slip blocking, bomb byte/ratio limits, fail-fast password handling, zero telemetry | Done. Extraction uses staged temp files and canonicalized parent checks. KGB uses AEAD; 7z/ZIP use library encryption; no network code exists. |
| **Performance** | Off-UI execution; parallel extraction where supported | All Tauri commands run inside `spawn_blocking`; RAR extraction uses `rarchive::extract_parallel`; ZIP/7z/KGB are single-stream or crate-managed. |
| **RAM discipline** | Configurable ceiling, honest forecasts | Analyzer exposes pack/unpack forecasts for every preset. KGB `-m0`..`-m9` allocates near the classic PAQ6 table and fails gracefully on allocation failure. GUI shows live RSS against forecast. A hard global runtime ceiling is not yet enforced outside level choice. |
| **GUI footprint** | Tauri 2 with OS webviews, small installer | Tauri 2.13, static assets, one bundled variable font. |
| **Startup and sample speed** | Analyzer feedback within about 2 seconds on a 1 GB folder | 64 MB sample budget; measured under half a second in development runs. |

---

## 6. High-Level Architecture

```text
krat/
├── Cargo.toml
├── PRD.md
├── DESIGN.md
├── README.md
├── crates/
│   ├── krat-core/       # Types, traits, sniffing, security, analyzer
│   ├── krat-paq6/       # Clean-room context-mixing codec, KGB v1 container, crypto
│   ├── krat-formats/    # zip, 7z, rar, kgb, optional zpaq adapters + dispatch
│   └── krat-cli/        # `krat` binary (clap)
└── apps/
    └── krat-gui/
        ├── dist/        # Static ES module frontend, CSS, font
        └── src-tauri/   # Tauri 2 backend commands and state
```

### Data flow

1. **Analyze:** UI or CLI calls `krat_core::analyze_paths`. It walks sources, samples up to 64 MB with evenly spaced chunks, feeds histogram/pair counts and the CDC dedup sampler, computes `AnalysisReport` and emits `Progress` events.
2. **Create:** collects sources, validates destination, and dispatches by format. KGB computes CRCs in a first pass, writes the header, streams the solid codec (optionally through chunked AEAD), then seals. ZIP writes entries through `zip`. 7z pushes dirs then one solid file block through `sevenz-rust2`. ZPAQ calls libzpaq's JIDAC `add` with source paths relative to a shared root.
3. **Open / Extract:** magic sniff, format reader, upfront entry validation and bomb guard, staged writes with CRC checks, progress events, cleanup on error or cancel.
4. **Test:** reads every entry through the adapter's decoder, checks stored checksums, accumulates failures.
5. **Events:** the Tauri backend emits `krat://progress` payloads with `job_id` and `Progress`; the frontend maps job ids to the active view and updates progress, ETA and the RAM gauge in place. A backend `process_memory` command returns current process RSS via `sysinfo`.

### KGB v1 container layout

```text
"KRATKGB\x01" (8) | flags u8 | mem_level u8 | reserved u16
[if encrypted: salt[16] | nonce_base[16]]
entry_count u32
entries: kind u8 | path string | [symlink target string] | mtime i64
         [file: size u64 | crc32 u32]
header_hash[16] = SHA-256(header bytes)[..16]
payload = PAQ-lineage arithmetic-coded stream (encrypted in 1 MiB XChaCha20-Poly1305 chunks)
```

Approximate memory forecasts: ZIP 24 MB pack / 8 MB unpack; 7z from the LZMA2 dictionary size (about 11.5x + 16 MB pack, dict + 12 MB unpack); KGB 1.5 to 1616 MB symmetric by level; ZPAQ about 160 MB pack / 144 MB unpack with 16 MiB blocks.

---

## 7. Delivery Milestones

| Phase | Scope | Status |
| :--- | :--- | :--- |
| 1 | Workspace scaffold, dependency pinning, core types, sniffing, security | Complete |
| 2 | Unified reader/extractor across zip, 7z, rar; analyzer; CLI create/list/test/extract | Complete |
| 3 | Clean-room KGB context-mixing codec, KGB v1 framing, encryption; legacy KGB1/KGB2 PAQ6 and stored compatibility reader with KGB2 AES-256 decryption; optional zpaq_rs | Complete (KGB2 PAQ1-5/7 and KGB1 `.kge` remain unsupported) |
| 4 | Tauri 2 GUI with analyzer card, presets, progress, live RAM gauge, unsupported reporting | Complete |
| 5 | Fuzzing, `cargo-deny` SBOM check, signed installers | Not started in this baseline |

---

## 8. Success Metrics and Exit Criteria

* **Round-trip integrity:** test corpus covers ZIP, 7z, KGB and ZPAQ round trips (including encryption and selection), add/update atomic rewrites, split volumes with transparent `.001` open, conflict policies, benchmark round trips, RAR 4 stored extraction and legacy KGB1/KGB2 PAQ6 and stored decoding against fixtures including AES-encrypted stored/PAQ6; all pass in `cargo test`. Legacy PAQ6 decode is validated at `-m0` through `-m6` against fixtures generated by the original PAQ6 algorithm; codec hot-loop tuning is locked bit-exact by checksum tests. KGB2 PAQ1-5/7 and KGB1 `.kge` are detected and refused.
* **Security:** unit and integration tests cover traversal rejection, bomb limits, wrong-password behavior and cleanup on cancel. 24-hour cargo-fuzz campaign is still to be scheduled.
* **UX honesty:** Analyzer returns tier, estimated size and exact peak RAM forecasts for each preset; this is verified in `krat analyze` output and tests.
* **Legal cleanliness:** no proprietary RAR encoder code; license matrix documented in README.

---

## 9. Key Risks and Mitigations

| Risk | Impact | Mitigation |
| :--- | :--- | :--- |
| **Legacy KGB2 algorithm coverage** | Users with PAQ1-5/7 or KGB1 `.kge` files cannot decode them yet | Listing still works and names the exact algorithm; extraction refuses with an actionable error. KGB1 and KGB2 PAQ6/stored archives, including AES-encrypted stored/PAQ6, decode bit for bit. |
| **`rarchive` maturity and RAR 7 coverage** | Unsupported members (RAR 7 dictionaries over 4 GB, custom RarVM) | Unsupported member names are listed before decoding; extraction refuses them with an actionable error. Optional local `7z`/`unrar` fallback remains future work. |
| **PAQ speed and symmetric RAM** | Slow compression, high extraction RAM | Estimator labels speed and RAM per preset; Legacy KGB is framed as compatibility/archival; ZPAQ or LZMA2 are recommended for routine work. |
| **GPL contamination** | Forking GPL C++ would force GPL distribution | Clean-room Rust codec only; README documents the boundary. |
| **ZPAQ engine opacity** | libzpaq runs in one pass, limiting progress and cancel granularity | UI labels the one-pass behavior and shows indeterminate progress; cancel works before start and after finish (archive removed). |
