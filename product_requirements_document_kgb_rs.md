# Product Requirements Document (PRD): `kgb-rs`

| Field | Value |
| :--- | :--- |
| **Product Name** | **kgb-rs** (working title — modern Rust successor to KGB Archiver) |
| **Document Status** | Draft v1.0 · Ready for technical spike |
| **Target Platforms** | Windows 10/11, Linux, macOS (CLI + Desktop GUI) |
| **Core Stack** | Rust (stable toolchain, Cargo workspace) + Tauri 2 (or native Rust GUI) |
| **Recommended License** | **MIT OR Apache-2.0** (clean-room rewrite; avoids GPL-2.0-only lock-in) |
| **Last Updated** | December 2026 |

---

## 1. Problem & Opportunity

Classic extreme archivers like **KGB Archiver** earned a loyal reputation for squeezing compressible data far tighter than `.zip`, yet suffered from three fatal flaws:
1. **Abandoned maintenance:** Legacy C++ codebases (original Win32 GUI from 2006–2013, and the community fork `FS-make-simple/kgb` untouched for years) are hard to build safely on modern 64-bit OSes.
2. **Opaque UX:** Users had no upfront entropy analysis, ETA, or warning that PAQ6 requires the **same amount of RAM to extract** as it used to compress.
3. **Fragmented format support:** Users still had to juggle WinRAR, 7-Zip, and KGB Archiver separately.

Modern Rust makes it feasible to deliver a **single, memory-safe, fast, multi-format archiver** that pairs everyday formats (`.zip`, `.7z`, read-only `.rar`) with **legacy `.kgb` (PAQ6) compatibility** and a **modern extreme-ratio engine**.

---

## 2. Goals & Non-Goals

### Goals
* Provide full **read, test, extract, and create** support for `.zip`, `.7z`, and native `.kgb` / extreme archives.
* Provide **read, list, test, and extract** support for `.rar` (RAR 1.5–5.x) with no external WinRAR installation required.
* Replace blind trial-and-error compression with an **upfront Compressibility & Resource Estimator** (order-0/order-1 entropy scan, deduplication estimate, peak RAM forecast for *both* pack and unpack, and honest warnings before starting slow PAQ runs).
* Defend users against hostile archives (**Zip Slip** path traversal, **decompression bombs**, unsafe symlink escapes).
* Ship both a scriptable **CLI** (`kgb`) and a lightweight cross-platform **GUI**.

### Non-Goals (Explicitly Out of Scope)
* **Creating `.rar` archives natively.** The RAR compression algorithm is proprietary, and RARLAB's `UnRAR` license forbids using UnRAR sources to re-create a RAR encoder. *(Optional future plug-in: detect a user-installed `rar` CLI on `PATH` and delegate externally without bundling any RAR binaries.)*
* **Guaranteed 20:1 lossless compression on arbitrary/high-entropy data** (encrypted blobs, MP4, JPEG, existing ZIPs). By Shannon's Source Coding Theorem and the Pigeonhole Principle, no lossless algorithm can compress arbitrary high-entropy data to 5%.
* **In-place editing of legacy `.kgb` (PAQ6) archives.** Solid PAQ6 streams cannot add, remove, or update single files without re-compressing the stream.

---

## 3. Format, Codec & Crate Matrix

| Format | List / Test / Extract | Create / Compress | Recommended Rust Stack (2026) | License / Caveat |
| :--- | :--- | :--- | :--- | :--- |
| **`.zip`** | Yes (ZIP64, split/spanned, WinZip AES, ZipCrypto) | Yes | `zip` (`zip-rs/zip2`, v9.2.0+) | **MIT**; pin **$\ge$ v9.0.0** to include the `RUSTSEC-2026-0548` security fix |
| **`.7z`** | Yes (LZMA, LZMA2, PPMd, BCJ/BCJ2, AES-256) | Yes | `sevenz-rust2` (v0.29.0) or `sevenz-turbo` (v0.31.5) | Pure Rust; audit exact crate license in `Cargo.lock`/SBOM before release |
| **`.rar`** | Yes (RAR 1.5–5.x, solid streams, AES-256, volumes) | **No** (proprietary) | **`rarchive`** (v0.1.2) — pure Rust, no UnRAR | **MIT**; does not yet cover RAR 7 dictionaries > 4 GB or custom RarVM programs |
| **`.kgb` (Legacy)** | Yes (`PAQ6 -m0` to `-m9`, AES-256 wrapper) | Yes | Custom clean-room Rust `kgb-paq6` module | Clean-room implementation avoids copying GPL-2.0 C++ directly |
| **`.zpaq` / Extreme Tier** | Yes | Yes (default "Extreme Mode") | `zpaq_rs` (v1.0.4) wrapping `libzpaq` | Wrapper is **CC0-1.0**; statically links C++ `libzpaq` (review `zpaq/COPYING`) |

> **Critical Licensing Trap:** Do **not** depend on `unrar` / `unrar_sys` if combining with any GPL-2.0 code. Although their Rust wrapper metadata says `MIT OR Apache-2.0`, `unrar_sys` vendors RARLAB's C++ UnRAR source under the non-OSI **UnRAR License**, which conflicts with GPL distribution rules. Using the pure-Rust MIT-licensed **`rarchive`** crate sidesteps C++ UnRAR entirely.

---

## 4. Functional Requirements

### P0 — MVP (CLI + Core Engine)
* **Unified Archive Trait:** Abstract listing, testing, extracting, and creating behind a single Rust API (`ArchiveReader`, `ArchiveWriter`, `EntryMeta`, `ProgressEvent`, `CancelToken`) so the CLI and GUI share 100% of core logic.
* **Format Detection by Magic Bytes:** Never trust file extensions alone; inspect magic headers (`.zip`, `.7z`, `.rar`, `PAQ6 -m`, `.zpaq`).
* **Smart Pre-Flight Inspector (`kgb analyze`):** Before running a slow extreme compression job, compute:
  * Order-0 Shannon entropy $H_0 = -\sum p_i \log_2(p_i)$ and order-1 conditional entropy $H_1 = H(X_t \mid X_{t-1})$.
  * Rolling-hash chunk deduplication ratio estimate.
  * Predicted compressibility tier (*High — logs/code*, *Moderate — unique prose*, *Low — already compressed/random*).
  * Exact **peak RAM needed to compress *and* extract**.
  * Recommended format/preset (e.g., `.7z LZMA2` vs. `.kgb`/`.zpaq`).
* **Safe Extraction Engine:** Enforce output-size caps against decompression bombs, strip absolute paths and `..` traversal segments (**Zip Slip** prevention), reject unsafe symlinks by default, and fail fast on wrong passwords before writing corrupt output files.
* **Legacy `.kgb` Interop:** Read and write standard PAQ6-based `.kgb` headers (`-m0` through `-m9` memory presets) with AES-256 encryption support, plus a versioned header path for authenticated encryption (AES-256-GCM / XChaCha20-Poly1305) in future `.kgb` v2 archives.

### P1 — v1.0 (Desktop GUI + Power Features)
* **Cross-Platform Desktop GUI:** Drag-and-drop archive explorer with instant search/filter, selective single-file extraction, throughput (MB/s), current phase, ETA, live RAM gauge, and Cancel button.
* **Plain-Language Presets:**
  * *Compatible* → `.zip` (Deflate)
  * *Balanced* → `.7z` (LZMA2)
  * *Extreme* → `.zpaq` (modern context mixing)
  * *Legacy KGB* → `.kgb` (PAQ6 `-m0`..`-m9`)
* **Integrity Check & Report:** One-click `Test` command verifying CRCs/BLAKE2sp/SHA-256 checksums without unpacking to disk.
* **Unsupported-Member Transparency:** When opening a `.rar` containing features outside `rarchive`'s decoder (such as RAR 7 dictionaries > 4 GB or custom RarVM filters), report *which exact files* cannot be extracted and *why* before decoding begins.

### P2 — v1.x (Ecosystem & Polish)
* **OS Shell Integration:** Windows Explorer context menu, macOS Quick Actions, Linux `.desktop` MIME handlers.
* **Content-Defined Chunking Preprocessor:** Optional rolling-hash deduplication stage before extreme solid compression for multi-GB backups and VM images.
* **Cross-Platform SFX Stub:** Optional minimal Rust self-extracting header generator.
* **Optional External `rar` Binary Hook:** Detect user-installed `rar` CLI on `PATH` for user-supplied `.rar` creation without shipping any RARLAB encoder code.

---

## 5. Non-Functional Requirements

| Category | Target Requirement |
| :--- | :--- |
| **Memory Safety** | `#![forbid(unsafe_code)]` in `kgb-core`, `kgb-paq6`, and container routing layers (isolating any C++ FFI strictly to optional `zpaq_rs` behind a Cargo feature flag). |
| **Security** | Zip Slip blocking, configurable decompression-bomb byte ratio/size limits, constant-time password/MAC checks, zero network telemetry. |
| **Performance** | Multi-threaded extraction for `.zip`, `.7z`, and `.rar` via `rarchive` / `rayon`; all I/O and compression executed off the UI thread. |
| **RAM Discipline** | Hard user-configurable RAM ceiling (default 50% of system RAM) preventing OOM crashes during PAQ6/LZMA2 jobs. |
| **GUI Footprint** | **Tauri 2** (< 10 MB installer using OS webviews, ~30–50 MB idle RAM) or native Rust (`egui`). |

---

## 6. High-Level Architecture (Cargo Workspace)

```text
kgb-rs/
├── Cargo.toml                 # Workspace root
├── crates/
│   ├── kgb-core/              # Unified traits, magic-byte sniffing, security guards, entropy/RAM estimator
│   ├── kgb-paq6/              # Clean-room pure-Rust PAQ6 encoder/decoder + .kgb framing & AES-256
│   ├── kgb-formats/           # Feature-gated adapters: zip, sevenz, rarchive, optional zpaq_rs
│   └── kgb-cli/               # `kgb` CLI binary (analyze, l, t, x, c) built with clap
└── apps/
    └── kgb-gui/               # Tauri 2 desktop GUI calling kgb-core via async commands
```

---

## 7. Phased Build Roadmap

### Phase 1 (Weeks 1–2): Workspace Scaffold & Compatibility Oracle
* Set up the 5-crate workspace and pin dependencies (`zip >= 9.0.0`, `sevenz-rust2` / `sevenz-turbo`, `rarchive`).
* Assemble a regression corpus of real `.zip`, `.7z`, `.rar` (1.5–5), and legacy `.kgb` test archives generated from the original KGB Archiver binary so every decoder has a bit-exact oracle.

### Phase 2 (Weeks 3–5): Unified Reader, Extractor & Security Guards
* Implement `kgb l`, `kgb t`, `kgb x` across `.zip`, `.7z`, and `.rar` with magic-byte sniffing, Zip Slip rejection, decompression-bomb caps, and `kgb analyze` (entropy + RAM forecaster).
* Wire `.zip` and `.7z` creation (`kgb c`).
* Benchmark extraction throughput across Windows, Linux, and macOS (explicitly testing `rarchive` on non-Windows targets).

### Phase 3 (Weeks 6–9): Clean-Room PAQ6 & `zpaq_rs`
* Implement the PAQ6 specification (binary arithmetic coder, flat preallocated context tables, logistic mixer weights, `-m0`–`-m9` presets) in safe Rust.
* Validate bit-exact round-trips against legacy `.kgb` fixtures.
* Add optional `zpaq` Cargo feature via `zpaq_rs` as the default extreme compression tier.

### Phase 4 (Weeks 10–12): Tauri 2 Desktop GUI
* Build drag-and-drop archive browsing, live entropy/RAM forecast card before compression starts, non-blocking async worker threads with cancel support, plain-language presets, and unsupported-RAR-entry reporting.

### Phase 5 (Weeks 13–14): Release Hardening
* Run `cargo-fuzz` against malformed `.zip`, `.7z`, `.rar`, and `.kgb` headers.
* Run `cargo-deny` to verify every transitive dependency matches the project license policy.
* Package signed Windows, macOS, and Linux release binaries/installers.

---

## 8. Success Metrics & Exit Criteria

* **Bit-exact compatibility:** 100% SHA-256 round-trip match across the test corpus for `.zip`, `.7z`, `.kgb` (PAQ6 levels `-m0` through `-m9`), and supported `.rar` 1.5–5 archives.
* **Security:** Zero crashes, panics, unbounded memory growth, or path-escape writes after 24 hours of fuzzing malformed headers.
* **UX honesty:** Estimated output tier and exact peak compression/extraction RAM displayed within 2 seconds on a 1 GB folder before compression starts.
* **Legal cleanliness:** Zero proprietary RAR encoder code and zero GPL/UnRAR license violations in the release SBOM.

---

## 9. Key Risks & Mitigations

| Risk | Impact | Mitigation |
| :--- | :--- | :--- |
| **`rarchive` maturity on Linux/macOS & RAR 7** | Early v0.1.x crate; misses RAR 7 dictionaries > 4 GB & RarVM | Add cross-platform CI matrix tests on day 1; report unsupported members clearly and offer optional local `7z`/`unrar` fallback prompt. |
| **PAQ6 speed & symmetric RAM cost** | Very slow; extraction needs same RAM as compression | Label legacy `.kgb` clearly as *Compatibility / Archival*, and steer users toward `.7z` (LZMA2) or `.zpaq` as default extreme tiers. |
| **GPL vs. MIT/Apache-2.0 contamination** | Forking C++ from `FS-make-simple/kgb` triggers `GPL-2.0-or-later`; original KGB is `GPL-2.0-only` | Perform a clean-room Rust implementation of PAQ6 from the published algorithm description to retain dual `MIT OR Apache-2.0` licensing. |